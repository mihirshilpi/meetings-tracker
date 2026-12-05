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
use crate::observer::{CallControls, ObservedApp, ObservedWindows, Participant, WindowInfo};

/// Detector timings (BACKEND-SPEC 4.1) and the watched bundle prefixes.
#[derive(Clone, Debug)]
pub struct DetectorConfig {
    /// The app this detector watches; stamped on every call it reports.
    pub app: ipc::App,
    /// How "the app holds the microphone" is decided.
    pub mic_rule: MicRule,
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

/// How a detector decides that its app holds the microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicRule {
    /// Teams: the app's pids hold it, or any process does while a call window is up; without observer data any
    /// external holder counts (the longer mic-only dwell applies).
    Legacy,
    /// Native apps other than Teams (Zoom, Slack): the app's own pids hold it, or any process does while the
    /// app's call window is up. The app's pids alone are enough to prompt after the mic-only dwell, because the
    /// window rules of these apps are best effort.
    Pid,
    /// Browsers: some process holds it and the adapter reports a call window (the adapter only reports one while
    /// the browser itself holds the microphone). A browser with the mic and no meeting tab is not a call.
    Window,
}

/// Default of [`DetectorConfig::teams_gone_debounce_ms`].
pub const TEAMS_GONE_DEBOUNCE_MS: u64 = 5_000;
/// The signal timeline keeps at most this many undrained entries.
const TIMELINE_CAP: usize = 512;

impl Default for DetectorConfig {
    fn default() -> Self {
        use crate::constants::*;
        Self {
            app: ipc::App::Teams,
            mic_rule: MicRule::Legacy,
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
#[derive(Clone, Copy)]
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
    /// Buttons the Accessibility walk saw in the call window (None: unknown).
    controls: Option<CallControls>,
    /// The window that showed this episode's pre-join screen, or its call window at detection: the title comes
    /// from this window while it exists, whatever other Teams window is larger.
    meeting_window_id: Option<u32>,
    /// During a live call: the pre-join screen of a *different* meeting is open.
    pending_switch: Option<PendingSwitch>,
    /// Cooldown: the mic came back while the pre-join screen was up; the re-join waits for the call itself.
    cooldown_lobby: bool,
    /// Signal changes not yet taken by [`TeamsDetector::take_timeline`].
    timeline: Vec<TimelineEntry>,
    last_signals: Option<Signals>,
}

#[derive(Clone, Debug)]
struct PendingSwitch {
    title: String,
    window_id: u32,
}

/// What the call window looks like to the detector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowSignal {
    /// No call window.
    None,
    /// The pre-join screen.
    Lobby,
    /// An in-call window.
    Call,
}

/// The independent signals the state machine runs on, as one comparable value.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Signals {
    /// The app the detector watches.
    pub app: ipc::App,
    /// State name after the input.
    pub state: &'static str,
    /// The app is in the observer's list.
    pub app_running: bool,
    /// Some other process holds a microphone.
    pub mic_any: bool,
    /// The app (by pid, or by the fallbacks of [`TeamsDetector::teams_has_mic`]) holds the mic.
    pub app_mic: bool,
    /// Pids holding the mic, when the listener can tell.
    pub mic_pids: Vec<u32>,
    /// Call window classification.
    pub window: WindowSignal,
    /// A window of the current call (by title), the compact view or the presenting toolbar is up.
    pub presence: bool,
    /// The user shares their screen.
    pub presenting: bool,
    /// Accessibility: Leave / Join now / Resume / Stop sharing seen (None: unknown).
    pub controls: Option<[bool; 4]>,
    /// Title the detector would use now.
    pub title: Option<String>,
    /// The episode's call id.
    pub call_id: Option<String>,
}

/// One line of the per-call signal timeline: the signals right after an input changed them.
#[derive(Clone, Debug, serde::Serialize)]
pub struct TimelineEntry {
    /// Wall clock.
    pub at: chrono::DateTime<chrono::Utc>,
    /// The input that caused the change ("mic", "apps", "windows", "tick", ...).
    pub cause: &'static str,
    /// The signals after it.
    #[serde(flatten)]
    pub signals: Signals,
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
            controls: None,
            meeting_window_id: None,
            pending_switch: None,
            cooldown_lobby: false,
            timeline: Vec::new(),
            last_signals: None,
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
        let cause = match &input {
            DetectorInput::ExternalMic(_) => "mic",
            DetectorInput::Apps(_) => "apps",
            DetectorInput::Windows(_) => "windows",
            DetectorInput::Tick(_) => "tick",
            DetectorInput::UserIgnored(_) => "user_ignored",
            DetectorInput::RecordingStarted { .. } => "recording_started",
            DetectorInput::RecordingEnded => "recording_ended",
            DetectorInput::PromptShown => "prompt_shown",
            DetectorInput::PromptTimedOut => "prompt_timed_out",
            DetectorInput::SleepGap => "sleep_gap",
        };
        match input {
            DetectorInput::ExternalMic(state) => self.mic = Some(state.clone()),
            DetectorInput::Apps(apps) => self.on_apps(now, apps, &mut out),
            DetectorInput::Windows(w) => {
                if w.call_window.is_none() {
                    // The controls belonged to a window that is gone.
                    self.controls = None;
                }
                self.windows_by_owner.insert(w.owner_pid, w.clone());
                self.windows = Some(w.clone());
                self.track_meeting_window();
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
        self.record_signals(cause);
        out
    }

    /// The Accessibility walk's view of the call window's buttons (None: no call window / unknown).
    pub fn observe_controls(&mut self, controls: Option<CallControls>) -> Vec<DetectorOutput> {
        self.controls = controls;
        let now = self.last_input_at.unwrap_or_else(Instant::now);
        let mut out = Vec::new();
        self.evaluate(now, &mut out);
        self.prev_has_mic = self.teams_has_mic();
        for o in &out {
            tracing::info!(output = ?o, state = self.state_name(), "detector");
        }
        self.record_signals("controls");
        out
    }

    /// The signals as of the last input.
    pub fn signals(&self) -> Signals {
        let mic = self.mic.as_ref();
        Signals {
            app: self.cfg.app,
            state: self.state_name(),
            app_running: self.teams_running(),
            mic_any: mic.is_some_and(|m| m.external_active),
            app_mic: self.teams_has_mic(),
            mic_pids: mic.map(|m| m.pids.clone()).unwrap_or_default(),
            window: if self.prejoin_window().is_some() && !self.call_window() {
                WindowSignal::Lobby
            } else if self.call_window() {
                WindowSignal::Call
            } else {
                WindowSignal::None
            },
            presence: self.call_presence(),
            presenting: self.windows_by_owner.values().any(|w| w.is_presenting()),
            controls: self
                .controls
                .map(|c| [c.leave, c.join, c.hold, c.presenting]),
            title: self.current_title(),
            call_id: self.episode_call_id().map(|c| c.to_string()),
        }
    }

    /// Signal changes since the last call, oldest first (the per-call timeline log).
    pub fn take_timeline(&mut self) -> Vec<TimelineEntry> {
        std::mem::take(&mut self.timeline)
    }

    fn record_signals(&mut self, cause: &'static str) {
        let signals = self.signals();
        if self.last_signals.as_ref() == Some(&signals) {
            return;
        }
        self.last_signals = Some(signals.clone());
        if self.timeline.len() >= TIMELINE_CAP {
            self.timeline.remove(0);
        }
        self.timeline.push(TimelineEntry {
            at: chrono::Utc::now(),
            cause,
            signals,
        });
    }

    fn episode_call_id(&self) -> Option<&CallId> {
        match &self.state {
            DetectorState::Candidate { call_id, .. }
            | DetectorState::Detected { call_id, .. }
            | DetectorState::Ignored { call_id, .. }
            | DetectorState::InCall { call_id, .. }
            | DetectorState::Cooldown { call_id, .. } => Some(call_id),
            DetectorState::Idle => None,
        }
    }

    fn is_live(&self) -> bool {
        matches!(
            self.state,
            DetectorState::Detected { .. } | DetectorState::InCall { .. }
        )
    }

    /// Every window that can be a meeting, across the watched apps.
    fn meeting_windows(&self) -> impl Iterator<Item = &WindowInfo> {
        self.windows_by_owner
            .values()
            .flat_map(|w| w.meeting_windows())
    }

    /// The pre-join screen, when one is up: by its window title, or (without titles) by a "Join now" button.
    fn prejoin_window(&self) -> Option<&WindowInfo> {
        self.meeting_windows().find(|w| w.is_prejoin()).or_else(|| {
            self.controls
                .is_some_and(|c| c.prejoin())
                .then(|| {
                    self.windows_by_owner
                        .values()
                        .find_map(|w| w.call_window.as_ref())
                })
                .flatten()
        })
    }

    /// A non-lobby meeting window carries this title.
    fn window_titled(&self, title: &str) -> bool {
        self.meeting_windows().any(|w| {
            !w.is_prejoin()
                && w.meeting_title()
                    .is_some_and(|t| t.eq_ignore_ascii_case(title))
        })
    }

    /// Something on screen says the current call goes on: a window with its title (when titles are readable),
    /// else any call window; or the compact view / presenting toolbar that replace it.
    pub fn call_presence(&self) -> bool {
        if self.windows_by_owner.values().any(|w| w.has_call_chrome()) {
            return true;
        }
        let locked = self
            .current_call
            .as_ref()
            .and_then(|c| c.title.as_deref())
            .filter(|_| self.observer_sees_windows);
        match locked {
            Some(title) => self.window_titled(title),
            None => self.call_window(),
        }
    }

    /// Remembers which window is this episode's meeting (the one that showed the pre-join screen), and notes the
    /// pre-join screen of another meeting opened during a live call.
    fn track_meeting_window(&mut self) {
        let lobby = self
            .meeting_windows()
            .find(|w| w.is_prejoin())
            .map(|w| (w.id, w.meeting_title()));
        if self.is_live() {
            let current = self.current_call.as_ref().and_then(|c| c.title.clone());
            match (lobby, current) {
                (Some((window_id, Some(title))), Some(current))
                    if !title.eq_ignore_ascii_case(&current) =>
                {
                    if self.pending_switch.as_ref().map(|p| p.window_id) != Some(window_id) {
                        tracing::info!(%current, next = %title, "detector: pre-join screen of another meeting during the call");
                    }
                    self.pending_switch = Some(PendingSwitch { title, window_id });
                }
                _ => {}
            }
        } else if let Some((window_id, _)) = lobby {
            self.meeting_window_id = Some(window_id);
        }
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
            self.controls = None;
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

    /// The app this detector watches.
    pub fn app(&self) -> ipc::App {
        self.cfg.app
    }

    /// The episode's call id (any state but idle).
    pub fn episode_id(&self) -> Option<&CallId> {
        self.episode_call_id()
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
        if self.cfg.mic_rule != MicRule::Legacy {
            if !self.apps_seen || !self.teams_running() {
                return false;
            }
            if self.cfg.mic_rule == MicRule::Window || !mic.reliable {
                return self.call_window();
            }
        } else {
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
        }
        let pids: BTreeSet<u32> = self
            .teams_apps()
            .flat_map(|a| std::iter::once(a.pid).chain(a.helper_pids.iter().copied()))
            .collect();
        mic.pids.iter().any(|p| pids.contains(p)) || self.call_window()
    }

    /// A Teams call window is visible (observer) and it is not the pre-join screen.
    pub fn call_window(&self) -> bool {
        if self.controls.is_some_and(|c| c.prejoin()) {
            return false;
        }
        self.windows_by_owner
            .values()
            .any(|w| w.call_window.as_ref().is_some_and(|c| !c.is_prejoin()))
    }

    /// `teams_has_mic || call_presence`: keeps an episode alive.
    pub fn episode_evidence(&self) -> bool {
        self.teams_has_mic() || self.call_presence()
    }

    fn teams_apps(&self) -> impl Iterator<Item = &ObservedApp> {
        self.apps.iter().filter(|a| self.is_teams(a))
    }

    fn is_teams(&self, app: &ObservedApp) -> bool {
        self.cfg
            .bundle_prefixes
            .iter()
            .any(|p| crate::observer::bundle_matches(&app.bundle_id, p))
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
        if let Some(id) = self.meeting_window_id
            && let Some(title) = self
                .meeting_windows()
                .find(|w| w.id == id)
                .and_then(|w| w.meeting_title())
        {
            return Some(title);
        }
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
        let evidence = has_mic || self.call_presence();
        let lobby = self.prejoin_window().is_some();
        if self.is_live() {
            if let Some(next) = self.switch_due(has_mic) {
                self.split_to_next_call(now, next, out);
                return true;
            }
        } else {
            self.pending_switch = None;
        }
        if !matches!(self.state, DetectorState::Cooldown { .. }) {
            self.cooldown_lobby = false;
        }
        let prejoin_id = self.prejoin_window().map(|w| w.id);
        let confirms_calls = self.observer_confirms_calls();
        let same_meeting_window = self
            .last_call
            .as_ref()
            .and_then(|c| c.title.as_deref())
            .is_some_and(|p| {
                self.meeting_windows()
                    .any(|w| w.meeting_title().is_some_and(|t| t.eq_ignore_ascii_case(p)))
            });
        // A healthy observer that sees no call window means there is no call (device settings mic meter).
        let mic_only_allowed = !self.observer_confirms_calls() || self.cfg.mic_rule == MicRule::Pid;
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
                    self.meeting_window_id = None;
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
                if self.meeting_window_id.is_none() {
                    self.meeting_window_id = self
                        .windows_by_owner
                        .values()
                        .find_map(|w| w.call_window.as_ref())
                        .filter(|w| !w.is_prejoin())
                        .map(|w| w.id);
                }
                let in_progress_at_launch = self.first_input_at.is_some_and(|first| {
                    since.saturating_duration_since(first) <= Self::ms(self.cfg.dwell_confirmed_ms)
                });
                let call = ipc::DetectedCall {
                    call_id: call_id.clone(),
                    app: self.cfg.app,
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
                        self.meeting_window_id = None;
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
                if has_mic && (!self.prev_has_mic || self.cooldown_lobby) {
                    // Back-to-back meetings: joining the *next* meeting inside the window is a new call, not a
                    // re-join (it would otherwise be recorded into the previous meeting's folder). Only decided
                    // when both titles are known; an untitled re-grab stays a re-join. A window that still
                    // carries the previous title means the same meeting, whatever other window is larger.
                    let previous = self.last_call.as_ref().and_then(|c| c.title.clone());
                    if let (Some(now_title), Some(previous)) = (cooldown_title, previous)
                        && !now_title.eq_ignore_ascii_case(&previous)
                        && !same_meeting_window
                    {
                        tracing::info!(%previous, current = %now_title, "different meeting joined during cooldown; new call");
                        self.current_call = None;
                        self.last_call = None;
                        self.cooldown_lobby = false;
                        self.meeting_window_id = prejoin_id;
                        self.state = DetectorState::Candidate {
                            since: now,
                            confirmed_at: window.then_some(now),
                            call_id: CallId::new(),
                        };
                        return true;
                    }
                    if lobby && confirms_calls {
                        // Re-joining the same meeting through its pre-join screen: the recording resumes when the
                        // call itself is back, not while the mic preview runs.
                        self.cooldown_lobby = true;
                        return false;
                    }
                    self.cooldown_lobby = false;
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
                        self.meeting_window_id = None;
                        self.state = DetectorState::Idle;
                    }
                    return true;
                }
                if !has_mic {
                    self.cooldown_lobby = false;
                }
                false
            }
        }
    }

    /// During a live call: the user joined the other meeting whose pre-join screen was seen. Returns it.
    fn switch_due(&mut self, has_mic: bool) -> Option<PendingSwitch> {
        let pending = self.pending_switch.clone()?;
        let still_there = self.meeting_windows().any(|w| w.id == pending.window_id)
            || self.meeting_windows().any(|w| {
                w.meeting_title()
                    .is_some_and(|t| t.eq_ignore_ascii_case(&pending.title))
            });
        if !still_there {
            // The pre-join screen was closed without joining.
            self.pending_switch = None;
            return None;
        }
        (has_mic && self.window_titled(&pending.title)).then_some(pending)
    }

    /// Back-to-back meetings without a gap: ends the live call and starts the next as its own episode, already
    /// past the dwell (the mic never dropped, and the join was seen).
    fn split_to_next_call(
        &mut self,
        now: Instant,
        next: PendingSwitch,
        out: &mut Vec<DetectorOutput>,
    ) {
        let Some(old) = self.episode_call_id().cloned() else {
            return;
        };
        tracing::info!(next = %next.title, "detector: joined the next meeting; splitting");
        out.push(DetectorOutput::CallEnded { call_id: old });
        self.current_call = None;
        self.last_call = None;
        self.pending_switch = None;
        self.meeting_window_id = Some(next.window_id);
        let dwell = Self::ms(self.cfg.dwell_confirmed_ms);
        self.state = DetectorState::Candidate {
            since: now.checked_sub(dwell).unwrap_or(now),
            confirmed_at: Some(now),
            call_id: CallId::new(),
        };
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
        self.meeting_window_id = None;
        self.controls = None;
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
        // The episode's own window (by id) got a new title: the meeting was renamed, not another window promoted.
        let meeting_window_retitled = self.meeting_window_id.is_some_and(|id| {
            self.meeting_windows()
                .any(|w| w.id == id && !w.is_prejoin() && w.meeting_title().is_some())
        }) && self.pending_switch.is_none();
        let call_id = match &mut self.state {
            // A call keeps the title it got: the helper calls the *largest* Teams window the call window, so a
            // popped-out chat can take over the "title" mid-call. A missing title is filled in and a retitled
            // meeting window is followed; a real change of meeting goes through the split (pre-join screen of
            // another meeting, then its call window).
            DetectorState::Detected { call_id, title, .. } => {
                if title.as_deref() == Some(new_title.as_str())
                    || (title.is_some() && !meeting_window_retitled)
                {
                    return;
                }
                *title = Some(new_title.clone());
                call_id.clone()
            }
            DetectorState::InCall { call_id, .. } => {
                let current = self.current_call.as_ref().and_then(|c| c.title.as_deref());
                if current == Some(new_title.as_str())
                    || (current.is_some() && !meeting_window_retitled)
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
                self.meeting_window_id = None;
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

    // --- Regression tests for the failures found in the logs of 2026-11-20 .. 2026-12-03 (docs/DETECTION.md).

    impl H {
        /// Observer that reads window titles (Screen Recording granted), as on the owner's Mac.
        fn titled() -> Self {
            let mut h = Self::new();
            h.d.set_observer_sees_windows(true);
            h
        }

        /// One `windows` event: the helper's call window (its largest candidate) and the pop-outs.
        fn wins(
            &mut self,
            ms: u64,
            call: Option<(u32, &str)>,
            popouts: &[(u32, &str)],
        ) -> Vec<DetectorOutput> {
            let win = |(id, t): (u32, &str), class: &str| {
                serde_json::json!({"id": id, "title": format!("{t} | Microsoft Teams"), "class": class,
                    "bounds": {"x": 0, "y": 0, "w": 800, "h": 600}})
            };
            let popouts: Vec<_> = popouts.iter().map(|p| win(*p, "popout")).collect();
            let w: ObservedWindows = serde_json::from_value(serde_json::json!({
                "owner_pid": TEAMS_PID,
                "call_window": call.map(|c| win(c, "call")),
                "popout_windows": popouts,
            }))
            .expect("windows");
            self.d.step_at(self.at(ms), DetectorInput::Windows(&w))
        }

        fn title(&self) -> Option<String> {
            self.d.current_call().and_then(|c| c.title.clone())
        }
    }

    /// 3 Dec 15:59Z: the recording started on "Meeting join | Userpilot 2", 4 s after the mic preview came on.
    #[test]
    fn prejoin_lobby_does_not_start_a_call_until_joined() {
        let mut h = H::titled();
        h.wins(0, Some((9, "Meeting join | Userpilot 2")), &[]);
        h.mic(0, &[HELPER_PID]);
        assert!(
            h.ticks(1000, 60_000).is_empty(),
            "the lobby must not prompt"
        );
        assert_eq!(h.d.state_name(), "candidate");
        assert_eq!(h.d.signals().window, WindowSignal::Lobby);
        // Joins: the same window loses the prefix. The dwell is long over, so the call is detected at once.
        let mut out = h.wins(60_500, Some((9, "Userpilot 2")), &[]);
        out.extend(h.tick(61_000));
        let [DetectorOutput::CallDetected(call)] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_eq!(call.title.as_deref(), Some("Userpilot 2"));
    }

    /// Leaving the lobby without joining is not a call.
    #[test]
    fn prejoin_lobby_closed_without_joining_is_silent() {
        let mut h = H::titled();
        h.wins(0, Some((9, "Meeting join | Userpilot 2")), &[]);
        h.mic(0, &[HELPER_PID]);
        h.ticks(1000, 20_000);
        h.wins(20_500, None, &[]);
        h.mic(20_500, &[]);
        assert!(h.ticks(21_000, 40_000).is_empty());
        assert_eq!(h.d.state_name(), "idle");
    }

    /// Without window titles the "Join now" button marks the lobby, and Leave marks the call.
    #[test]
    fn join_now_button_marks_the_lobby_when_titles_are_unreadable() {
        let mut h = H::titled();
        h.window(0, Some("Q4 planning sync"));
        h.d.observe_controls(Some(CallControls {
            join: true,
            ..Default::default()
        }));
        h.mic(0, &[HELPER_PID]);
        assert!(h.ticks(1000, 30_000).is_empty());
        let mut out = h.d.observe_controls(Some(CallControls {
            leave: true,
            ..Default::default()
        }));
        out.extend(h.tick(31_000));
        assert!(
            matches!(out.as_slice(), [DetectorOutput::CallDetected(_)]),
            "{out:?}"
        );
    }

    /// 3 Dec 16:46Z: a 1:1 call ran straight into "ARR reconciliation" (lobby at 17:01:59Z, joined a second later)
    /// and both landed in one recording. The lobby of another meeting followed by its call window is a new call.
    #[test]
    fn joining_the_next_meeting_during_a_call_splits_it() {
        let mut h = H::titled();
        let first = h.in_call();
        assert!(
            h.wins(
                900_000,
                Some((9, "Meeting join | ARR reconciliation")),
                &[(7, "Q4 planning sync")]
            )
            .is_empty()
        );
        assert!(h.tick(901_000).is_empty());
        assert_eq!(h.title().as_deref(), Some("Q4 planning sync"));
        let out = h.wins(901_500, Some((9, "ARR reconciliation")), &[]);
        let [
            DetectorOutput::CallEnded { call_id },
            DetectorOutput::CallDetected(call),
        ] = out.as_slice()
        else {
            panic!("{out:?}")
        };
        assert_eq!(call_id, &first);
        assert_ne!(call.call_id, first);
        assert_eq!(call.title.as_deref(), Some("ARR reconciliation"));
        assert_eq!(h.d.state_name(), "detected");
    }

    /// Opening another meeting's lobby and closing it again leaves the call alone.
    #[test]
    fn another_meetings_lobby_closed_again_does_not_split() {
        let mut h = H::titled();
        h.in_call();
        h.wins(
            900_000,
            Some((9, "Meeting join | ARR reconciliation")),
            &[(7, "Q4 planning sync")],
        );
        assert!(
            h.wins(905_000, Some((7, "Q4 planning sync")), &[])
                .is_empty()
        );
        assert!(h.ticks(906_000, 920_000).is_empty());
        assert_eq!(h.d.state_name(), "in_call");
        assert_eq!(h.title().as_deref(), Some("Q4 planning sync"));
    }

    /// 2 Dec 15:02Z: the title flipped between the meeting and the chat "RS Support Bot" ten times, because the
    /// helper calls the largest Teams window the call window. Another window never renames the call.
    #[test]
    fn a_larger_teams_window_does_not_rename_the_call() {
        let mut h = H::titled();
        h.in_call();
        for (i, ms) in [600_000u64, 700_000, 800_000].into_iter().enumerate() {
            let out = if i % 2 == 0 {
                h.wins(ms, Some((20, "RS Support Bot")), &[(7, "Q4 planning sync")])
            } else {
                h.wins(ms, Some((7, "Q4 planning sync")), &[(20, "RS Support Bot")])
            };
            assert!(out.is_empty(), "{out:?}");
            assert_eq!(h.title().as_deref(), Some("Q4 planning sync"));
        }
        // Even when the meeting window is off screen (another Space) and only the chat is listed.
        assert!(
            h.wins(900_000, Some((20, "RS Support Bot")), &[])
                .is_empty()
        );
        assert_eq!(h.title().as_deref(), Some("Q4 planning sync"));
        // Address-like titles Teams shows while loading are never titles.
        assert!(
            h.wins(901_000, Some((7, "teams.microsoft.com/v2/")), &[])
                .is_empty()
        );
        assert_eq!(h.title().as_deref(), Some("Q4 planning sync"));
    }

    /// 2 Dec 19:40Z: Teams released the mic at 19:40:11 but the end came 46 s later, because the chat window that
    /// took over as "call window" kept the call alive. Only a window with the call's title does.
    #[test]
    fn a_leftover_teams_window_does_not_delay_the_end() {
        let mut h = H::titled();
        let id = h.in_call();
        // Hang-up: the meeting window closes, the chat pop-out becomes the largest window, the mic is released.
        h.wins(600_000, Some((20, "RS Support Bot")), &[]);
        h.mic(600_200, &[]);
        let out = h.ticks(601_000, 606_000);
        assert_eq!(
            out,
            vec![ended(&id)],
            "ends within the confirm time, not when the chat closes"
        );
    }

    /// Re-joining the same meeting through its lobby resumes when the call is back, not during the mic preview.
    #[test]
    fn rejoin_through_the_lobby_waits_for_the_call() {
        let mut h = H::titled();
        let id = h.in_call();
        h.wins(600_000, None, &[]);
        h.mic(600_000, &[]);
        assert_eq!(h.ticks(601_000, 606_000), vec![ended(&id)]);
        h.input(606_500, DetectorInput::RecordingEnded);
        h.wins(610_000, Some((9, "Meeting join | Q4 planning sync")), &[]);
        h.mic(610_000, &[HELPER_PID]);
        assert!(h.ticks(611_000, 620_000).is_empty());
        let mut out = h.wins(620_500, Some((9, "Q4 planning sync")), &[]);
        out.extend(h.tick(621_000));
        assert_eq!(out, vec![DetectorOutput::Rejoined { call_id: id }]);
    }

    /// 3 Dec 16:38Z: the next meeting joined 26 s after the previous one ended is a new call, titled without the
    /// "Meeting join |" prefix, and it too waits for the join.
    #[test]
    fn next_meeting_inside_the_resume_window_is_a_new_call_after_its_lobby() {
        let mut h = H::titled();
        let first = h.in_call();
        h.wins(600_000, None, &[]);
        h.mic(600_000, &[]);
        h.ticks(601_000, 606_000);
        h.input(606_500, DetectorInput::RecordingEnded);
        h.wins(626_000, Some((9, "Meeting join | Confluence Pages")), &[]);
        h.mic(626_000, &[HELPER_PID]);
        assert!(h.ticks(627_000, 640_000).is_empty());
        let mut out = h.wins(640_500, Some((9, "Confluence Pages")), &[]);
        out.extend(h.tick(641_000));
        let [DetectorOutput::CallDetected(call)] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_ne!(call.call_id, first);
        assert_eq!(call.title.as_deref(), Some("Confluence Pages"));
    }

    /// The timeline has one entry per signal change and nothing for ticks that change nothing.
    #[test]
    fn signal_timeline_records_changes_only() {
        let mut h = H::titled();
        h.d.take_timeline();
        h.wins(0, Some((9, "Meeting join | Userpilot 2")), &[]);
        h.mic(0, &[HELPER_PID]);
        h.ticks(1000, 10_000);
        h.wins(10_500, Some((9, "Userpilot 2")), &[]);
        let t = h.d.take_timeline();
        let seen: Vec<(&str, &str, WindowSignal)> = t
            .iter()
            .map(|e| (e.cause, e.signals.state, e.signals.window))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("windows", "idle", WindowSignal::Lobby),
                ("mic", "candidate", WindowSignal::Lobby),
                ("windows", "detected", WindowSignal::Call),
            ]
        );
        let line = serde_json::to_value(&t[2]).expect("json");
        assert_eq!(line["title"], "Userpilot 2");
        assert_eq!(line["app_mic"], true);
        assert!(h.d.take_timeline().is_empty());
    }
}
