//! `DetectionService`: owns the shared mic listener + observer, the `TeamsDetector`, prompt timers and the
//! `on_call` policy (BACKEND-SPEC 1.5, 4.2 notes).
//!
//! The service folds mic-listener and observer broadcasts plus a 1 s tick into the detector, emits the `call://*`
//! events and routes each [`DetectorOutput`]: prompts go to the HUD hooks, starts / ends / rejoins to the
//! [`RecordingController`]. The policy itself ([`decide`]) is pure.

use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use mt_capture::auto_end::StopReason;
use mt_capture::detector::{DetectorInput, DetectorOutput, DetectorState, TeamsDetector};
use mt_capture::mic_listener::MicListenerShared;
use mt_capture::observer::{OBSERVER_UNAVAILABLE, ObserverEvent, ObserverShared};
use mt_core::ids::CallId;
use mt_core::ipc::{self, OnCall};
use mt_core::settings::Settings;
use parking_lot::RwLock;
use tokio_util::sync::CancellationToken;

use crate::events::{self, EventSink};
use crate::hooks::{DetectionLink, PermissionView, UiHooks};
use crate::recording::{ControllerState, RecordingController, StartArgs, StopCause};

/// What the controller/HUD does on `CallDetected` (policy × can_record).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallAction {
    /// HUD A (or A′ when !can_record).
    Prompt,
    PromptBlocked,
    StartRecording,
    LogOnly,
    /// A recording is live: HUD E.
    OfferSwitch,
}

/// Pure policy of 4.2 notes: Ask → prompt; Always → start; Never → log only; blocked when Screen Recording is off.
/// While recording, a new call is offered as a switch (HUD E) unless the policy is Never.
pub fn decide(policy: OnCall, can_record: bool, while_recording: bool) -> CallAction {
    match (policy, can_record, while_recording) {
        (OnCall::Never, _, _) => CallAction::LogOnly,
        (_, _, true) => CallAction::OfferSwitch,
        (_, false, false) => CallAction::PromptBlocked,
        (OnCall::Ask, true, false) => CallAction::Prompt,
        (OnCall::Always, true, false) => CallAction::StartRecording,
    }
}

/// Everything the service needs besides the detector and the helpers.
pub struct DetectionContext {
    /// `on_call` policy.
    pub settings: Arc<RwLock<Settings>>,
    /// Screen Recording gate.
    pub permissions: Arc<dyn PermissionView>,
    /// HUD A/A′/E.
    pub hooks: Arc<dyn UiHooks>,
    /// Starts / grace / rejoin.
    pub controller: Weak<RecordingController>,
}

pub struct DetectionService {
    detector: parking_lot::Mutex<TeamsDetector>,
    mic_listener: Option<Arc<MicListenerShared>>,
    observer: Option<ObserverShared>,
    events: Arc<dyn EventSink>,
    ctx: OnceLock<DetectionContext>,
    self_ref: OnceLock<Weak<DetectionService>>,
    cancel: CancellationToken,
}

impl DetectionService {
    pub fn new(
        detector: TeamsDetector,
        mic_listener: Option<Arc<MicListenerShared>>,
        observer: Option<ObserverShared>,
        events: Arc<dyn EventSink>,
    ) -> Self {
        Self {
            detector: parking_lot::Mutex::new(detector),
            mic_listener,
            observer,
            events,
            ctx: OnceLock::new(),
            self_ref: OnceLock::new(),
            cancel: CancellationToken::new(),
        }
    }

    /// Wires the policy inputs and the controller. Must be called once before [`DetectionService::start`]; a
    /// second call is ignored (logged).
    pub fn attach(&self, ctx: DetectionContext) {
        if self.ctx.set(ctx).is_err() {
            tracing::warn!("detection: context already attached");
        }
    }

    /// Spawns the input loop (mic listener + observer broadcasts + 1 s tick).
    pub fn start(self: &Arc<Self>) {
        self.bind(self);
        let this = Arc::clone(self);
        tokio::spawn(async move { this.run().await });
    }

    /// Records the service's own `Arc` so spawned follow-ups (declined rejoins) can reach it. Done by `start`;
    /// tests that drive [`DetectionService::route`] without the loop call it directly.
    pub fn bind(&self, this: &Arc<Self>) {
        let _ = self.self_ref.set(Arc::downgrade(this));
    }

    /// Stops the input loop (app exit).
    pub fn shutdown(&self) {
        self.cancel.cancel();
    }

    async fn run(self: Arc<Self>) {
        let mut mic_rx = self.mic_listener.as_ref().map(|m| m.subscribe());
        let mut obs_rx = self.observer.as_ref().map(|o| o.subscribe());
        self.resync();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_tick: Option<Instant> = None;
        tracing::info!(
            mic_listener = self.mic_listener.is_some(),
            observer = self.observer.is_some(),
            "detection started"
        );
        loop {
            let outputs = tokio::select! {
                _ = self.cancel.cancelled() => break,
                r = recv_opt(&mut mic_rx) => match r {
                    Ok(state) => self.step(DetectorInput::ExternalMic(&state)),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(missed = n, "detection: mic listener lagged; resyncing");
                        self.resync()
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        mic_rx = None;
                        Vec::new()
                    }
                },
                r = recv_opt(&mut obs_rx) => match r {
                    Ok(ev) => self.observer_event(&ev),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(missed = n, "detection: observer lagged; resyncing");
                        self.resync()
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        obs_rx = None;
                        self.detector.lock().set_observer_available(false);
                        Vec::new()
                    }
                },
                _ = tick.tick() => {
                    let now = Instant::now();
                    let mut out = Vec::new();
                    if let Some(prev) = last_tick
                        && now.saturating_duration_since(prev) > Duration::from_millis(crate::consts::SLEEP_GAP_DETECT_MS)
                    {
                        tracing::info!(gap_ms = now.saturating_duration_since(prev).as_millis() as u64, "detection: sleep gap");
                        out.extend(self.step(DetectorInput::SleepGap));
                    }
                    last_tick = Some(now);
                    out.extend(self.step(DetectorInput::Tick(now)));
                    out
                }
            };
            for out in outputs {
                self.route(out);
            }
        }
        tracing::info!("detection stopped");
    }

    /// Feeds the current mic state and observer snapshot (start and after a broadcast lag).
    fn resync(&self) -> Vec<DetectorOutput> {
        let mut out = Vec::new();
        if let Some(m) = &self.mic_listener {
            let state = m.current();
            out.extend(self.step(DetectorInput::ExternalMic(&state)));
        }
        if let Some(o) = &self.observer {
            let snap = o.latest();
            if snap.unavailable {
                self.detector.lock().set_observer_available(false);
            } else {
                if let Some(ObserverEvent::Hello {
                    screen_recording, ..
                }) = &snap.hello
                {
                    self.detector
                        .lock()
                        .set_observer_sees_windows(*screen_recording);
                }
                if !snap.apps.is_empty() {
                    out.extend(self.step(DetectorInput::Apps(&snap.apps)));
                }
                if let Some(w) = &snap.windows {
                    out.extend(self.step(DetectorInput::Windows(w)));
                }
                if !snap.roster.is_empty() {
                    out.extend(self.detector.lock().observe_roster(&snap.roster));
                }
            }
        }
        out
    }

    fn observer_event(&self, ev: &ObserverEvent) -> Vec<DetectorOutput> {
        match ev {
            ObserverEvent::Apps { apps } => self.step(DetectorInput::Apps(apps)),
            ObserverEvent::Windows(w) => self.step(DetectorInput::Windows(w)),
            ObserverEvent::Roster { participants, .. } => {
                self.detector.lock().observe_roster(participants)
            }
            ObserverEvent::Error { code, .. } if code == OBSERVER_UNAVAILABLE => {
                tracing::warn!("detection: observer unavailable; mic-only detection");
                self.detector.lock().set_observer_available(false);
                Vec::new()
            }
            ObserverEvent::Hello {
                screen_recording, ..
            } => {
                // Every (re)start of the helper says hello: its first `apps` is then not trusted to end a call,
                // and with window titles a prompt needs a call window.
                let mut d = self.detector.lock();
                d.set_observer_available(true);
                d.set_observer_sees_windows(*screen_recording);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn step(&self, input: DetectorInput<'_>) -> Vec<DetectorOutput> {
        let now = match &input {
            DetectorInput::Tick(t) => *t,
            _ => Instant::now(),
        };
        self.detector.lock().step_at(now, input)
    }

    fn controller(&self) -> Option<Arc<RecordingController>> {
        self.ctx.get().and_then(|c| c.controller.upgrade())
    }

    /// Acts on one detector output.
    pub fn route(&self, out: DetectorOutput) {
        let Some(ctx) = self.ctx.get() else {
            tracing::warn!(?out, "detection: no context attached; output dropped");
            return;
        };
        match out {
            DetectorOutput::CallDetected(call) => self.on_detected(ctx, call),
            DetectorOutput::CallTitleUpdated {
                call_id,
                title,
                participant_count,
            } => {
                if let Some(c) = self.controller() {
                    c.on_call_title(&call_id, &title, participant_count);
                }
            }
            DetectorOutput::CallEnded { call_id } => {
                events::emit_call_ended(
                    self.events.as_ref(),
                    &ipc::CallEndedEvent {
                        call_id: call_id.clone(),
                    },
                );
                ctx.hooks.call_gone(&call_id);
                let reason = if self.detector.lock().teams_running() {
                    StopReason::MicReleased
                } else {
                    StopReason::ProcessExit
                };
                if let Some(c) = self.controller() {
                    tokio::spawn(async move { c.on_call_ended(&call_id, reason).await });
                }
                ctx.hooks.state_changed();
            }
            DetectorOutput::CallIgnored { call_id } => {
                events::emit_call_ignored(
                    self.events.as_ref(),
                    &ipc::CallIgnoredEvent {
                        call_id: call_id.clone(),
                    },
                );
                ctx.hooks.call_gone(&call_id);
                ctx.hooks.state_changed();
            }
            DetectorOutput::Rejoined { call_id } => {
                let Some(c) = self.controller() else { return };
                let this_detector_link = self.self_ref.get().cloned();
                tokio::spawn(async move {
                    if !c.try_rejoin(&call_id).await {
                        tracing::info!(call_id = %call_id, "detection: rejoin declined; treating as a new call");
                        if let Some(d) = this_detector_link.and_then(|w| w.upgrade()) {
                            d.detector.lock().decline_rejoin(Instant::now());
                        }
                    }
                });
            }
        }
    }

    fn on_detected(&self, ctx: &DetectionContext, call: ipc::DetectedCall) {
        let controller = self.controller();
        let live = controller.as_ref().and_then(|c| c.live_meeting());
        let while_recording = live.is_some();
        let can_record = ctx.permissions.screen();
        let policy = ctx.settings.read().on_call;
        let ev = ipc::CallDetectedEvent {
            call: call.clone(),
            while_recording,
            can_record,
            blocked_reason: (!can_record).then_some(ipc::BlockedReason::ScreenPermission),
        };
        events::emit_call_detected(self.events.as_ref(), &ev);
        let action = decide(policy, can_record, while_recording);
        tracing::info!(call_id = %call.call_id, ?action, ?policy, can_record, while_recording, "call detected");
        match action {
            CallAction::Prompt => {
                self.step(DetectorInput::PromptShown);
                ctx.hooks.call_prompt(&call, false);
            }
            CallAction::PromptBlocked => ctx.hooks.call_prompt(&call, true),
            CallAction::StartRecording => {
                if let Some(c) = controller {
                    tokio::spawn(async move {
                        if let Err(e) = c.start(StartArgs::Teams { call }).await {
                            tracing::warn!(error = %e, "auto-record failed to start");
                        }
                    });
                }
            }
            CallAction::LogOnly => {}
            CallAction::OfferSwitch => {
                // A manual recording without a call adopts the Teams call silently (UI-SPEC 3 "Manual recording").
                let adopt = live.as_ref().is_some_and(|(_, call_id)| call_id.is_none());
                // Back-to-back calls with "always record": the live meeting's call is over (stop grace), so the new
                // call is not a competitor to ask about. Finish the old meeting now and record the new call;
                // otherwise HUD E would time out to "keep recording" a meeting that ends anyway, and the new call
                // would never be recorded.
                let other_call_in_grace = !adopt
                    && policy == OnCall::Always
                    && can_record
                    && live
                        .as_ref()
                        .is_some_and(|(_, id)| id.as_ref() != Some(&call.call_id))
                    && controller
                        .as_ref()
                        .is_some_and(|c| matches!(c.state(), ControllerState::Grace { .. }));
                if other_call_in_grace {
                    if let Some(c) = controller {
                        tokio::spawn(async move {
                            tracing::info!(call_id = %call.call_id, "new call during the stop grace; switching");
                            if let Err(e) = c.stop(StopCause::Switch).await {
                                tracing::warn!(error = %e, "switch: stop failed");
                            }
                            if let Err(e) = c.start(StartArgs::Teams { call }).await {
                                tracing::warn!(error = %e, "switch: auto-record failed to start");
                            }
                        });
                    }
                } else if adopt {
                    if let Some(c) = controller {
                        c.adopt_call(&call);
                    }
                    self.step(DetectorInput::RecordingStarted {
                        call_id: Some(&call.call_id),
                    });
                } else if live
                    .as_ref()
                    .is_some_and(|(_, id)| id.as_ref() != Some(&call.call_id))
                {
                    ctx.hooks.call_offer_switch(&call);
                }
            }
        }
        ctx.hooks.state_changed();
    }

    pub fn current_call(&self) -> Option<ipc::DetectedCall> {
        self.detector.lock().current_call().cloned()
    }

    /// The detector is prompting (state `detected`).
    pub fn is_prompting(&self) -> bool {
        matches!(self.detector.lock().state(), DetectorState::Detected { .. })
    }

    /// `ignore_call` → `call://ignored`.
    pub fn ignore(&self, call_id: &CallId) {
        let outputs = self.step(DetectorInput::UserIgnored(call_id));
        if outputs.is_empty() {
            // Not prompting (e.g. HUD E "Keep recording"): still tell the UI.
            events::emit_call_ignored(
                self.events.as_ref(),
                &ipc::CallIgnoredEvent {
                    call_id: call_id.clone(),
                },
            );
            if let Some(ctx) = self.ctx.get() {
                ctx.hooks.call_gone(call_id);
            }
        }
        for o in outputs {
            self.route(o);
        }
    }

    /// HUD A timed out (or was closed): `Ignored` by timeout, not by "Not now".
    pub fn prompt_timed_out(&self) {
        let outputs = self.step(DetectorInput::PromptTimedOut);
        for o in outputs {
            self.route(o);
        }
    }

    /// Screen Recording was granted: an A′ prompt becomes A with a fresh timer.
    pub fn screen_granted(&self) {
        let call = {
            let d = self.detector.lock();
            match d.state() {
                DetectorState::Detected { .. } => d.current_call().cloned(),
                _ => None,
            }
        };
        if let (Some(call), Some(ctx)) = (call, self.ctx.get()) {
            self.step(DetectorInput::PromptShown);
            ctx.hooks.call_prompt(&call, false);
        }
    }

    /// Bounds of the Teams call window (HUD placement).
    pub fn call_window_bounds(&self) -> Option<crate::platform_api::Rect> {
        let snap = self.observer.as_ref()?.latest();
        snap.windows
            .and_then(|w| w.call_window)
            .map(|cw| cw.bounds.into())
    }

    pub fn shared_mic_listener(&self) -> Option<Arc<MicListenerShared>> {
        self.mic_listener.clone()
    }

    pub fn shared_observer(&self) -> Option<ObserverShared> {
        self.observer.clone()
    }

    /// Sleep/wake decision input: call window still present or Teams still holds the mic.
    pub fn episode_evidence(&self) -> bool {
        self.detector.lock().episode_evidence()
    }

    /// Detector state name (diagnostics).
    pub fn state_name(&self) -> &'static str {
        self.detector.lock().state_name()
    }
}

impl DetectionLink for DetectionService {
    fn recording_started(&self, call_id: Option<&CallId>) {
        let outputs = self.step(DetectorInput::RecordingStarted { call_id });
        for o in outputs {
            self.route(o);
        }
    }

    fn recording_ended(&self) {
        let outputs = self.step(DetectorInput::RecordingEnded);
        for o in outputs {
            self.route(o);
        }
    }

    fn episode_evidence(&self) -> bool {
        DetectionService::episode_evidence(self)
    }
}

async fn recv_opt<T: Clone>(
    rx: &mut Option<tokio::sync::broadcast::Receiver<T>>,
) -> Result<T, tokio::sync::broadcast::error::RecvError> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_matrix() {
        use CallAction as A;
        use OnCall::*;
        let rows = [
            (Ask, true, false, A::Prompt),
            (Ask, false, false, A::PromptBlocked),
            (Always, true, false, A::StartRecording),
            (Always, false, false, A::PromptBlocked),
            (Never, true, false, A::LogOnly),
            (Never, false, false, A::LogOnly),
            (Ask, true, true, A::OfferSwitch),
            (Always, true, true, A::OfferSwitch),
            (Ask, false, true, A::OfferSwitch),
            (Never, true, true, A::LogOnly),
        ];
        for (policy, can, rec, want) in rows {
            assert_eq!(
                decide(policy, can, rec),
                want,
                "{policy:?} can={can} rec={rec}"
            );
        }
    }

    #[test]
    fn observer_hello_sets_window_capability_and_marks_a_restart() {
        use mt_capture::detector::DetectorConfig;
        let svc = DetectionService::new(
            TeamsDetector::new(DetectorConfig::default()),
            None,
            None,
            Arc::new(crate::events::CollectingSink::default()),
        );
        let hello = |screen_recording: bool| ObserverEvent::Hello {
            version: "1".into(),
            ax_trusted: true,
            screen_recording,
            adapter_version: "1".into(),
        };
        let apps: Vec<mt_capture::observer::ObservedApp> = serde_json::from_value(serde_json::json!([
            {"bundle_id": "com.microsoft.teams2", "pid": 100, "name": "Microsoft Teams", "helper_pids": [101]}
        ]))
        .expect("apps");
        svc.observer_event(&hello(true));
        svc.observer_event(&ObserverEvent::Apps { apps: apps.clone() });
        assert!(svc.detector.lock().observer_confirms_calls());
        // A restart: the first, empty, list does not make Teams quit.
        svc.observer_event(&hello(false));
        assert!(!svc.detector.lock().observer_confirms_calls());
        svc.observer_event(&ObserverEvent::Apps { apps: Vec::new() });
        assert!(svc.detector.lock().teams_running());
    }
}
