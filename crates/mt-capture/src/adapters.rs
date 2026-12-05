//! Per-app adapters: one state machine ([`TeamsDetector`]) per meeting app, fed through [`DetectorSet`].
//!
//! The state machine is the same for every app; an adapter only says which processes are the app, how its windows
//! map to "call window / presenting / nothing" and how its microphone use is recognised ([`MicRule`]). Teams windows
//! arrive classified by the helper (`windows` events); every other app's windows arrive raw (`app_windows`) and are
//! classified here by title ([`normalize`]).
//!
//! One call at a time: while one detector prompts or records (`detected` / `in_call`) the others are not stepped,
//! and they are brought up to date when it lets go. So a Slack huddle that starts during a Teams call is reported
//! when the Teams call ends, if it is still running then.
//!
//! The title rules for Zoom, Meet and Slack are written from how those apps title their windows, not from a
//! recorded session on this machine (docs/DETECTION.md, "Not verified on a live call").

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use mt_core::ids::CallId;
use mt_core::ipc;

use crate::detector::{
    DetectorConfig, DetectorInput, DetectorOutput, DetectorState, MicRule, TeamsDetector,
    TimelineEntry,
};
use crate::mic_listener::ExternalMicState;
use crate::observer::{
    AppWindows, CallControls, ObservedApp, ObservedWindows, Participant, RawWindow, WindowInfo,
    bundle_matches,
};

/// Evidence must stay gone this long before a browser call ends: a browser lets go of the microphone for a moment
/// when the input device changes, and its window title says nothing once another tab is in front.
pub const BROWSER_CALL_END_CONFIRM_MS: u64 = 3_000;

const SAFARI_PREFIX: &str = "com.apple.Safari";

/// What makes one meeting app recognisable.
#[derive(Clone, Debug)]
pub struct AppAdapter {
    /// The app.
    pub app: ipc::App,
    /// Bundle id prefixes of the processes that can host its calls.
    pub bundle_prefixes: &'static [&'static str],
    /// How its microphone use is recognised.
    pub mic_rule: MicRule,
}

/// The adapters, in priority order (the first one that detects a call wins the step).
pub fn adapters() -> Vec<AppAdapter> {
    vec![
        AppAdapter {
            app: ipc::App::Teams,
            bundle_prefixes: &["com.microsoft.teams"],
            mic_rule: MicRule::Legacy,
        },
        AppAdapter {
            app: ipc::App::Zoom,
            bundle_prefixes: &["us.zoom.xos"],
            mic_rule: MicRule::Pid,
        },
        AppAdapter {
            app: ipc::App::Slack,
            bundle_prefixes: &["com.tinyspeck.slackmacgap"],
            mic_rule: MicRule::Pid,
        },
        AppAdapter {
            app: ipc::App::Meet,
            bundle_prefixes: &[
                "com.google.Chrome",
                // Exact: "com.apple.SafariPlatformSupport.Helper" (several run at all times) is not a browser.
                "com.apple.Safari$",
                "com.apple.SafariTechnologyPreview$",
                "com.microsoft.edgemac",
                "company.thebrowser.Browser",
            ],
            mic_rule: MicRule::Window,
        },
    ]
}

/// Every bundle id prefix the observer has to watch.
pub fn watched_bundle_prefixes() -> Vec<String> {
    adapters()
        .iter()
        .flat_map(|a| a.bundle_prefixes.iter().map(|p| (*p).to_owned()))
        .collect()
}

impl AppAdapter {
    fn config(&self) -> DetectorConfig {
        let mut cfg = DetectorConfig {
            app: self.app,
            mic_rule: self.mic_rule,
            bundle_prefixes: self
                .bundle_prefixes
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
            ..DetectorConfig::default()
        };
        if self.mic_rule == MicRule::Window {
            cfg.call_end_confirm_ms = BROWSER_CALL_END_CONFIRM_MS;
        }
        cfg
    }

    fn owns(&self, bundle_id: &str) -> bool {
        self.bundle_prefixes
            .iter()
            .any(|p| bundle_matches(bundle_id, p))
    }
}

/// What a raw window title means for its app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TitleKind {
    /// A call window, with the meeting name when the title carries one.
    Call(Option<String>),
    /// A window the app shows while the user shares their screen (the call window itself may be hidden).
    Sharing,
    /// Anything else.
    Other,
}

/// `abc-defg-hij`: a Meet code, not a meeting name.
fn is_meet_code(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 3
        && [3usize, 4, 3]
            .iter()
            .zip(&parts)
            .all(|(n, p)| p.len() == *n && p.chars().all(|c| c.is_ascii_lowercase()))
}

/// A browser window title showing a Google Meet call: `Meet - abc-defg-hij`, `Meet – Weekly sync`, with whatever
/// the browser appends (` - Google Chrome`, a profile name, ` - Camera and microphone recording`). The landing page
/// ("Google Meet") is not a call.
pub fn meet_title(raw: &str) -> TitleKind {
    let mut t = raw.trim();
    for lead in ["Google Meet - ", "Google Meet – "] {
        t = t.strip_prefix(lead).unwrap_or(t);
    }
    let Some(rest) = ["Meet - ", "Meet – ", "Meet — "]
        .iter()
        .find_map(|p| t.strip_prefix(p))
    else {
        return TitleKind::Other;
    };
    let mut end = rest.len();
    for marker in [
        " - Google Chrome",
        " – Google Chrome",
        " - Microsoft",
        " - Arc",
        " – Arc",
        " - Camera",
        " - Microphone",
        " - Audio playing",
    ] {
        if let Some(i) = rest.find(marker) {
            end = end.min(i);
        }
    }
    let name = rest[..end].trim();
    if name.is_empty() || is_meet_code(name) {
        TitleKind::Call(None)
    } else {
        TitleKind::Call(Some(name.to_owned()))
    }
}

/// Zoom titles its meeting window "Zoom Meeting" (webinars "Zoom Webinar") and never puts the topic there; while
/// sharing it shows "zoom share toolbar window" / "zoom share statusbar window" instead.
pub fn zoom_title(raw: &str) -> TitleKind {
    let lower = raw.trim().to_lowercase();
    if lower.starts_with("zoom meeting") || lower.starts_with("zoom webinar") {
        TitleKind::Call(None)
    } else if lower.starts_with("zoom share") {
        TitleKind::Sharing
    } else {
        TitleKind::Other
    }
}

/// A Slack huddle window: "Huddle: #channel – Workspace – Slack" and the like.
pub fn slack_title(raw: &str) -> TitleKind {
    let t = raw.trim();
    if !t.to_lowercase().starts_with("huddle") {
        return TitleKind::Other;
    }
    let name = [" - ", " – ", " | "]
        .iter()
        .fold(t, |acc, sep| acc.split(sep).next().unwrap_or(acc))
        .trim();
    if name.eq_ignore_ascii_case("huddle") || name.is_empty() {
        TitleKind::Call(None)
    } else {
        TitleKind::Call(Some(name.to_owned()))
    }
}

/// Classifies a raw title for `app`.
pub fn classify_title(app: ipc::App, raw: &str) -> TitleKind {
    match app {
        ipc::App::Zoom => zoom_title(raw),
        ipc::App::Meet => meet_title(raw),
        ipc::App::Slack => slack_title(raw),
        ipc::App::Teams | ipc::App::Manual => TitleKind::Other,
    }
}

/// The Meet tab a browser window showed when the call was seen: the window keeps counting as the call window
/// while the browser holds the microphone, whatever tab is in front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Latch {
    window_id: u32,
    name: Option<String>,
}

fn window_info(w: &RawWindow, name: Option<String>, class: &str) -> WindowInfo {
    WindowInfo {
        id: w.id,
        title: None,
        meeting_name: name,
        bounds: w.bounds,
        layer: w.layer,
        on_screen: w.on_screen,
        class: Some(class.to_owned()),
    }
}

/// Turns one app's raw windows into the shape the state machine reads. `mic_held`: the app itself holds the
/// microphone (only browsers care). `latch` carries the browser's Meet window between calls of this function.
pub fn normalize(
    app: ipc::App,
    raw: &AppWindows,
    mic_held: bool,
    latch: &mut Option<Latch>,
) -> ObservedWindows {
    let mut out = ObservedWindows {
        owner_pid: raw.owner_pid,
        call_window: None,
        main_window: None,
        compact_window: None,
        popout_windows: Vec::new(),
        presenting_toolbar: None,
        sharing: "none".to_owned(),
        all: Vec::new(),
    };
    let mut calls: Vec<(&RawWindow, Option<String>)> = Vec::new();
    for w in &raw.windows {
        match w.title.as_deref().map(|t| classify_title(app, t)) {
            Some(TitleKind::Call(name)) => calls.push((w, name)),
            Some(TitleKind::Sharing) => {
                out.presenting_toolbar = Some(window_info(w, None, "toolbar"));
                out.sharing = "local".to_owned();
            }
            _ => {}
        }
    }
    let area = |w: &RawWindow| w.bounds.w * w.bounds.h;
    calls.sort_by(|a, b| area(b.0).total_cmp(&area(a.0)));

    if app == ipc::App::Meet {
        // A browser tab: only a call while the browser holds the microphone, and still the call when another tab
        // of that window is in front.
        if !mic_held {
            *latch = None;
            return out;
        }
        let chosen = latch
            .as_ref()
            .and_then(|l| calls.iter().find(|(w, _)| w.id == l.window_id))
            .or_else(|| calls.first());
        if let Some((w, name)) = chosen {
            let name = name
                .clone()
                .or_else(|| latch.as_ref().and_then(|l| l.name.clone()));
            *latch = Some(Latch {
                window_id: w.id,
                name: name.clone(),
            });
            out.call_window = Some(window_info(w, name, "call"));
        } else if let Some(l) = latch.clone() {
            match raw.windows.iter().find(|w| w.id == l.window_id) {
                Some(w) => out.call_window = Some(window_info(w, l.name, "call")),
                None => *latch = None,
            }
        }
    } else {
        let mut it = calls.into_iter();
        if let Some((w, name)) = it.next() {
            out.call_window = Some(window_info(w, name, "call"));
        }
        out.popout_windows = it.map(|(w, name)| window_info(w, name, "popout")).collect();
    }
    out.all = out
        .call_window
        .iter()
        .chain(out.popout_windows.iter())
        .chain(out.presenting_toolbar.iter())
        .cloned()
        .collect();
    out
}

struct Slot {
    adapter: AppAdapter,
    detector: TeamsDetector,
}

/// One detector per app, stepped as one.
pub struct DetectorSet {
    slots: Vec<Slot>,
    mic: Option<ExternalMicState>,
    apps: Vec<ObservedApp>,
    apps_known: bool,
    teams_windows: BTreeMap<u32, ObservedWindows>,
    raw: BTreeMap<u32, AppWindows>,
    latches: BTreeMap<u32, Option<Latch>>,
    /// Slots that were skipped while another one was engaged.
    stale: BTreeSet<usize>,
    last_ended: Option<(CallId, ipc::App)>,
}

impl Default for DetectorSet {
    fn default() -> Self {
        Self::new()
    }
}

impl DetectorSet {
    /// Idle detectors for every adapter.
    pub fn new() -> Self {
        Self::with(adapters().into_iter().map(|a| {
            let cfg = a.config();
            (a, cfg)
        }))
    }

    /// The Teams detector alone with this config (tests and the pre-adapter behaviour).
    pub fn teams_only(cfg: DetectorConfig) -> Self {
        let adapter = adapters().remove(0);
        Self::with([(adapter, cfg)])
    }

    fn with(slots: impl IntoIterator<Item = (AppAdapter, DetectorConfig)>) -> Self {
        Self {
            slots: slots
                .into_iter()
                .map(|(adapter, cfg)| Slot {
                    adapter,
                    detector: TeamsDetector::new(cfg),
                })
                .collect(),
            mic: None,
            apps: Vec::new(),
            apps_known: false,
            teams_windows: BTreeMap::new(),
            raw: BTreeMap::new(),
            latches: BTreeMap::new(),
            stale: BTreeSet::new(),
            last_ended: None,
        }
    }

    /// The slot that prompts or records.
    fn engaged(&self) -> Option<usize> {
        self.slots.iter().position(|s| {
            matches!(
                s.detector.state(),
                DetectorState::Detected { .. } | DetectorState::InCall { .. }
            )
        })
    }

    /// The slot to read "the" state from: the engaged one, else the first that is not idle, else Teams.
    fn focus(&self) -> &TeamsDetector {
        let i = self
            .engaged()
            .or_else(|| {
                self.slots
                    .iter()
                    .position(|s| !matches!(s.detector.state(), DetectorState::Idle))
            })
            .unwrap_or(0);
        &self.slots[i].detector
    }

    fn slot_of_call(&self, id: &CallId) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.detector.episode_id() == Some(id))
    }

    fn slot_of_owner(&self, owner_pid: u32, bundle_id: &str) -> Option<usize> {
        let bundle = self
            .apps
            .iter()
            .find(|a| a.pid == owner_pid)
            .map(|a| a.bundle_id.as_str())
            .unwrap_or(bundle_id);
        self.slots.iter().position(|s| s.adapter.owns(bundle))
    }

    /// The app behind `owner_pid` itself holds the microphone. Safari captures through a WebKit process outside
    /// its bundle, so for Safari any holder counts.
    fn mic_held_by(&self, owner_pid: u32, bundle_id: &str) -> bool {
        let Some(mic) = self.mic.as_ref().filter(|m| m.external_active) else {
            return false;
        };
        let app = self.apps.iter().find(|a| a.pid == owner_pid);
        let bundle = app.map(|a| a.bundle_id.as_str()).unwrap_or(bundle_id);
        if !mic.reliable || bundle.starts_with(SAFARI_PREFIX) {
            return true;
        }
        app.is_some_and(|a| {
            mic.pids
                .iter()
                .any(|p| *p == a.pid || a.helper_pids.contains(p))
        })
    }

    /// Steps `only` (or every slot), leaving out the slots that must wait for the engaged one.
    fn dispatch(
        &mut self,
        now: Instant,
        input: DetectorInput<'_>,
        only: Option<usize>,
        control: bool,
    ) -> Vec<DetectorOutput> {
        let mut out = Vec::new();
        for i in 0..self.slots.len() {
            if only.is_some_and(|o| o != i) {
                continue;
            }
            if !control && self.engaged().is_some_and(|e| e != i) {
                self.stale.insert(i);
                continue;
            }
            let stepped = self.slots[i].detector.step_at(now, input);
            self.note(i, &stepped);
            out.extend(stepped);
        }
        out
    }

    fn note(&mut self, slot: usize, outputs: &[DetectorOutput]) {
        for o in outputs {
            if let DetectorOutput::CallEnded { call_id } = o {
                self.last_ended = Some((call_id.clone(), self.slots[slot].adapter.app));
            }
        }
    }

    fn normalized(&mut self, owner_pid: u32) -> Option<(usize, ObservedWindows)> {
        let raw = self.raw.get(&owner_pid)?.clone();
        let slot = self.slot_of_owner(owner_pid, &raw.bundle_id)?;
        let mic_held = self.mic_held_by(owner_pid, &raw.bundle_id);
        let app = self.slots[slot].adapter.app;
        let latch = self.latches.entry(owner_pid).or_default();
        Some((slot, normalize(app, &raw, mic_held, latch)))
    }

    /// Re-reads every raw window list (the microphone or the app list changed) and feeds the result.
    fn renormalize(&mut self, now: Instant) -> Vec<DetectorOutput> {
        let mut out = Vec::new();
        let owners: Vec<u32> = self.raw.keys().copied().collect();
        for owner in owners {
            if let Some((slot, w)) = self.normalized(owner) {
                out.extend(self.dispatch(now, DetectorInput::Windows(&w), Some(slot), false));
            }
        }
        out
    }

    /// Brings the slots that waited up to date once nothing is engaged.
    fn catch_up(&mut self, now: Instant) -> Vec<DetectorOutput> {
        let mut out = Vec::new();
        while self.engaged().is_none() {
            let Some(i) = self.stale.pop_first() else {
                break;
            };
            if let Some(mic) = self.mic.clone() {
                out.extend(self.dispatch(now, DetectorInput::ExternalMic(&mic), Some(i), false));
            }
            if self.apps_known {
                let apps = self.apps.clone();
                out.extend(self.dispatch(now, DetectorInput::Apps(&apps), Some(i), false));
            }
            if self.slots[i].adapter.app == ipc::App::Teams {
                for w in self.teams_windows.clone().values() {
                    out.extend(self.dispatch(now, DetectorInput::Windows(w), Some(i), false));
                }
            } else {
                let owners: Vec<u32> = self.raw.keys().copied().collect();
                for owner in owners {
                    if let Some((slot, w)) = self.normalized(owner)
                        && slot == i
                    {
                        out.extend(self.dispatch(now, DetectorInput::Windows(&w), Some(i), false));
                    }
                }
            }
            out.extend(self.dispatch(now, DetectorInput::Tick(now), Some(i), false));
        }
        out
    }

    /// Applies one input at an explicit time.
    pub fn step_at(&mut self, now: Instant, input: DetectorInput<'_>) -> Vec<DetectorOutput> {
        let mut out = match input {
            DetectorInput::ExternalMic(m) => {
                self.mic = Some(m.clone());
                let mut out = self.dispatch(now, input, None, false);
                out.extend(self.renormalize(now));
                out
            }
            DetectorInput::Apps(apps) => {
                self.apps = apps.to_vec();
                self.apps_known = true;
                let alive = |pid: &u32| apps.iter().any(|a| a.pid == *pid);
                self.raw.retain(|pid, _| alive(pid));
                self.latches.retain(|pid, _| alive(pid));
                self.teams_windows.retain(|pid, _| alive(pid));
                let mut out = self.dispatch(now, input, None, false);
                out.extend(self.renormalize(now));
                out
            }
            DetectorInput::Windows(w) => {
                self.teams_windows.insert(w.owner_pid, w.clone());
                self.dispatch(now, input, Some(0), false)
            }
            DetectorInput::Tick(_) => self.dispatch(now, input, None, false),
            DetectorInput::RecordingStarted { call_id: Some(id) } => {
                // Only the detector that tracks the call: any other would adopt it as its own.
                let slot = self.slot_of_call(id).unwrap_or(0);
                self.dispatch(now, input, Some(slot), true)
            }
            DetectorInput::RecordingStarted { call_id: None }
            | DetectorInput::RecordingEnded
            | DetectorInput::SleepGap
            | DetectorInput::UserIgnored(_)
            | DetectorInput::PromptShown
            | DetectorInput::PromptTimedOut => self.dispatch(now, input, None, true),
        };
        out.extend(self.catch_up(now));
        out
    }

    /// The raw windows of an app other than Teams.
    pub fn observe_app_windows(
        &mut self,
        now: Instant,
        windows: &AppWindows,
    ) -> Vec<DetectorOutput> {
        self.raw.insert(windows.owner_pid, windows.clone());
        let mut out = Vec::new();
        if let Some((slot, w)) = self.normalized(windows.owner_pid) {
            out.extend(self.dispatch(now, DetectorInput::Windows(&w), Some(slot), false));
        }
        out.extend(self.catch_up(now));
        out
    }

    /// The Teams roster changed.
    pub fn observe_roster(&mut self, participants: &[Participant]) -> Vec<DetectorOutput> {
        self.slots[0].detector.observe_roster(participants)
    }

    /// The Accessibility walk's view of the Teams call window's buttons.
    pub fn observe_controls(&mut self, controls: Option<CallControls>) -> Vec<DetectorOutput> {
        if self.engaged().is_some_and(|e| e != 0) {
            return Vec::new();
        }
        let out = self.slots[0].detector.observe_controls(controls);
        self.note(0, &out);
        out
    }

    /// See [`TeamsDetector::set_observer_available`].
    pub fn set_observer_available(&mut self, available: bool) {
        if !available {
            self.apps.clear();
            self.apps_known = false;
            self.teams_windows.clear();
            self.raw.clear();
            self.latches.clear();
        }
        for s in &mut self.slots {
            s.detector.set_observer_available(available);
        }
    }

    /// See [`TeamsDetector::set_observer_sees_windows`].
    pub fn set_observer_sees_windows(&mut self, yes: bool) {
        for s in &mut self.slots {
            s.detector.set_observer_sees_windows(yes);
        }
    }

    /// The Teams detector's view (its "no call window" is meaningful).
    pub fn observer_confirms_calls(&self) -> bool {
        self.slots[0].detector.observer_confirms_calls()
    }

    /// The controller declined a `Rejoined`.
    pub fn decline_rejoin(&mut self, now: Instant) {
        if let Some(i) = self.engaged() {
            self.slots[i].detector.decline_rejoin(now);
        }
    }

    /// The call currently prompting, ignored or recorded.
    pub fn current_call(&self) -> Option<&ipc::DetectedCall> {
        self.focus()
            .current_call()
            .or_else(|| self.slots.iter().find_map(|s| s.detector.current_call()))
    }

    /// The state of the detector that has a call (Teams' when none has).
    pub fn state(&self) -> &DetectorState {
        self.focus().state()
    }

    /// Its name.
    pub fn state_name(&self) -> &'static str {
        self.focus().state_name()
    }

    /// Teams is running.
    pub fn teams_running(&self) -> bool {
        self.slots[0].detector.teams_running()
    }

    /// The app whose call just ended is still running (false: it quit, the recording ends as a process exit).
    pub fn app_running_for(&self, call_id: &CallId) -> bool {
        let app = self
            .last_ended
            .as_ref()
            .filter(|(id, _)| id == call_id)
            .map(|(_, app)| *app)
            .unwrap_or(ipc::App::Teams);
        self.slots
            .iter()
            .find(|s| s.adapter.app == app)
            .is_some_and(|s| s.detector.teams_running())
    }

    /// The call in focus still has evidence (sleep/wake decision).
    pub fn episode_evidence(&self) -> bool {
        self.focus().episode_evidence()
    }

    /// Signal changes of every detector since the last call, oldest first.
    pub fn take_timeline(&mut self) -> Vec<TimelineEntry> {
        let mut all: Vec<TimelineEntry> = self
            .slots
            .iter_mut()
            .flat_map(|s| s.detector.take_timeline())
            .collect();
        all.sort_by_key(|e| e.at);
        all
    }

    /// The detector of `app` (tests and diagnostics).
    pub fn detector(&self, app: ipc::App) -> Option<&TeamsDetector> {
        self.slots
            .iter()
            .find(|s| s.adapter.app == app)
            .map(|s| &s.detector)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::constants::{
        CALL_END_CONFIRM_MS, DETECT_DWELL_CONFIRMED_MS, DETECT_DWELL_MIC_ONLY_MS,
    };
    use crate::observer::Bounds;

    const TEAMS: u32 = 100;
    const ZOOM: u32 = 200;
    const CHROME: u32 = 300;
    const CHROME_HELPER: u32 = 301;
    const SLACK: u32 = 400;
    const SAFARI: u32 = 500;

    struct H {
        set: DetectorSet,
        t0: Instant,
    }

    fn app(bundle: &str, pid: u32, helpers: &[u32]) -> ObservedApp {
        ObservedApp {
            bundle_id: bundle.to_owned(),
            pid,
            name: bundle.to_owned(),
            helper_pids: helpers.to_vec(),
            launched_at: None,
        }
    }

    fn all_apps() -> Vec<ObservedApp> {
        vec![
            app("com.microsoft.teams2", TEAMS, &[101]),
            app("us.zoom.xos", ZOOM, &[]),
            app("com.google.Chrome", CHROME, &[CHROME_HELPER]),
            app("com.tinyspeck.slackmacgap", SLACK, &[401]),
            app("com.apple.Safari", SAFARI, &[]),
        ]
    }

    fn raw(owner: u32, bundle: &str, titles: &[(u32, Option<&str>)]) -> AppWindows {
        AppWindows {
            owner_pid: owner,
            bundle_id: bundle.to_owned(),
            windows: titles
                .iter()
                .map(|(id, title)| RawWindow {
                    id: *id,
                    title: title.map(str::to_owned),
                    bounds: Bounds {
                        x: 0.0,
                        y: 0.0,
                        w: 1200.0,
                        h: 800.0,
                    },
                    layer: 0,
                    on_screen: true,
                })
                .collect(),
        }
    }

    fn teams_window(title: &str) -> ObservedWindows {
        let w = WindowInfo {
            id: 7,
            title: Some(format!("{title} | Microsoft Teams")),
            meeting_name: Some(title.to_owned()),
            bounds: Bounds {
                x: 0.0,
                y: 0.0,
                w: 1200.0,
                h: 800.0,
            },
            layer: 0,
            on_screen: true,
            class: Some("call".to_owned()),
        };
        ObservedWindows {
            owner_pid: TEAMS,
            call_window: Some(w.clone()),
            main_window: None,
            compact_window: None,
            popout_windows: Vec::new(),
            presenting_toolbar: None,
            sharing: "none".to_owned(),
            all: vec![w],
        }
    }

    impl H {
        fn new() -> Self {
            let mut set = DetectorSet::new();
            set.set_observer_available(true);
            set.set_observer_sees_windows(true);
            let mut h = Self {
                set,
                t0: Instant::now(),
            };
            h.set.step_at(h.t0, DetectorInput::Apps(&all_apps()));
            h
        }

        fn at(&self, ms: u64) -> Instant {
            self.t0 + Duration::from_millis(ms)
        }

        fn mic(&mut self, ms: u64, pids: &[u32]) -> Vec<DetectorOutput> {
            let state = ExternalMicState {
                reliable: true,
                external_active: !pids.is_empty(),
                pids: pids.to_vec(),
            };
            self.set
                .step_at(self.at(ms), DetectorInput::ExternalMic(&state))
        }

        fn windows(&mut self, ms: u64, w: &AppWindows) -> Vec<DetectorOutput> {
            self.set.observe_app_windows(self.at(ms), w)
        }

        fn tick(&mut self, ms: u64) -> Vec<DetectorOutput> {
            let t = self.at(ms);
            self.set.step_at(t, DetectorInput::Tick(t))
        }

        fn ticks(&mut self, from: u64, to: u64) -> Vec<DetectorOutput> {
            let mut out = Vec::new();
            let mut ms = from;
            while ms <= to {
                out.extend(self.tick(ms));
                ms += 250;
            }
            out
        }

        fn record(&mut self, ms: u64, id: &CallId) {
            self.set.step_at(
                self.at(ms),
                DetectorInput::RecordingStarted { call_id: Some(id) },
            );
        }
    }

    fn detected(out: &[DetectorOutput]) -> Vec<&ipc::DetectedCall> {
        out.iter()
            .filter_map(|o| match o {
                DetectorOutput::CallDetected(c) => Some(c),
                _ => None,
            })
            .collect()
    }

    fn ended(out: &[DetectorOutput]) -> Vec<&CallId> {
        out.iter()
            .filter_map(|o| match o {
                DetectorOutput::CallEnded { call_id } => Some(call_id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn meet_titles() {
        use TitleKind::*;
        assert_eq!(
            meet_title("Meet - abc-defg-hij - Google Chrome"),
            Call(None)
        );
        assert_eq!(
            meet_title("Meet – Weekly sync - Google Chrome - Mihir"),
            Call(Some("Weekly sync".into()))
        );
        assert_eq!(
            meet_title("Meet - Design review - Camera and microphone recording - Google Chrome"),
            Call(Some("Design review".into()))
        );
        assert_eq!(meet_title("Meet - Budget"), Call(Some("Budget".into())));
        assert_eq!(meet_title("Google Meet - Google Chrome"), Other);
        assert_eq!(meet_title("Meeting notes - Google Docs"), Other);
        assert_eq!(meet_title("Inbox (3) - Gmail"), Other);
    }

    #[test]
    fn zoom_and_slack_titles() {
        use TitleKind::*;
        assert_eq!(zoom_title("Zoom Meeting"), Call(None));
        assert_eq!(zoom_title("Zoom Meeting 40-Minutes"), Call(None));
        assert_eq!(zoom_title("zoom share toolbar window"), Sharing);
        assert_eq!(zoom_title("Zoom Workplace"), Other);
        assert_eq!(zoom_title("Settings"), Other);
        assert_eq!(
            slack_title("Huddle: #design – Acme – Slack"),
            Call(Some("Huddle: #design".into()))
        );
        assert_eq!(slack_title("Huddle"), Call(None));
        assert_eq!(slack_title("general (Channel) - Acme - Slack"), Other);
    }

    #[test]
    fn every_adapter_is_watched() {
        let prefixes = watched_bundle_prefixes();
        for p in [
            "com.microsoft.teams",
            "us.zoom.xos",
            "com.tinyspeck.slackmacgap",
            "com.google.Chrome",
            "com.apple.Safari$",
            "com.microsoft.edgemac",
            "company.thebrowser.Browser",
        ] {
            assert!(prefixes.iter().any(|x| x == p), "{p}");
        }
        assert!(bundle_matches("com.apple.Safari", "com.apple.Safari$"));
        assert!(!bundle_matches(
            "com.apple.SafariPlatformSupport.Helper",
            "com.apple.Safari$"
        ));
        assert!(bundle_matches(
            "com.microsoft.teams2",
            "com.microsoft.teams"
        ));
        assert!(bundle_matches(
            "com.google.Chrome.canary",
            "com.google.Chrome"
        ));
    }

    #[test]
    fn zoom_meeting_is_detected_and_ends_with_its_window_and_mic() {
        let mut h = H::new();
        h.mic(0, &[ZOOM]);
        let mut out = h.windows(100, &raw(ZOOM, "us.zoom.xos", &[(1, Some("Zoom Meeting"))]));
        out.extend(h.ticks(250, DETECT_DWELL_CONFIRMED_MS + 500));
        let calls = detected(&out);
        assert_eq!(calls.len(), 1, "{out:?}");
        assert_eq!(calls[0].app, ipc::App::Zoom);
        assert_eq!(calls[0].title, None);
        let id = calls[0].call_id.clone();
        h.record(10_000, &id);

        // Muted with the window still up: the call goes on.
        h.mic(20_000, &[]);
        assert!(ended(&h.ticks(20_250, 30_000)).is_empty());

        // Window gone too: over within the confirm time.
        h.windows(40_000, &raw(ZOOM, "us.zoom.xos", &[]));
        let out = h.ticks(40_250, 40_000 + CALL_END_CONFIRM_MS + 500);
        assert_eq!(ended(&out), vec![&id]);
        assert!(h.set.app_running_for(&id));
    }

    #[test]
    fn zoom_sharing_keeps_the_call_while_the_meeting_window_is_hidden() {
        let mut h = H::new();
        h.mic(0, &[ZOOM]);
        let out = [
            h.windows(100, &raw(ZOOM, "us.zoom.xos", &[(1, Some("Zoom Meeting"))])),
            h.ticks(250, DETECT_DWELL_CONFIRMED_MS + 500),
        ]
        .concat();
        let id = detected(&out)[0].call_id.clone();
        h.record(10_000, &id);
        h.windows(
            20_000,
            &raw(
                ZOOM,
                "us.zoom.xos",
                &[(2, Some("zoom share toolbar window"))],
            ),
        );
        h.mic(20_100, &[]);
        assert!(ended(&h.ticks(20_250, 40_000)).is_empty());
    }

    #[test]
    fn an_app_holding_the_mic_without_a_known_window_prompts_after_the_longer_dwell() {
        let mut h = H::new();
        h.mic(0, &[401]);
        h.windows(100, &raw(SLACK, "com.tinyspeck.slackmacgap", &[(1, None)]));
        assert!(detected(&h.ticks(250, DETECT_DWELL_MIC_ONLY_MS - 500)).is_empty());
        let out = h.ticks(
            DETECT_DWELL_MIC_ONLY_MS - 250,
            DETECT_DWELL_MIC_ONLY_MS + 500,
        );
        let calls = detected(&out);
        assert_eq!(calls.len(), 1, "{out:?}");
        assert_eq!(calls[0].app, ipc::App::Slack);
    }

    #[test]
    fn slack_huddle_window_gives_the_title() {
        let mut h = H::new();
        h.mic(0, &[401]);
        let out = [
            h.windows(
                100,
                &raw(
                    SLACK,
                    "com.tinyspeck.slackmacgap",
                    &[(1, None), (2, Some("Huddle: #design – Acme – Slack"))],
                ),
            ),
            h.ticks(250, DETECT_DWELL_CONFIRMED_MS + 500),
        ]
        .concat();
        let calls = detected(&out);
        assert_eq!(calls.len(), 1, "{out:?}");
        assert_eq!(calls[0].title.as_deref(), Some("Huddle: #design"));
    }

    #[test]
    fn meet_in_chrome_survives_a_tab_switch_and_ends_when_the_mic_is_released() {
        let mut h = H::new();
        h.windows(
            0,
            &raw(
                CHROME,
                "com.google.Chrome",
                &[(9, Some("Meet - Weekly sync - Google Chrome"))],
            ),
        );
        // The tab alone (lobby before the mic, or a finished call's tab) is nothing.
        assert!(detected(&h.ticks(250, 20_000)).is_empty());

        h.mic(20_000, &[CHROME_HELPER]);
        let out = h.ticks(20_250, 20_000 + DETECT_DWELL_CONFIRMED_MS + 500);
        let calls = detected(&out);
        assert_eq!(calls.len(), 1, "{out:?}");
        assert_eq!(calls[0].app, ipc::App::Meet);
        assert_eq!(calls[0].title.as_deref(), Some("Weekly sync"));
        let id = calls[0].call_id.clone();
        h.record(30_000, &id);

        // Another tab in front: the helper sends no title for it.
        h.windows(40_000, &raw(CHROME, "com.google.Chrome", &[(9, None)]));
        assert!(ended(&h.ticks(40_250, 60_000)).is_empty());

        h.mic(70_000, &[]);
        assert!(ended(&h.ticks(70_250, 70_000 + BROWSER_CALL_END_CONFIRM_MS - 500)).is_empty());
        let out = h.ticks(
            70_000 + BROWSER_CALL_END_CONFIRM_MS - 250,
            70_000 + BROWSER_CALL_END_CONFIRM_MS + 500,
        );
        assert_eq!(ended(&out), vec![&id]);
    }

    #[test]
    fn a_browser_with_the_mic_and_no_meet_tab_is_not_a_call() {
        let mut h = H::new();
        h.mic(0, &[CHROME_HELPER]);
        h.windows(100, &raw(CHROME, "com.google.Chrome", &[(9, None)]));
        assert!(detected(&h.ticks(250, 60_000)).is_empty());
    }

    #[test]
    fn a_meet_tab_does_not_claim_another_apps_microphone() {
        let mut h = H::new();
        h.windows(
            0,
            &raw(
                CHROME,
                "com.google.Chrome",
                &[(9, Some("Meet - abc-defg-hij - Google Chrome"))],
            ),
        );
        // Zoom holds the mic, Chrome does not.
        h.mic(1_000, &[ZOOM]);
        let out = h.ticks(1_250, DETECT_DWELL_MIC_ONLY_MS + 2_000);
        let calls = detected(&out);
        assert_eq!(calls.len(), 1, "{out:?}");
        assert_eq!(calls[0].app, ipc::App::Zoom);
    }

    #[test]
    fn meet_in_safari_counts_a_mic_holder_outside_the_bundle() {
        let mut h = H::new();
        h.windows(
            0,
            &raw(SAFARI, "com.apple.Safari", &[(9, Some("Meet - Budget"))]),
        );
        h.mic(1_000, &[9_999]);
        let out = h.ticks(1_250, 1_000 + DETECT_DWELL_CONFIRMED_MS + 500);
        let calls = detected(&out);
        assert_eq!(calls.len(), 1, "{out:?}");
        assert_eq!(calls[0].app, ipc::App::Meet);
        assert_eq!(calls[0].title.as_deref(), Some("Budget"));
    }

    #[test]
    fn a_second_apps_call_waits_for_the_first_to_end() {
        let mut h = H::new();
        h.mic(0, &[101]);
        let t = h.at(100);
        let mut out = h
            .set
            .step_at(t, DetectorInput::Windows(&teams_window("Standup")));
        out.extend(h.ticks(250, DETECT_DWELL_CONFIRMED_MS + 500));
        let calls = detected(&out);
        assert_eq!(calls.len(), 1, "{out:?}");
        assert_eq!(calls[0].app, ipc::App::Teams);
        let teams_id = calls[0].call_id.clone();
        h.record(10_000, &teams_id);

        // A Zoom meeting starts while the Teams call is recorded: nothing is reported.
        h.mic(20_000, &[101, ZOOM]);
        h.windows(
            20_100,
            &raw(ZOOM, "us.zoom.xos", &[(1, Some("Zoom Meeting"))]),
        );
        let out = h.ticks(20_250, 40_000);
        assert!(
            detected(&out).is_empty() && ended(&out).is_empty(),
            "{out:?}"
        );

        // Teams hangs up; Zoom is still going and is reported now.
        h.mic(50_000, &[ZOOM]);
        let mut gone = teams_window("Standup");
        gone.call_window = None;
        gone.all.clear();
        let t = h.at(50_100);
        let mut out = h.set.step_at(t, DetectorInput::Windows(&gone));
        out.extend(h.ticks(
            50_250,
            50_000 + CALL_END_CONFIRM_MS + DETECT_DWELL_CONFIRMED_MS + 1_000,
        ));
        assert_eq!(ended(&out), vec![&teams_id]);
        let calls = detected(&out);
        assert_eq!(calls.len(), 1, "{out:?}");
        assert_eq!(calls[0].app, ipc::App::Zoom);
    }

    #[test]
    fn other_apps_do_not_disturb_teams() {
        let mut h = H::new();
        // Chrome plays a Meet tab title and Slack is open; the Teams call is detected as before.
        h.windows(
            0,
            &raw(
                CHROME,
                "com.google.Chrome",
                &[(9, Some("Meet - abc-defg-hij"))],
            ),
        );
        h.mic(1_000, &[101]);
        let t = h.at(1_100);
        let mut out = h
            .set
            .step_at(t, DetectorInput::Windows(&teams_window("Standup")));
        out.extend(h.ticks(1_250, 1_000 + DETECT_DWELL_CONFIRMED_MS + 500));
        let calls = detected(&out);
        assert_eq!(calls.len(), 1, "{out:?}");
        assert_eq!(calls[0].app, ipc::App::Teams);
        assert_eq!(calls[0].title.as_deref(), Some("Standup"));
    }

    #[test]
    fn an_app_quitting_ends_its_call_as_a_process_exit() {
        let mut h = H::new();
        h.mic(0, &[ZOOM]);
        let out = [
            h.windows(100, &raw(ZOOM, "us.zoom.xos", &[(1, Some("Zoom Meeting"))])),
            h.ticks(250, DETECT_DWELL_CONFIRMED_MS + 500),
        ]
        .concat();
        let id = detected(&out)[0].call_id.clone();
        h.record(10_000, &id);
        let without: Vec<ObservedApp> = all_apps().into_iter().filter(|a| a.pid != ZOOM).collect();
        h.mic(20_000, &[]);
        let mut out = h.set.step_at(h.at(20_100), DetectorInput::Apps(&without));
        out.extend(h.set.step_at(h.at(20_200), DetectorInput::Apps(&without)));
        out.extend(h.ticks(20_250, 30_000));
        assert_eq!(ended(&out), vec![&id]);
        assert!(!h.set.app_running_for(&id));
    }
}
