//! Teams detector state machine (BACKEND-SPEC 1.2.12, states and arrows in 4.2). Classifies only; spawns nothing.
//!
//! Inputs are folded into stored facts (mic ownership, watched apps, windows per owner) and then the state is
//! re-evaluated. Timers are deadlines checked on every input, so tests drive time explicitly with
//! [`TeamsDetector::step_at`] (or `Tick`) and never sleep. Non-tick inputs passed to [`TeamsDetector::step`] use
//! the time of the last `Tick`.
//!
//! Choices where 4.2 is silent or self-contradictory (revision R2, each noted at its arrow):
//! - `Cooldown` re-joins on a *rising* edge of `teams_has_mic`; when the cooldown expires while Teams still holds
//!   the mic (the user stopped mid-call) the episode goes to `Ignored` instead of re-prompting at once.
//! - `Ignored`/`Detected` emit `CallEnded` when the episode ends so the HUD/tray can clear the call.
//! - Teams quitting ends every state with a live call (`CallEnded`) and goes `Idle`.
//! - Without observer data (`apps` never seen / observer gave up) any external mic holder counts (mic-only dwell).
//!   With observer data, an unattributed external pid counts only while a Teams call window is visible
//!   (2.2.8 helper-pid heuristic).
//! - When the observer is healthy (it delivers `apps` and said in `hello` that it can read window titles, i.e.
//!   Screen Recording is granted) a prompt needs a call window: Teams holding the mic with no call window (the
//!   device-settings mic meter, a test call from Settings) never prompts. Without a healthy observer the mic-only
//!   dwell stays, as there is no other evidence.
//! - The pre-join lobby: the observer classifies it as a call window (it has the meeting title, and the protocol
//!   carries no lobby marker: the adapter's `control_labels.leave` is only used to filter tile labels and
//!   `hasLeaveControl` is not emitted). A lobby whose preview holds the mic therefore still prompts after the
//!   confirmed dwell. Telling it apart needs the observer to report a "Join now"/"Leave" control (MAC-CHECKLIST O-2).
//! - Teams leaving the `apps` list ends a call only once that is confirmed: by a second consecutive `apps` event
//!   without Teams or by the list staying so for `teams_gone_debounce_ms`. The first `apps` event after an observer
//!   (re)start does not count (a restarted helper can report an empty list before it has enumerated anything).

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use mt_core::ids::CallId;
use mt_core::ipc;

use crate::mic_listener::ExternalMicState;
use crate::observer::{ObservedApp, ObservedWindows, Participant};

/// Detector timings (BACKEND-SPEC 4.1) and the watched bundle prefixes.
#[derive(Clone, Debug)]
pub struct DetectorConfig {
    /// ["com.microsoft.teams"]
    pub bundle_prefixes: Vec<String>,
    /// Mic + call window → prompt after this dwell.
    pub dwell_confirmed_ms: u64,
    /// Mic only → prompt after this dwell.
    pub dwell_mic_only_ms: u64,
    /// HUD A timer.
    pub prompt_auto_dismiss_ms: u64,
    /// "Not now" suppression.
    pub ignore_cooldown_ms: u64,
    /// Same-episode re-join window after the call ended.
    pub resume_window_ms: u64,
    /// Evidence must stay gone this long before the call ends.
    pub call_end_confirm_ms: u64,
    /// Teams missing from the observer's `apps` must stay missing this long (or for two consecutive events) before
    /// it counts as quit.
    pub teams_gone_debounce_ms: u64,
}

/// Default of [`DetectorConfig::teams_gone_debounce_ms`].
pub const TEAMS_GONE_DEBOUNCE_MS: u64 = 5_000;

impl Default for DetectorConfig {
    fn default() -> Self {
        use crate::constants::*;
        Self {
            bundle_prefixes: vec!["com.microsoft.teams".to_owned()],
            dwell_confirmed_ms: DETECT_DWELL_CONFIRMED_MS,
            dwell_mic_only_ms: DETECT_DWELL_MIC_ONLY_MS,
            prompt_auto_dismiss_ms: PROMPT_AUTO_DISMISS_MS,
            ignore_cooldown_ms: IGNORE_COOLDOWN_MS,
            resume_window_ms: RESUME_WINDOW_MS,
            call_end_confirm_ms: CALL_END_CONFIRM_MS,
            teams_gone_debounce_ms: TEAMS_GONE_DEBOUNCE_MS,
        }
    }
}

/// The six states of BACKEND-SPEC 4.2.
#[derive(Clone, Debug)]
pub enum DetectorState {
    /// No Teams mic ownership, or Teams not running.
    Idle,
    /// Teams holds the mic; dwelling.
    Candidate {
        /// Dwell start.
        since: Instant,
        /// When a call window was first seen during the dwell.
        confirmed_at: Option<Instant>,
        /// Minted at entry, kept for the whole episode.
        call_id: CallId,
    },
    /// The prompt is (or should be) showing.
    Detected {
        /// Episode id.
        call_id: CallId,
        /// Set by `PromptShown`.
        prompt_shown_at: Option<Instant>,
        /// Meeting title, when known.
        title: Option<String>,
        /// Roster size, when known.
        participant_count: Option<u32>,
        /// Evidence disappeared at.
        evidence_lost_at: Option<Instant>,
    },
    /// "Not now" or the prompt timed out.
    Ignored {
        /// Episode id.
        call_id: CallId,
        /// Re-prompt not before.
        until: Instant,
        /// Evidence disappeared at.
        evidence_lost_at: Option<Instant>,
    },
    /// A recording is attached to this call.
    InCall {
        /// Episode id.
        call_id: CallId,
        /// Evidence disappeared at.
        mic_lost_at: Option<Instant>,
    },
    /// Episode over; a quick re-join maps to the same call.
    Cooldown {
        /// Episode id.
        call_id: CallId,
        /// Re-join window end.
        until: Instant,
    },
}

/// One detector input.
pub enum DetectorInput<'a> {
    /// Mic listener state changed.
    ExternalMic(&'a ExternalMicState),
    /// Observer `apps` (full set).
    Apps(&'a [ObservedApp]),
    /// Observer `windows` (one watched app).
    Windows(&'a ObservedWindows),
    /// The 1 s clock.
    Tick(Instant),
    /// HUD "Not now".
    UserIgnored(&'a CallId),
    /// The controller attached a recording (None: a manual recording not tied to a call).
    RecordingStarted {
        /// The attached call.
        call_id: Option<&'a CallId>,
    },
    /// The recording finished.
    RecordingEnded,
    /// HUD A became visible.
    PromptShown,
    /// HUD A timer expired.
    PromptTimedOut,
    /// The machine slept.
    SleepGap,
}

/// What the detector tells the controller.
#[derive(Clone, Debug, PartialEq)]
pub enum DetectorOutput {
    /// Prompt-worthy call.
    CallDetected(ipc::DetectedCall),
    /// New title (and roster size) for the current call.
    CallTitleUpdated {
        /// Episode id.
        call_id: CallId,
        /// Clean meeting title.
        title: String,
        /// Roster size, when known.
        participant_count: Option<u32>,
    },
    /// The episode is over (Teams quit when [`TeamsDetector::teams_running`] is false: reason process-exit).
    CallEnded {
        /// Episode id.
        call_id: CallId,
    },
    /// The prompt was declined or timed out.
    CallIgnored {
        /// Episode id.
        call_id: CallId,
    },
    /// Same episode resumed inside a grace or resume window.
    Rejoined {
        /// Episode id.
        call_id: CallId,
    },
}

/// The Teams call detector.
pub struct TeamsDetector {
    state: DetectorState,
    cfg: DetectorConfig,
    mic: Option<ExternalMicState>,
    apps: Vec<ObservedApp>,
    windows: Option<ObservedWindows>,
    current_call: Option<ipc::DetectedCall>,
    last_input_at: Option<Instant>,
    /// Windows per owner pid (the observer sends one `windows` per watched app).
    windows_by_owner: BTreeMap<u32, ObservedWindows>,
    /// An `apps` event arrived and the observer has not been declared unavailable.
    apps_seen: bool,
    participant_count: Option<u32>,
    prev_has_mic: bool,
    first_input_at: Option<Instant>,
    /// The last call of the episode, restored on re-join / ignore-after-cooldown.
    last_call: Option<ipc::DetectedCall>,
    recording: bool,
    /// The observer said (in `hello`) it can read window titles, so it can classify call windows.
    observer_sees_windows: bool,
    /// The observer (re)started and has not sent `apps` since.
    fresh_observer: bool,
    /// Teams vanished from `apps`, not yet confirmed: `(first seen, consecutive events counted)`.
    teams_gone: Option<(Instant, u32)>,
    /// The `apps` list that will be applied once Teams' absence is confirmed.
    pending_apps: Option<Vec<ObservedApp>>,
}

impl TeamsDetector {
    /// Idle detector.
    pub fn new(cfg: DetectorConfig) -> Self {
        Self {
            state: DetectorState::Idle,
            cfg,
            mic: None,
            apps: Vec::new(),
            windows: None,
            current_call: None,
            last_input_at: None,
            windows_by_owner: BTreeMap::new(),
            apps_seen: false,
            participant_count: None,
            prev_has_mic: false,
            first_input_at: None,
            last_call: None,
            recording: false,
            observer_sees_windows: false,
            fresh_observer: false,
            teams_gone: None,
            pending_apps: None,
        }
    }

    /// Applies one input at the time of the last `Tick` (or the input's own time for `Tick`).
    pub fn step(&mut self, input: DetectorInput<'_>) -> Vec<DetectorOutput> {
        let now = match &input {
            DetectorInput::Tick(t) => *t,
            _ => self.last_input_at.unwrap_or_else(Instant::now),
        };
        self.step_at(now, input)
    }

    /// Applies one input at an explicit time (tests, and callers that stamp their inputs).
    pub fn step_at(&mut self, now: Instant, input: DetectorInput<'_>) -> Vec<DetectorOutput> {
        self.last_input_at = Some(now);
        self.first_input_at.get_or_insert(now);
        let mut out = Vec::new();
        match input {
            DetectorInput::ExternalMic(state) => self.mic = Some(state.clone()),
            DetectorInput::Apps(apps) => self.on_apps(now, apps, &mut out),
            DetectorInput::Windows(w) => {
                self.windows_by_owner.insert(w.owner_pid, w.clone());
                self.windows = Some(w.clone());
                self.refresh_title(&mut out);
            }
            DetectorInput::Tick(_) => {}
            DetectorInput::UserIgnored(id) => match &self.state {
                DetectorState::Detected { call_id, .. } if call_id == id => {
                    self.ignore(now, &mut out);
                }
                _ => {
                    tracing::debug!(call_id = %id, state = self.state_name(), "ignore for a call that is not prompting")
                }
            },
            DetectorInput::RecordingStarted { call_id } => self.on_recording_started(call_id),
            DetectorInput::RecordingEnded => self.on_recording_ended(now),
            DetectorInput::PromptShown => {
                if let DetectorState::Detected {
                    prompt_shown_at, ..
                } = &mut self.state
                {
                    *prompt_shown_at = Some(now);
                }
            }
            DetectorInput::PromptTimedOut => {
                if matches!(self.state, DetectorState::Detected { .. }) {
                    self.ignore(now, &mut out);
                }
            }
            DetectorInput::SleepGap => self.on_sleep_gap(now),
        }
        if let Some((since, _)) = self.teams_gone
            && Self::elapsed(now, since, self.cfg.teams_gone_debounce_ms)
        {
            self.confirm_teams_gone(&mut out);
        }
        self.evaluate(now, &mut out);
        self.prev_has_mic = self.teams_has_mic();
        for o in &out {
            tracing::info!(output = ?o, state = self.state_name(), "detector");
        }
        out
    }

    // Revision R2: `DetectorInput` has no roster variant (frozen API), so the roster arrives through this method.
    /// The roster changed: updates `participant_count` (and emits a title update with the new count when a
    /// titled call is live).
    pub fn observe_roster(&mut self, participants: &[Participant]) -> Vec<DetectorOutput> {
        let count = Some(participants.len() as u32);
        if count == self.participant_count {
            return Vec::new();
        }
        self.participant_count = count;
        let mut out = Vec::new();
        let (call_id, title) = match &mut self.state {
            DetectorState::Detected {
                call_id,
                title,
                participant_count,
                ..
            } => {
                *participant_count = count;
                (call_id.clone(), title.clone())
            }
            DetectorState::InCall { call_id, .. } => (
                call_id.clone(),
                self.current_call.as_ref().and_then(|c| c.title.clone()),
            ),
            _ => return out,
        };
        if let Some(call) = self.current_call.as_mut() {
            call.participant_count = count;
        }
        if let Some(title) = title {
            out.push(DetectorOutput::CallTitleUpdated {
                call_id,
                title,
                participant_count: count,
            });
        }
        out
    }

    /// The observer is gone for this launch (or back): without it detection falls back to the mic-only dwell.
    ///
    /// `true` is reported by every `hello`, so it also marks an observer (re)start: the first `apps` event after it
    /// is not trusted to say that Teams quit.
    pub fn set_observer_available(&mut self, available: bool) {
        if available {
            self.fresh_observer = true;
        } else {
            self.apps_seen = false;
            self.apps.clear();
            self.windows = None;
            self.windows_by_owner.clear();
            self.observer_sees_windows = false;
            self.fresh_observer = false;
            self.teams_gone = None;
            self.pending_apps = None;
        }
    }

    /// What the observer's `hello` said about window titles (Screen Recording): with them it classifies call
    /// windows, and a prompt then needs one; without them detection keeps the mic-only dwell.
    pub fn set_observer_sees_windows(&mut self, yes: bool) {
        self.observer_sees_windows = yes;
    }

    /// The observer is delivering and can classify call windows: its "no call window" is meaningful.
    pub fn observer_confirms_calls(&self) -> bool {
        self.apps_seen && self.observer_sees_windows
    }

    // Revision R2: 4.2 "Cooldown → Candidate{NEW call_id} (controller declined the resume)" needs an input; added here.
    /// The controller declined a `Rejoined` (e.g. the last meeting is outside the resume window): the episode
    /// restarts as a new call.
    pub fn decline_rejoin(&mut self, now: Instant) {
        if matches!(self.state, DetectorState::InCall { .. }) && !self.recording {
            self.current_call = None;
            self.last_call = None;
            self.state = DetectorState::Candidate {
                since: now,
                confirmed_at: self.call_window().then_some(now),
                call_id: CallId::new(),
            };
        }
    }

    /// The call currently prompting, ignored or recorded.
    pub fn current_call(&self) -> Option<&ipc::DetectedCall> {
        self.current_call.as_ref()
    }

    /// The raw state.
    pub fn state(&self) -> &DetectorState {
        &self.state
    }

    /// "idle" | "candidate" | "detected" | "ignored" | "in_call" | "cooldown"
    pub fn state_name(&self) -> &'static str {
        match self.state {
            DetectorState::Idle => "idle",
            DetectorState::Candidate { .. } => "candidate",
            DetectorState::Detected { .. } => "detected",
            DetectorState::Ignored { .. } => "ignored",
            DetectorState::InCall { .. } => "in_call",
            DetectorState::Cooldown { .. } => "cooldown",
        }
    }

    /// Derived predicates of 4.2, exposed for the controller (sleep/wake decision) and tests.
    pub fn teams_running(&self) -> bool {
        self.teams_apps().next().is_some()
    }

    /// Teams (or, without observer data, any external process) holds the mic.
    pub fn teams_has_mic(&self) -> bool {
        let Some(mic) = &self.mic else {
            return false;
        };
        if !mic.external_active {
            return false;
        }
        if !self.apps_seen {
            // No observer: any external holder, with the longer mic-only dwell (no window is ever seen).
            return true;
        }
        if !self.teams_running() {
            return false;
        }
        if !mic.reliable {
            // Aggregate mode: teams_running && external_active.
            return true;
        }
        let pids: BTreeSet<u32> = self
            .teams_apps()
            .flat_map(|a| std::iter::once(a.pid).chain(a.helper_pids.iter().copied()))
            .collect();
        mic.pids.iter().any(|p| pids.contains(p)) || self.call_window()
    }

    /// A Teams call window is visible (observer).
    pub fn call_window(&self) -> bool {
        self.windows_by_owner
            .values()
            .any(|w| w.call_window.is_some())
    }

    /// `teams_has_mic || call_window`: keeps an episode alive.
    pub fn episode_evidence(&self) -> bool {
        self.teams_has_mic() || self.call_window()
    }

    fn teams_apps(&self) -> impl Iterator<Item = &ObservedApp> {
        self.apps.iter().filter(|a| self.is_teams(a))
    }

    fn is_teams(&self, app: &ObservedApp) -> bool {
        self.cfg
            .bundle_prefixes
            .iter()
            .any(|p| app.bundle_id.starts_with(p.as_str()))
    }

    fn on_apps(&mut self, now: Instant, apps: &[ObservedApp], out: &mut Vec<DetectorOutput>) {
        let fresh = std::mem::take(&mut self.fresh_observer);
        let teams_listed = apps.iter().any(|a| self.is_teams(a));
        if !teams_listed && self.teams_running() {
            // Not trusted on one event: a restarted observer can list nothing before it has enumerated the apps,
            // and ending the call here would end the recording as a process exit.
            let (_, events) = self.teams_gone.get_or_insert((now, 0));
            if !fresh {
                *events += 1;
            }
            let confirmed = *events >= 2;
            self.pending_apps = Some(apps.to_vec());
            tracing::info!(
                fresh,
                confirmed,
                "detector: Teams missing from the observer's apps"
            );
            if confirmed {
                self.confirm_teams_gone(out);
            }
            return;
        }
        self.teams_gone = None;
        self.pending_apps = None;
        self.apply_apps(apps.to_vec(), out);
    }

    fn confirm_teams_gone(&mut self, out: &mut Vec<DetectorOutput>) {
        self.teams_gone = None;
        let apps = self.pending_apps.take().unwrap_or_default();
        self.apply_apps(apps, out);
    }

    fn apply_apps(&mut self, apps: Vec<ObservedApp>, out: &mut Vec<DetectorOutput>) {
        self.apps = apps;
        self.apps_seen = true;
        let main_pids: BTreeSet<u32> = self.teams_apps().map(|a| a.pid).collect();
        self.windows_by_owner
            .retain(|pid, _| main_pids.contains(pid));
        if self
            .windows
            .as_ref()
            .is_some_and(|w| !main_pids.contains(&w.owner_pid))
        {
            self.windows = None;
        }
        if !self.teams_running() {
            self.on_teams_gone(out);
        }
    }

    fn current_title(&self) -> Option<String> {
        self.windows
            .as_ref()
            .filter(|w| w.call_window.is_some())
            .and_then(|w| w.meeting_title())
            .or_else(|| {
                self.windows_by_owner
                    .values()
                    .find_map(|w| w.meeting_title())
            })
    }

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    fn elapsed(now: Instant, since: Instant, ms: u64) -> bool {
        now.saturating_duration_since(since) >= Self::ms(ms)
    }

    fn evaluate(&mut self, now: Instant, out: &mut Vec<DetectorOutput>) {
        // Chained transitions (e.g. Idle → Candidate → Detected with a zero dwell) settle within a few passes.
        for _ in 0..4 {
            if !self.evaluate_once(now, out) {
                break;
            }
        }
    }

    /// One pass; returns true when the state changed.
    fn evaluate_once(&mut self, now: Instant, out: &mut Vec<DetectorOutput>) -> bool {
        let has_mic = self.teams_has_mic();
        let window = self.call_window();
        let evidence = has_mic || window;
        // A healthy observer that sees no call window means there is no call (device settings mic meter).
        let mic_only_allowed = !self.observer_confirms_calls();
        let confirm = self.cfg.call_end_confirm_ms;
        let cooldown_title = matches!(self.state, DetectorState::Cooldown { .. })
            .then(|| self.current_title())
            .flatten();
        match &mut self.state {
            // Idle --teams_has_mic--> Candidate. A window alone never starts (pre-join lobby).
            DetectorState::Idle => {
                if has_mic {
                    self.state = DetectorState::Candidate {
                        since: now,
                        confirmed_at: window.then_some(now),
                        call_id: CallId::new(),
                    };
                    return true;
                }
                false
            }
            DetectorState::Candidate {
                since,
                confirmed_at,
                call_id,
            } => {
                // Released before the dwell: no output.
                if !has_mic {
                    self.state = DetectorState::Idle;
                    return true;
                }
                if window && confirmed_at.is_none() {
                    *confirmed_at = Some(now);
                }
                let dwell_done = (window
                    && Self::elapsed(now, *since, self.cfg.dwell_confirmed_ms))
                    || (mic_only_allowed && Self::elapsed(now, *since, self.cfg.dwell_mic_only_ms));
                if !dwell_done {
                    return false;
                }
                let call_id = call_id.clone();
                let since = *since;
                let title = if window { self.current_title() } else { None };
                let in_progress_at_launch = self.first_input_at.is_some_and(|first| {
                    since.saturating_duration_since(first) <= Self::ms(self.cfg.dwell_confirmed_ms)
                });
                let call = ipc::DetectedCall {
                    call_id: call_id.clone(),
                    app: ipc::App::Teams,
                    title: title.clone(),
                    participant_count: self.participant_count,
                    detected_at: chrono::Utc::now(),
                    in_progress_at_launch,
                };
                self.current_call = Some(call.clone());
                self.last_call = Some(call.clone());
                self.state = DetectorState::Detected {
                    call_id,
                    prompt_shown_at: None,
                    title,
                    participant_count: self.participant_count,
                    evidence_lost_at: None,
                };
                out.push(DetectorOutput::CallDetected(call));
                true
            }
            DetectorState::Detected {
                call_id,
                prompt_shown_at,
                evidence_lost_at,
                ..
            } => {
                if evidence {
                    *evidence_lost_at = None;
                } else {
                    let lost = *evidence_lost_at.get_or_insert(now);
                    if Self::elapsed(now, lost, confirm) {
                        let call_id = call_id.clone();
                        self.end_episode_to_cooldown(now, call_id, out);
                        return true;
                    }
                }
                if let Some(shown) = *prompt_shown_at
                    && Self::elapsed(now, shown, self.cfg.prompt_auto_dismiss_ms)
                {
                    self.ignore(now, out);
                    return true;
                }
                false
            }
            DetectorState::Ignored {
                call_id,
                until,
                evidence_lost_at,
            } => {
                if evidence {
                    *evidence_lost_at = None;
                } else {
                    let lost = *evidence_lost_at.get_or_insert(now);
                    if Self::elapsed(now, lost, confirm) {
                        // Episode over; the cooldown is lifted because the next grab is a new call.
                        let call_id = call_id.clone();
                        self.current_call = None;
                        self.last_call = None;
                        self.state = DetectorState::Idle;
                        out.push(DetectorOutput::CallEnded { call_id });
                        return true;
                    }
                }
                // Re-prompt after the cooldown of the same long call (requires the mic so Candidate holds).
                if now >= *until && has_mic {
                    let call_id = call_id.clone();
                    self.current_call = None;
                    self.state = DetectorState::Candidate {
                        since: now,
                        confirmed_at: window.then_some(now),
                        call_id,
                    };
                    return true;
                }
                false
            }
            DetectorState::InCall {
                call_id,
                mic_lost_at,
            } => {
                if evidence {
                    *mic_lost_at = None;
                    return false;
                }
                let lost = *mic_lost_at.get_or_insert(now);
                if Self::elapsed(now, lost, confirm) {
                    let call_id = call_id.clone();
                    self.end_episode_to_cooldown(now, call_id, out);
                    return true;
                }
                false
            }
            DetectorState::Cooldown { call_id, until } => {
                // Revision R2: re-join needs a rising edge, otherwise "user stopped mid-call" would re-join at once.
                if has_mic && !self.prev_has_mic {
                    // Back-to-back meetings: joining the *next* meeting inside the window is a new call, not a
                    // re-join (it would otherwise be recorded into the previous meeting's folder). Only decided
                    // when both titles are known; an untitled re-grab stays a re-join.
                    let previous = self.last_call.as_ref().and_then(|c| c.title.clone());
                    if let (Some(now_title), Some(previous)) = (cooldown_title, previous)
                        && !now_title.eq_ignore_ascii_case(&previous)
                    {
                        tracing::info!(%previous, current = %now_title, "different meeting joined during cooldown; new call");
                        self.current_call = None;
                        self.last_call = None;
                        self.state = DetectorState::Candidate {
                            since: now,
                            confirmed_at: window.then_some(now),
                            call_id: CallId::new(),
                        };
                        return true;
                    }
                    let call_id = call_id.clone();
                    self.current_call = self.last_call.clone();
                    self.state = DetectorState::InCall {
                        call_id: call_id.clone(),
                        mic_lost_at: None,
                    };
                    out.push(DetectorOutput::Rejoined { call_id });
                    return true;
                }
                if now >= *until {
                    if has_mic {
                        // Revision R2: the user stopped recording while the call went on; do not re-prompt at once.
                        let call_id = call_id.clone();
                        self.current_call = self.last_call.clone();
                        self.state = DetectorState::Ignored {
                            call_id,
                            until: now + Self::ms(self.cfg.ignore_cooldown_ms),
                            evidence_lost_at: None,
                        };
                    } else {
                        self.last_call = None;
                        self.state = DetectorState::Idle;
                    }
                    return true;
                }
                false
            }
        }
    }

    fn end_episode_to_cooldown(
        &mut self,
        now: Instant,
        call_id: CallId,
        out: &mut Vec<DetectorOutput>,
    ) {
        self.current_call = None;
        self.state = DetectorState::Cooldown {
            call_id: call_id.clone(),
            until: now + Self::ms(self.cfg.resume_window_ms),
        };
        out.push(DetectorOutput::CallEnded { call_id });
    }

    fn ignore(&mut self, now: Instant, out: &mut Vec<DetectorOutput>) {
        if let DetectorState::Detected { call_id, .. } = &self.state {
            let call_id = call_id.clone();
            self.state = DetectorState::Ignored {
                call_id: call_id.clone(),
                until: now + Self::ms(self.cfg.ignore_cooldown_ms),
                evidence_lost_at: None,
            };
            out.push(DetectorOutput::CallIgnored { call_id });
        }
    }

    fn on_teams_gone(&mut self, out: &mut Vec<DetectorOutput>) {
        let ended = match &self.state {
            DetectorState::Detected { call_id, .. }
            | DetectorState::Ignored { call_id, .. }
            | DetectorState::InCall { call_id, .. } => Some(call_id.clone()),
            DetectorState::Idle
            | DetectorState::Candidate { .. }
            | DetectorState::Cooldown { .. } => None,
        };
        self.current_call = None;
        self.last_call = None;
        self.state = DetectorState::Idle;
        if let Some(call_id) = ended {
            // Process exit: no confirm wait.
            out.push(DetectorOutput::CallEnded { call_id });
        }
    }

    fn refresh_title(&mut self, out: &mut Vec<DetectorOutput>) {
        let Some(new_title) = self.current_title() else {
            return;
        };
        let call_id = match &mut self.state {
            DetectorState::Detected { call_id, title, .. } => {
                if title.as_deref() == Some(new_title.as_str()) {
                    return;
                }
                *title = Some(new_title.clone());
                call_id.clone()
            }
            DetectorState::InCall { call_id, .. } => {
                if self.current_call.as_ref().and_then(|c| c.title.as_deref())
                    == Some(new_title.as_str())
                {
                    return;
                }
                call_id.clone()
            }
            _ => return,
        };
        for call in [self.current_call.as_mut(), self.last_call.as_mut()]
            .into_iter()
            .flatten()
        {
            call.title = Some(new_title.clone());
        }
        out.push(DetectorOutput::CallTitleUpdated {
            call_id,
            title: new_title,
            participant_count: self.participant_count,
        });
    }

    fn on_recording_started(&mut self, call_id: Option<&CallId>) {
        self.recording = true;
        let Some(id) = call_id else {
            // A manual recording not tied to a call: the state is unchanged.
            return;
        };
        let same_episode = match &self.state {
            DetectorState::Candidate { call_id, .. }
            | DetectorState::Detected { call_id, .. }
            | DetectorState::Ignored { call_id, .. }
            | DetectorState::InCall { call_id, .. }
            | DetectorState::Cooldown { call_id, .. } => call_id == id,
            DetectorState::Idle => false,
        };
        if !same_episode {
            tracing::info!(call_id = %id, state = self.state_name(), "recording attached to a call the detector is not tracking");
            self.current_call = self.current_call.take().filter(|c| &c.call_id == id);
        } else if self.current_call.is_none() {
            self.current_call = self.last_call.clone().filter(|c| &c.call_id == id);
        }
        self.state = DetectorState::InCall {
            call_id: id.clone(),
            mic_lost_at: None,
        };
    }

    fn on_recording_ended(&mut self, now: Instant) {
        self.recording = false;
        if let DetectorState::InCall { call_id, .. } = &self.state {
            if self.episode_evidence() {
                self.state = DetectorState::Cooldown {
                    call_id: call_id.clone(),
                    until: now + Self::ms(self.cfg.resume_window_ms),
                };
            } else {
                self.current_call = None;
                self.last_call = None;
                self.state = DetectorState::Idle;
            }
        }
    }

    /// Timers restart from now; `Ignored.until` and `Cooldown.until` keep wall-clock semantics.
    fn on_sleep_gap(&mut self, now: Instant) {
        match &mut self.state {
            DetectorState::Candidate {
                since,
                confirmed_at,
                ..
            } => {
                *since = now;
                *confirmed_at = confirmed_at.map(|_| now);
            }
            DetectorState::Detected {
                evidence_lost_at, ..
            }
            | DetectorState::Ignored {
                evidence_lost_at, ..
            } => *evidence_lost_at = evidence_lost_at.map(|_| now),
            DetectorState::InCall { mic_lost_at, .. } => *mic_lost_at = mic_lost_at.map(|_| now),
            DetectorState::Idle | DetectorState::Cooldown { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEAMS_PID: u32 = 100;
    const HELPER_PID: u32 = 101;

    struct H {
        d: TeamsDetector,
        t0: Instant,
    }

    impl H {
        /// Detector with the observer reporting a running Teams (pid mode).
        fn new() -> Self {
            let mut h = Self::bare();
            h.apps(0, true);
            h
        }

        /// Detector without any observer data.
        fn bare() -> Self {
            Self {
                // The arrow tests below are written against a 5 s confirm; the shipped value has its own test.
                d: TeamsDetector::new(DetectorConfig {
                    call_end_confirm_ms: 5_000,
                    ..DetectorConfig::default()
                }),
                t0: Instant::now(),
            }
        }

        fn at(&self, ms: u64) -> Instant {
            self.t0 + Duration::from_millis(ms)
        }

        fn apps(&mut self, ms: u64, running: bool) -> Vec<DetectorOutput> {
            let apps: Vec<ObservedApp> = if running {
                vec![serde_json::from_value(serde_json::json!({
                    "bundle_id": "com.microsoft.teams2", "pid": TEAMS_PID, "name": "Microsoft Teams",
                    "helper_pids": [HELPER_PID]
                }))
                .expect("app")]
            } else {
                Vec::new()
            };
            self.d.step_at(self.at(ms), DetectorInput::Apps(&apps))
        }

        fn mic(&mut self, ms: u64, pids: &[u32]) -> Vec<DetectorOutput> {
            let state = ExternalMicState {
                reliable: true,
                external_active: !pids.is_empty(),
                pids: pids.to_vec(),
            };
            self.d
                .step_at(self.at(ms), DetectorInput::ExternalMic(&state))
        }

        fn aggregate(&mut self, ms: u64, active: bool) -> Vec<DetectorOutput> {
            let state = ExternalMicState {
                reliable: false,
                external_active: active,
                pids: Vec::new(),
            };
            self.d
                .step_at(self.at(ms), DetectorInput::ExternalMic(&state))
        }

        fn window(&mut self, ms: u64, title: Option<&str>) -> Vec<DetectorOutput> {
            let call_window = title.map(|t| {
                serde_json::json!({"id": 7, "title": format!("{t} | Microsoft Teams"),
                    "bounds": {"x": 0, "y": 0, "w": 800, "h": 600}})
            });
            let w: ObservedWindows = serde_json::from_value(serde_json::json!({
                "owner_pid": TEAMS_PID, "call_window": call_window
            }))
            .expect("windows");
            self.d.step_at(self.at(ms), DetectorInput::Windows(&w))
        }

        fn tick(&mut self, ms: u64) -> Vec<DetectorOutput> {
            let now = self.at(ms);
            self.d.step_at(now, DetectorInput::Tick(now))
        }

        /// Ticks every second over `from..=to` (ms), collecting outputs.
        fn ticks(&mut self, from: u64, to: u64) -> Vec<DetectorOutput> {
            let mut out = Vec::new();
            let mut ms = from;
            while ms <= to {
                out.extend(self.tick(ms));
                ms += 1000;
            }
            out
        }

        fn input(&mut self, ms: u64, input: DetectorInput<'_>) -> Vec<DetectorOutput> {
            self.d.step_at(self.at(ms), input)
        }

        fn call_id(&self) -> CallId {
            match self.d.state() {
                DetectorState::Candidate { call_id, .. }
                | DetectorState::Detected { call_id, .. }
                | DetectorState::Ignored { call_id, .. }
                | DetectorState::InCall { call_id, .. }
                | DetectorState::Cooldown { call_id, .. } => call_id.clone(),
                DetectorState::Idle => panic!("idle has no call id"),
            }
        }

        /// Teams grabs the mic at t=0 with a titled call window; detected at 3 s.
        fn detected(&mut self) -> CallId {
            self.window(0, Some("Q4 planning sync"));
            self.mic(0, &[HELPER_PID]);
            let out = self.ticks(1000, 3000);
            assert!(
                matches!(out.as_slice(), [DetectorOutput::CallDetected(_)]),
                "{out:?}"
            );
            self.call_id()
        }

        fn in_call(&mut self) -> CallId {
            let id = self.detected();
            self.input(3500, DetectorInput::RecordingStarted { call_id: Some(&id) });
            assert_eq!(self.d.state_name(), "in_call");
            id
        }
    }

    fn ended(id: &CallId) -> DetectorOutput {
        DetectorOutput::CallEnded {
            call_id: id.clone(),
        }
    }

    // ---- one test per arrow of 4.2 ----

    #[test]
    fn idle_to_candidate_on_teams_mic() {
        let mut h = H::new();
        assert_eq!(h.d.state_name(), "idle");
        assert!(h.mic(0, &[HELPER_PID]).is_empty());
        assert_eq!(h.d.state_name(), "candidate");
        // A non-Teams process holding the mic does not count when no call window is visible.
        let mut other = H::new();
        other.mic(0, &[999]);
        assert_eq!(other.d.state_name(), "idle");
    }

    #[test]
    fn idle_window_alone_stays_idle() {
        let mut h = H::new();
        assert!(h.window(0, Some("Lobby")).is_empty());
        assert!(h.ticks(1000, 30_000).is_empty());
        assert_eq!(h.d.state_name(), "idle");
    }

    #[test]
    fn candidate_released_before_dwell_goes_idle_without_output() {
        let mut h = H::new();
        h.mic(0, &[TEAMS_PID]);
        h.tick(1000);
        assert!(h.mic(2000, &[]).is_empty());
        assert_eq!(h.d.state_name(), "idle");
        assert!(h.ticks(3000, 15_000).is_empty());
    }

    #[test]
    fn candidate_confirmed_dwell_detects_with_title() {
        let mut h = H::new();
        h.window(0, Some("Q4 planning sync"));
        h.mic(0, &[HELPER_PID]);
        assert!(h.tick(2000).is_empty());
        let out = h.tick(3000);
        let [DetectorOutput::CallDetected(call)] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(call.title.as_deref(), Some("Q4 planning sync"));
        assert_eq!(call.app, ipc::App::Teams);
        assert_eq!(h.d.state_name(), "detected");
        assert_eq!(h.d.current_call().map(|c| &c.call_id), Some(&call.call_id));
    }

    #[test]
    fn candidate_mic_only_dwell_detects_without_title() {
        let mut h = H::new();
        h.mic(0, &[HELPER_PID]);
        assert!(h.ticks(1000, 9000).is_empty());
        let out = h.tick(10_000);
        let [DetectorOutput::CallDetected(call)] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(call.title, None);
    }

    #[test]
    fn detected_recording_started_goes_in_call() {
        let mut h = H::new();
        let id = h.detected();
        assert!(
            h.input(4000, DetectorInput::RecordingStarted { call_id: Some(&id) })
                .is_empty()
        );
        assert!(
            matches!(h.d.state(), DetectorState::InCall { call_id, mic_lost_at: None } if *call_id == id)
        );
    }

    #[test]
    fn detected_user_ignored_goes_ignored() {
        let mut h = H::new();
        let id = h.detected();
        let out = h.input(4000, DetectorInput::UserIgnored(&id));
        assert_eq!(
            out,
            vec![DetectorOutput::CallIgnored {
                call_id: id.clone()
            }]
        );
        let DetectorState::Ignored { until, .. } = h.d.state() else {
            panic!("{:?}", h.d.state())
        };
        assert_eq!(*until, h.at(4000 + IGNORE_COOLDOWN));
        // An ignore for another id is a no-op.
        let mut h2 = H::new();
        h2.detected();
        assert!(
            h2.input(4000, DetectorInput::UserIgnored(&CallId::new()))
                .is_empty()
        );
        assert_eq!(h2.d.state_name(), "detected");
    }

    const IGNORE_COOLDOWN: u64 = crate::constants::IGNORE_COOLDOWN_MS;

    #[test]
    fn detected_prompt_auto_dismiss_goes_ignored() {
        let mut h = H::new();
        let id = h.detected();
        h.input(3000, DetectorInput::PromptShown);
        assert!(h.ticks(4000, 22_000).is_empty());
        assert_eq!(
            h.tick(23_000),
            vec![DetectorOutput::CallIgnored {
                call_id: id.clone()
            }]
        );
        assert_eq!(h.d.state_name(), "ignored");
        // The explicit HUD timer input does the same.
        let mut h2 = H::new();
        let id2 = h2.detected();
        assert_eq!(
            h2.input(5000, DetectorInput::PromptTimedOut),
            vec![DetectorOutput::CallIgnored { call_id: id2 }]
        );
    }

    #[test]
    fn detected_evidence_lost_for_confirm_goes_cooldown() {
        let mut h = H::new();
        let id = h.detected();
        h.window(4000, None);
        h.mic(4000, &[]);
        assert!(h.ticks(5000, 8000).is_empty());
        assert_eq!(h.tick(9000), vec![ended(&id)]);
        let DetectorState::Cooldown { until, .. } = h.d.state() else {
            panic!("{:?}", h.d.state())
        };
        assert_eq!(*until, h.at(9000 + crate::constants::RESUME_WINDOW_MS));
    }

    #[test]
    fn detected_title_change_emits_update() {
        let mut h = H::new();
        let id = h.detected();
        let out = h.window(4000, Some("Renamed sync"));
        assert_eq!(
            out,
            vec![DetectorOutput::CallTitleUpdated {
                call_id: id,
                title: "Renamed sync".into(),
                participant_count: None
            }]
        );
        // Same title again: nothing.
        assert!(h.window(5000, Some("Renamed sync")).is_empty());
    }

    #[test]
    fn ignored_evidence_lost_goes_idle() {
        let mut h = H::new();
        let id = h.detected();
        h.input(4000, DetectorInput::UserIgnored(&id));
        h.window(5000, None);
        h.mic(5000, &[]);
        assert!(h.ticks(6000, 9000).is_empty());
        // Revision R2: CallEnded is emitted so the tray can clear the call.
        assert_eq!(h.tick(10_000), vec![ended(&id)]);
        assert_eq!(h.d.state_name(), "idle");
        // The next grab is a new call (cooldown lifted).
        h.mic(11_000, &[HELPER_PID]);
        assert_ne!(h.call_id(), id);
    }

    #[test]
    fn ignored_until_elapsed_with_evidence_reprompts_same_call() {
        let mut h = H::new();
        let id = h.detected();
        h.input(4000, DetectorInput::UserIgnored(&id));
        assert!(h.tick(4000 + IGNORE_COOLDOWN - 1000).is_empty());
        assert_eq!(h.d.state_name(), "ignored");
        h.tick(4000 + IGNORE_COOLDOWN);
        assert!(matches!(h.d.state(), DetectorState::Candidate { call_id, .. } if *call_id == id));
        let out = h.tick(4000 + IGNORE_COOLDOWN + 3000);
        let [DetectorOutput::CallDetected(call)] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(call.call_id, id);
    }

    #[test]
    fn ignored_recording_started_goes_in_call() {
        let mut h = H::new();
        let id = h.detected();
        h.input(4000, DetectorInput::UserIgnored(&id));
        h.input(5000, DetectorInput::RecordingStarted { call_id: Some(&id) });
        assert!(matches!(h.d.state(), DetectorState::InCall { call_id, .. } if *call_id == id));
        assert_eq!(h.d.current_call().map(|c| c.call_id.clone()), Some(id));
    }

    /// With the shipped timings a hang-up is reported on the first tick a second after both signals are gone.
    #[test]
    fn hanging_up_is_reported_within_a_second_or_two() {
        let mut h = H {
            d: TeamsDetector::new(DetectorConfig::default()),
            t0: Instant::now(),
        };
        h.apps(0, true);
        let id = h.in_call();
        // Presenting (no window, microphone held) and a mute (window, no microphone) still do not end it.
        h.window(10_000, None);
        assert!(h.ticks(11_000, 60_000).is_empty());
        h.window(61_000, Some("Q4 planning sync"));
        h.mic(70_000, &[]);
        assert!(h.ticks(71_000, 120_000).is_empty());
        h.mic(121_000, &[HELPER_PID]);
        // Hang-up at 300.0 s: the window poll and the microphone event arrive, the next tick reports it.
        h.mic(300_000, &[]);
        h.window(300_400, None);
        assert!(h.tick(301_000).is_empty());
        assert_eq!(h.tick(302_000), vec![ended(&id)]);
    }

    /// While he presents, Teams replaces the meeting window with a compact one and a "Sharing Indicator", so the
    /// call window can vanish for as long as the share lasts; a mute can drop the microphone briefly. Neither
    /// alone ends the call. Only both together, held for the confirm time, do (17 Nov: reported 8 to 10 s after
    /// the last word).
    #[test]
    fn presenting_or_a_short_mute_does_not_end_the_call_but_hanging_up_does() {
        let mut h = H::new();
        let id = h.in_call();
        // Starts presenting: no call window for two minutes, Teams still holds the microphone.
        h.window(10_000, None);
        assert!(h.ticks(11_000, 130_000).is_empty());
        // Stops presenting: the window is back.
        assert!(h.window(131_000, Some("Q4 planning sync")).is_empty());
        // The microphone drops for two minutes while the window is there.
        h.mic(140_000, &[]);
        assert!(h.ticks(141_000, 260_000).is_empty());
        h.mic(261_000, &[HELPER_PID]);
        // Both gone for under the confirm time (a window being recreated): still in the call.
        h.window(270_000, None);
        h.mic(270_000, &[]);
        assert!(h.ticks(271_000, 273_000).is_empty());
        h.window(274_000, Some("Q4 planning sync"));
        h.mic(274_000, &[HELPER_PID]);
        assert!(h.ticks(275_000, 290_000).is_empty());
        assert_eq!(h.d.state_name(), "in_call");
        // Hangs up: both gone and staying gone.
        h.window(300_000, None);
        h.mic(300_000, &[]);
        assert!(h.ticks(301_000, 304_000).is_empty());
        assert_eq!(h.tick(305_000), vec![ended(&id)]);
    }

    #[test]
    fn in_call_title_change_emits_update() {
        let mut h = H::new();
        let id = h.in_call();
        assert_eq!(
            h.window(5000, Some("Launch review")),
            vec![DetectorOutput::CallTitleUpdated {
                call_id: id,
                title: "Launch review".into(),
                participant_count: None
            }]
        );
        assert_eq!(
            h.d.current_call().and_then(|c| c.title.as_deref()),
            Some("Launch review")
        );
    }

    #[test]
    fn in_call_evidence_lost_sets_mic_lost_at() {
        let mut h = H::new();
        h.in_call();
        h.window(5000, None);
        h.mic(5000, &[]);
        assert!(
            matches!(h.d.state(), DetectorState::InCall { mic_lost_at: Some(t), .. } if *t == h.at(5000))
        );
    }

    #[test]
    fn in_call_confirmed_loss_goes_cooldown() {
        let mut h = H::new();
        let id = h.in_call();
        h.window(5000, None);
        h.mic(5000, &[]);
        assert!(h.ticks(6000, 9000).is_empty());
        assert_eq!(h.tick(10_000), vec![ended(&id)]);
        assert_eq!(h.d.state_name(), "cooldown");
    }

    #[test]
    fn in_call_evidence_returns_before_confirm() {
        let mut h = H::new();
        h.in_call();
        h.mic(5000, &[]);
        h.window(5000, None);
        h.tick(7000);
        h.mic(8000, &[HELPER_PID]);
        assert!(matches!(
            h.d.state(),
            DetectorState::InCall {
                mic_lost_at: None,
                ..
            }
        ));
        assert!(h.ticks(9000, 30_000).is_empty());
    }

    #[test]
    fn in_call_recording_ended_with_evidence_goes_cooldown() {
        let mut h = H::new();
        let id = h.in_call();
        assert!(h.input(6000, DetectorInput::RecordingEnded).is_empty());
        assert!(matches!(h.d.state(), DetectorState::Cooldown { call_id, .. } if *call_id == id));
    }

    #[test]
    fn in_call_recording_ended_without_evidence_goes_idle() {
        let mut h = H::new();
        h.in_call();
        h.window(5000, None);
        h.mic(5000, &[]);
        h.input(6000, DetectorInput::RecordingEnded);
        assert_eq!(h.d.state_name(), "idle");
    }

    #[test]
    fn cooldown_mic_returns_rejoins_same_call() {
        let mut h = H::new();
        let id = h.in_call();
        h.window(5000, None);
        h.mic(5000, &[]);
        h.ticks(6000, 10_000);
        assert_eq!(h.d.state_name(), "cooldown");
        let out = h.mic(30_000, &[HELPER_PID]);
        assert_eq!(
            out,
            vec![DetectorOutput::Rejoined {
                call_id: id.clone()
            }]
        );
        assert!(matches!(h.d.state(), DetectorState::InCall { call_id, .. } if *call_id == id));
    }

    #[test]
    fn cooldown_mic_for_a_different_meeting_is_a_new_call() {
        // Back-to-back: "Q4 planning sync" ends, "Design review" is joined 20 s later.
        let mut h = H::new();
        let id = h.in_call();
        h.window(5000, None);
        h.mic(5000, &[]);
        h.ticks(6000, 10_000);
        assert_eq!(h.d.state_name(), "cooldown");
        assert!(h.window(25_000, Some("Design review")).is_empty(), "lobby");
        let out = h.mic(30_000, &[HELPER_PID]);
        assert!(
            !out.iter()
                .any(|o| matches!(o, DetectorOutput::Rejoined { .. })),
            "{out:?}"
        );
        assert_eq!(h.d.state_name(), "candidate");
        assert_ne!(h.call_id(), id);
        let out = h.ticks(31_000, 33_000);
        assert!(
            matches!(out.as_slice(), [DetectorOutput::CallDetected(c)]
                if c.call_id != id && c.title.as_deref() == Some("Design review")),
            "{out:?}"
        );
    }

    #[test]
    fn cooldown_mic_for_the_same_meeting_rejoins() {
        let mut h = H::new();
        let id = h.in_call();
        h.window(5000, None);
        h.mic(5000, &[]);
        h.ticks(6000, 10_000);
        h.window(29_000, Some("Q4 planning sync"));
        let out = h.mic(30_000, &[HELPER_PID]);
        assert_eq!(out, vec![DetectorOutput::Rejoined { call_id: id }]);
    }

    #[test]
    fn cooldown_rejoin_declined_starts_new_candidate() {
        let mut h = H::new();
        let id = h.in_call();
        h.window(5000, None);
        h.mic(5000, &[]);
        h.ticks(6000, 10_000);
        h.input(11_000, DetectorInput::RecordingEnded);
        h.mic(30_000, &[HELPER_PID]);
        h.d.decline_rejoin(h.at(30_000));
        assert_eq!(h.d.state_name(), "candidate");
        assert_ne!(h.call_id(), id);
        let out = h.ticks(31_000, 40_000);
        assert!(
            matches!(out.as_slice(), [DetectorOutput::CallDetected(c)] if c.call_id != id),
            "{out:?}"
        );
    }

    #[test]
    fn cooldown_until_elapsed_goes_idle() {
        let mut h = H::new();
        h.in_call();
        h.window(5000, None);
        h.mic(5000, &[]);
        h.ticks(6000, 10_000);
        let until = 10_000 + crate::constants::RESUME_WINDOW_MS;
        assert!(h.tick(until - 1000).is_empty());
        assert_eq!(h.d.state_name(), "cooldown");
        assert!(h.tick(until).is_empty());
        assert_eq!(h.d.state_name(), "idle");
    }

    #[test]
    fn cooldown_expiry_while_mic_held_goes_ignored() {
        // Revision R2: the user stopped recording mid-call; the expiry must not re-prompt immediately.
        let mut h = H::new();
        let id = h.in_call();
        h.input(6000, DetectorInput::RecordingEnded);
        let out = h.ticks(7000, 7000 + crate::constants::RESUME_WINDOW_MS);
        assert!(out.is_empty(), "{out:?}");
        assert!(matches!(h.d.state(), DetectorState::Ignored { call_id, .. } if *call_id == id));
    }

    #[test]
    fn sleep_gap_restarts_dwell_and_confirm_timers() {
        let mut h = H::new();
        h.mic(0, &[HELPER_PID]);
        h.tick(8000);
        h.input(9000, DetectorInput::SleepGap);
        assert!(h.tick(10_000).is_empty(), "dwell restarted at the gap");
        assert!(h.ticks(11_000, 18_000).is_empty());
        assert!(matches!(
            h.tick(19_000).as_slice(),
            [DetectorOutput::CallDetected(_)]
        ));

        let mut h = H::new();
        let id = h.in_call();
        h.window(5000, None);
        h.mic(5000, &[]);
        h.tick(8000);
        h.input(9000, DetectorInput::SleepGap);
        assert!(
            h.ticks(10_000, 13_000).is_empty(),
            "confirm restarted at the gap"
        );
        assert_eq!(h.tick(14_000), vec![ended(&id)]);
    }

    #[test]
    fn teams_quit_ends_call_on_the_second_event_or_after_the_debounce() {
        let mut h = H::new();
        let id = h.in_call();
        assert!(h.apps(5000, false).is_empty(), "one event is not trusted");
        assert!(h.d.teams_running());
        assert_eq!(h.apps(5500, false), vec![ended(&id)]);
        assert_eq!(h.d.state_name(), "idle");
        assert!(!h.d.teams_running());
        // One event, then the list stays empty for the debounce.
        let mut h = H::new();
        let id = h.in_call();
        assert!(h.apps(5000, false).is_empty());
        assert!(h.ticks(6000, 9000).is_empty());
        assert_eq!(h.tick(10_000), vec![ended(&id)]);
        assert!(!h.d.teams_running());
        // Candidate just goes idle silently.
        let mut h = H::new();
        h.mic(0, &[HELPER_PID]);
        h.apps(1000, false);
        assert!(h.apps(1500, false).is_empty());
        assert_eq!(h.d.state_name(), "idle");
    }

    #[test]
    fn observer_restart_reporting_no_apps_does_not_end_the_call() {
        let mut h = H::new();
        let id = h.in_call();
        // The helper restarts: hello, then an empty list before it has enumerated anything, then the real list.
        h.d.set_observer_available(true);
        assert!(h.apps(10_000, false).is_empty());
        assert_eq!(h.d.state_name(), "in_call");
        assert!(h.d.teams_running(), "the empty list is not applied yet");
        assert!(h.tick(11_000).is_empty());
        assert!(h.apps(12_000, true).is_empty());
        let out = h.ticks(13_000, 60_000);
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(h.d.state_name(), "in_call");
        // The first event after a restart does not count towards the two consecutive ones.
        h.d.set_observer_available(true);
        assert!(h.apps(61_000, false).is_empty());
        assert!(h.apps(61_500, false).is_empty());
        assert_eq!(h.d.state_name(), "in_call");
        // Teams really quit: the list stays empty, and the call ends after the debounce.
        assert!(h.ticks(62_000, 65_000).is_empty());
        assert_eq!(h.tick(66_000), vec![ended(&id)]);
        assert!(!h.d.teams_running());
    }

    #[test]
    fn healthy_observer_needs_a_call_window_to_prompt() {
        let mut h = H::new();
        h.d.set_observer_sees_windows(true);
        assert!(h.d.observer_confirms_calls());
        // Teams' device settings mic meter: Teams holds the mic, no call window, no roster.
        h.mic(0, &[HELPER_PID]);
        let out = h.ticks(1000, 600_000);
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(h.d.state_name(), "candidate");
        // Released: nothing happened.
        h.mic(601_000, &[]);
        assert_eq!(h.d.state_name(), "idle");
        // A real call: the mic and a call window.
        h.mic(700_000, &[HELPER_PID]);
        h.window(700_000, Some("Q4 planning sync"));
        let out = h.ticks(701_000, 703_000);
        assert!(
            matches!(out.as_slice(), [DetectorOutput::CallDetected(c)] if c.title.as_deref() == Some("Q4 planning sync")),
            "{out:?}"
        );
    }

    #[test]
    fn mic_only_detection_stays_without_a_healthy_observer() {
        // The observer runs but cannot read window titles (no Screen Recording): mic-only dwell.
        let mut h = H::new();
        h.d.set_observer_sees_windows(false);
        h.mic(0, &[HELPER_PID]);
        assert!(h.ticks(1000, 9000).is_empty());
        assert!(matches!(
            h.tick(10_000).as_slice(),
            [DetectorOutput::CallDetected(_)]
        ));
        // The observer gave up: the same.
        let mut h = H::new();
        h.d.set_observer_sees_windows(true);
        h.d.set_observer_available(false);
        assert!(!h.d.observer_confirms_calls());
        h.mic(0, &[HELPER_PID]);
        assert!(matches!(
            h.ticks(1000, 10_000).as_slice(),
            [DetectorOutput::CallDetected(_)]
        ));
    }

    /// Documents a known gap: the observer reports the pre-join lobby as a call window and carries no lobby
    /// marker, so a lobby whose preview holds the mic prompts like a call (see the module notes).
    #[test]
    fn lobby_holding_the_mic_is_indistinguishable_from_a_call() {
        let mut h = H::new();
        h.d.set_observer_sees_windows(true);
        h.window(0, Some("Q4 planning sync"));
        h.mic(0, &[HELPER_PID]);
        assert!(matches!(
            h.ticks(1000, 3000).as_slice(),
            [DetectorOutput::CallDetected(_)]
        ));
    }

    #[test]
    fn aggregate_mode_needs_teams_running() {
        let mut h = H::new();
        h.aggregate(0, true);
        assert!(h.d.teams_has_mic());
        assert_eq!(h.d.state_name(), "candidate");
        h.apps(1000, false);
        h.apps(1500, false);
        h.aggregate(2000, true);
        assert!(!h.d.teams_has_mic());
        assert_eq!(h.d.state_name(), "idle");
    }

    #[test]
    fn without_observer_any_external_holder_uses_mic_only_dwell() {
        let mut h = H::bare();
        h.mic(0, &[4242]);
        assert_eq!(h.d.state_name(), "candidate");
        assert!(h.ticks(1000, 9000).is_empty());
        assert!(
            matches!(h.tick(10_000).as_slice(), [DetectorOutput::CallDetected(c)] if c.title.is_none())
        );
        // Observer declared unavailable later behaves the same.
        let mut h = H::new();
        h.d.set_observer_available(false);
        h.mic(0, &[4242]);
        assert_eq!(h.d.state_name(), "candidate");
    }

    #[test]
    fn roster_sets_participant_count() {
        let mut h = H::new();
        let id = h.in_call();
        let roster: Vec<Participant> = serde_json::from_value(serde_json::json!([
            {"name": "Ada"}, {"name": "Grace"}, {"name": "Linus"}
        ]))
        .expect("roster");
        assert_eq!(
            h.d.observe_roster(&roster),
            vec![DetectorOutput::CallTitleUpdated {
                call_id: id,
                title: "Q4 planning sync".into(),
                participant_count: Some(3)
            }]
        );
        assert!(h.d.observe_roster(&roster).is_empty());
        assert_eq!(
            h.d.current_call().and_then(|c| c.participant_count),
            Some(3)
        );
    }

    // ---- named scenarios ----

    #[test]
    fn mute_unmute_flicker_does_not_end_a_call() {
        let mut h = H::new();
        h.in_call();
        // No call window (compact view lost) and the mic released for 2 s.
        h.window(10_000, None);
        h.mic(10_000, &[]);
        h.ticks(10_000, 12_000);
        h.mic(12_000, &[HELPER_PID]);
        let out = h.ticks(12_000, 120_000);
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(h.d.state_name(), "in_call");
    }

    #[test]
    fn pre_join_lobby_never_prompts() {
        let mut h = H::new();
        // Lobby: a call-like window, camera preview, but nobody holds the mic.
        h.window(0, Some("Q4 planning sync"));
        let out = h.ticks(1000, 600_000);
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(h.d.state_name(), "idle");
        // Joining (mic grab) then prompts after the confirmed dwell.
        h.mic(601_000, &[HELPER_PID]);
        assert!(matches!(
            h.tick(604_000).as_slice(),
            [DetectorOutput::CallDetected(_)]
        ));
    }

    #[test]
    fn second_meeting_gets_new_call_id_after_cooldown_expires() {
        let mut h = H::new();
        let first = h.in_call();
        h.window(60_000, None);
        h.mic(60_000, &[]);
        h.ticks(61_000, 65_000);
        h.input(66_000, DetectorInput::RecordingEnded);
        assert_eq!(h.d.state_name(), "cooldown");
        h.ticks(66_000, 66_000 + crate::constants::RESUME_WINDOW_MS);
        assert_eq!(h.d.state_name(), "idle");
        // Same Teams process, next meeting.
        let start = 200_000;
        h.window(start, Some("Weekly 1:1"));
        h.mic(start, &[HELPER_PID]);
        let out = h.ticks(start + 1000, start + 3000);
        let [DetectorOutput::CallDetected(call)] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_ne!(call.call_id, first);
        assert_eq!(call.title.as_deref(), Some("Weekly 1:1"));
    }
}
