//! Meeting observer sidecar client (BACKEND-SPEC 1.2.6, protocol 2.2, events 2.3,
//! `native/meeting-observer/README.md`).
//!
//! The observer prints NDJSON on stdout (`hello`, `apps`, `windows`, `roster`, `active_speaker`, `ax_status`,
//! `error`, `heartbeat`; extra fields and unknown types such as `ready` are tolerated). [`ObserverClient`] runs it
//! for the app lifetime, keeps an [`ObserverSnapshot`] for late subscribers and broadcasts every event.
//!
//! The helper reports a missing Accessibility grant as `error{code:"permission_denied", permission:"accessibility"}`
//! (README) where the spec table says `ax_not_trusted`; both are accepted and normalised to
//! [`AX_NOT_TRUSTED`].

use std::sync::Arc;

use camino::Utf8PathBuf;
use mt_core::paths::{SIDECAR_MEETING_OBSERVER, SidecarPaths};
use serde::Deserialize;
use tokio::sync::{broadcast, mpsc};

use crate::Result;
use crate::constants::{
    LONG_LIVED_BACKOFF, OBSERVER_MAX_RESTARTS, OBSERVER_RESTART_WINDOW_MS,
    SHARED_BROADCAST_CAPACITY,
};
use crate::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
    SupervisorEvent,
};

/// Normalised error code for "Accessibility is not granted".
pub const AX_NOT_TRUSTED: &str = "ax_not_trusted";
// Revision R2: synthetic error code broadcast when the observer supervisor gives up (not sent by the helper).
/// Error code broadcast by the client (not the helper) when the observer is gone for this launch.
pub const OBSERVER_UNAVAILABLE: &str = "observer_unavailable";

/// One stdout line of the observer.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// Shape fixed by BACKEND-SPEC 2.3 / 1.2.11; events are short-lived, boxing would change the agreed API.
#[allow(clippy::large_enum_variant)]
pub enum ObserverEvent {
    /// First line; readiness.
    Hello {
        /// Helper version.
        version: String,
        /// Accessibility granted.
        ax_trusted: bool,
        /// Screen Recording granted (window titles available).
        screen_recording: bool,
        /// `teams-adapter.json` version in use.
        adapter_version: String,
    },
    /// Full set of watched apps.
    Apps {
        /// Teams apps with their helper pids.
        apps: Vec<ObservedApp>,
    },
    /// Window classification of one watched app.
    Windows(ObservedWindows),
    /// Participants (self excluded).
    Roster {
        /// tiles | people_pane | both
        source: String,
        /// Deduped participants.
        participants: Vec<Participant>,
        /// `participants.len()`.
        count: u32,
        /// The AX walk hit its node limit.
        truncated: bool,
    },
    /// Who is talking, per AX.
    ActiveSpeaker {
        /// Display name, null when nobody.
        name: Option<String>,
        /// ax_speaking_suffix | ax_single_unmuted | none
        confidence: String,
        /// false when AX produced nothing.
        available: bool,
    },
    /// AX capability changes.
    AxStatus {
        /// Whether AX yields tiles.
        available: bool,
        /// not_trusted | empty_tree | timeout | no_webarea | disabled
        #[serde(default)]
        reason: Option<String>,
        /// The pid that hosts the web content.
        #[serde(default)]
        web_area_pid: Option<u32>,
    },
    /// Deduped errors (`permission_denied`+accessibility is normalised to [`AX_NOT_TRUSTED`]).
    Error {
        /// Error code.
        code: String,
        /// Human-readable.
        #[serde(default)]
        message: Option<String>,
    },
    /// Every 5 s.
    Heartbeat {
        /// Helper uptime.
        uptime_ms: u64,
    },
    /// `ready`, `ax_node` and anything newer.
    #[serde(other)]
    Unknown,
}

/// A watched Teams app.
#[derive(Debug, Clone, Deserialize)]
pub struct ObservedApp {
    /// e.g. com.microsoft.teams2
    pub bundle_id: String,
    /// Main process pid.
    pub pid: u32,
    /// Localised name.
    pub name: String,
    /// Every process whose executable lies inside the bundle (the WebView helper holds the mic).
    #[serde(default)]
    pub helper_pids: Vec<u32>,
    /// Epoch ms.
    #[serde(default)]
    pub launched_at: Option<i64>,
}

/// Window classification of one watched app.
#[derive(Debug, Clone, Deserialize)]
pub struct ObservedWindows {
    /// The app pid (helper windows are folded in).
    pub owner_pid: u32,
    /// The meeting window.
    #[serde(default)]
    pub call_window: Option<WindowInfo>,
    /// The main Teams window.
    #[serde(default)]
    pub main_window: Option<WindowInfo>,
    /// Compact call view.
    #[serde(default)]
    pub compact_window: Option<WindowInfo>,
    /// Further call windows.
    #[serde(default)]
    pub popout_windows: Vec<WindowInfo>,
    /// "You're presenting" toolbar.
    #[serde(default)]
    pub presenting_toolbar: Option<WindowInfo>,
    /// none | local | unknown
    #[serde(default = "sharing_unknown")]
    pub sharing: String,
    /// Every window with its class.
    #[serde(default)]
    pub all: Vec<WindowInfo>,
}

fn sharing_unknown() -> String {
    "unknown".to_owned()
}

impl ObservedWindows {
    /// The meeting title: `meeting_name`, else the window title without ` | Microsoft Teams`. None when unknown or
    /// generic.
    pub fn meeting_title(&self) -> Option<String> {
        let w = self.call_window.as_ref()?;
        let raw = w.meeting_name.as_deref().or(w.title.as_deref())?.trim();
        let cleaned = raw.strip_suffix("| Microsoft Teams").unwrap_or(raw).trim();
        if cleaned.is_empty() || cleaned.eq_ignore_ascii_case("Microsoft Teams") {
            None
        } else {
            Some(cleaned.to_owned())
        }
    }

    /// The user is sharing their own screen (toolbar visible or `sharing == "local"`).
    pub fn is_presenting(&self) -> bool {
        self.presenting_toolbar.is_some() || self.sharing == "local"
    }
}

/// One window.
#[derive(Debug, Clone, Deserialize)]
pub struct WindowInfo {
    /// CGWindowID.
    pub id: u32,
    /// kCGWindowName (null without Screen Recording).
    #[serde(default)]
    pub title: Option<String>,
    /// Title without the Teams suffix.
    #[serde(default)]
    pub meeting_name: Option<String>,
    /// Screen bounds.
    pub bounds: Bounds,
    /// Window layer.
    #[serde(default)]
    pub layer: i32,
    /// On screen.
    #[serde(default)]
    pub on_screen: bool,
    /// main | call | compact | popout | toolbar | stub | chat_popout | unknown
    #[serde(default)]
    pub class: Option<String>,
}

/// Window bounds in points.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Bounds {
    /// Left.
    pub x: f64,
    /// Top.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}

/// One meeting participant.
#[derive(Debug, Clone, Deserialize)]
pub struct Participant {
    /// Display name.
    pub name: String,
    /// Mic muted, if known.
    #[serde(default)]
    pub muted: Option<bool>,
    /// Speaking, if known.
    #[serde(default)]
    pub speaking: Option<bool>,
    /// Organizer | Presenter | Attendee
    #[serde(default)]
    pub role: Option<String>,
}

/// `macos-meeting-observer` argv (BACKEND-SPEC 6.2).
#[derive(Clone, Debug)]
pub struct MeetingObserverProtocol {
    /// `com.microsoft.teams`
    pub bundle_prefixes: Vec<String>,
    /// Our app pid.
    pub self_pid: u32,
    /// `settings.read_speaker_names`.
    pub ax: bool,
    /// `<dir>/teams-adapter.json`.
    pub adapter_path: Option<Utf8PathBuf>,
    /// Where the helper saves the call window's accessibility tree (once per call) when it finds no names in it.
    /// The tree is the only evidence of what Teams exposes, so it is kept for writing the adapter. `None` = off.
    pub diagnostics_dir: Option<Utf8PathBuf>,
}

// Revision R2: the helper sends `permission_denied` + `permission:"accessibility"` (README) where 2.2.2 says
// `ax_not_trusted`; both are accepted and normalised to [`AX_NOT_TRUSTED`].
/// Parses one observer stdout line (normalising the Accessibility error).
pub fn parse_observer_line(line: &str) -> Option<ObserverEvent> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let mut value: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            tracing::debug!(error = %e, line, "non-JSON observer line");
            return None;
        }
    };
    if let Some(obj) = value.as_object_mut() {
        let is_ax_denied = obj.get("type").and_then(|t| t.as_str()) == Some("error")
            && obj.get("code").and_then(|c| c.as_str()) == Some("permission_denied")
            && obj
                .get("permission")
                .and_then(|p| p.as_str())
                .is_none_or(|p| p == "accessibility");
        if is_ax_denied {
            obj.insert("code".into(), AX_NOT_TRUSTED.into());
        }
    }
    match serde_json::from_value(value) {
        Ok(ev) => Some(ev),
        Err(e) => {
            tracing::warn!(error = %e, line, "malformed observer event");
            None
        }
    }
}

impl SidecarProtocol for MeetingObserverProtocol {
    const NAME: &'static str = SIDECAR_MEETING_OBSERVER;
    type Event = ObserverEvent;

    /// Exactly the argv of BACKEND-SPEC 6.2.
    fn argv(&self) -> Vec<std::ffi::OsString> {
        let mut v: Vec<std::ffi::OsString> = vec![
            "--bundle-prefixes".into(),
            self.bundle_prefixes.join(",").into(),
            "--self-pid".into(),
            self.self_pid.to_string().into(),
            "--apps-interval-ms".into(),
            "1000".into(),
            "--windows-interval-ms".into(),
            "1000".into(),
            "--ax-interval-ms".into(),
            "1000".into(),
            "--roster-interval-ms".into(),
            "5000".into(),
            "--ax".into(),
            if self.ax { "on" } else { "off" }.into(),
        ];
        if let Some(adapter) = &self.adapter_path {
            v.push("--adapter".into());
            v.push(adapter.as_str().into());
        }
        if let Some(dir) = &self.diagnostics_dir {
            v.push("--diagnostics-dir".into());
            v.push(dir.as_str().into());
        }
        v
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Piped
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Lines
    }
    /// stderr is free text; logged, never parsed.
    fn parse_stderr(&mut self, _line: &str) -> Option<ObserverEvent> {
        None
    }
    fn parse_stdout(&mut self, line: &str) -> Option<ObserverEvent> {
        parse_observer_line(line)
    }
    /// Hello -> Ready.
    fn readiness(&self, ev: &ObserverEvent) -> Readiness {
        match ev {
            ObserverEvent::Hello { .. } => Readiness::Ready,
            _ => Readiness::Neutral,
        }
    }
    fn ready_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(crate::constants::OBSERVER_READY_TIMEOUT_MS)
    }
    /// { max_restarts: 5, window: 5 min, backoff: [1 s, 2 s, 5 s, 10 s, 30 s], restart_on_fatal_ready: true }
    fn restart(&self) -> RestartPolicy {
        RestartPolicy {
            max_restarts: OBSERVER_MAX_RESTARTS,
            window: std::time::Duration::from_millis(OBSERVER_RESTART_WINDOW_MS),
            backoff: &LONG_LIVED_BACKOFF,
            restart_on_fatal_ready: true,
        }
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::CloseStdin {
            grace: std::time::Duration::from_millis(crate::constants::OBSERVER_STOP_GRACE_MS),
        }
    }
}

/// Last apps/windows/roster/active_speaker/ax_status, for late subscribers.
#[derive(Debug, Clone, Default)]
pub struct ObserverSnapshot {
    /// The last `hello`.
    pub hello: Option<ObserverEvent>,
    /// Watched apps.
    pub apps: Vec<ObservedApp>,
    /// Last `windows` event (the observer sends one per watched app; latest wins).
    pub windows: Option<ObservedWindows>,
    /// Last roster.
    pub roster: Vec<Participant>,
    /// Last active speaker.
    pub active_speaker: Option<String>,
    /// AX availability (None until known).
    pub ax_available: Option<bool>,
    /// Observer gave up (budget exhausted) or binary missing: detection falls back to mic-only dwell.
    pub unavailable: bool,
}

impl ObserverSnapshot {
    /// Folds one event into the snapshot.
    pub fn apply(&mut self, ev: &ObserverEvent) {
        match ev {
            ObserverEvent::Hello { ax_trusted, .. } => {
                self.hello = Some(ev.clone());
                self.unavailable = false;
                if !ax_trusted {
                    self.ax_available = Some(false);
                }
            }
            ObserverEvent::Apps { apps } => {
                self.apps = apps.clone();
                if let Some(w) = &self.windows
                    && !apps.iter().any(|a| a.pid == w.owner_pid)
                {
                    self.windows = None;
                }
            }
            ObserverEvent::Windows(w) => self.windows = Some(w.clone()),
            ObserverEvent::Roster { participants, .. } => self.roster = participants.clone(),
            ObserverEvent::ActiveSpeaker {
                name, available, ..
            } => {
                self.active_speaker = name.clone();
                if !available {
                    self.ax_available = Some(false);
                }
            }
            ObserverEvent::AxStatus { available, .. } => self.ax_available = Some(*available),
            ObserverEvent::Error { code, .. } if code == AX_NOT_TRUSTED => {
                self.ax_available = Some(false)
            }
            ObserverEvent::Error { code, .. } if code == OBSERVER_UNAVAILABLE => {
                self.unavailable = true;
                self.apps.clear();
                self.windows = None;
            }
            ObserverEvent::Error { .. }
            | ObserverEvent::Heartbeat { .. }
            | ObserverEvent::Unknown => {}
        }
    }
}

/// App-lifetime observer: supervisor + broadcast + snapshot.
pub struct ObserverClient {
    supervisor: tokio::sync::Mutex<Option<Supervisor<MeetingObserverProtocol>>>,
    tx: broadcast::Sender<ObserverEvent>,
    latest: Arc<parking_lot::Mutex<ObserverSnapshot>>,
}

impl ObserverClient {
    /// Spawns the observer (within a Tokio runtime).
    pub fn start(paths: SidecarPaths, p: MeetingObserverProtocol) -> Self {
        let (sup, rx) = Supervisor::spawn(paths, p);
        Self::with_supervisor(Some(sup), rx)
    }

    fn with_supervisor(
        sup: Option<Supervisor<MeetingObserverProtocol>>,
        rx: mpsc::Receiver<SupervisorEvent<ObserverEvent>>,
    ) -> Self {
        let (tx, _) = broadcast::channel(SHARED_BROADCAST_CAPACITY);
        let latest = Arc::new(parking_lot::Mutex::new(ObserverSnapshot::default()));
        tokio::spawn(pump(rx, tx.clone(), latest.clone()));
        Self {
            supervisor: tokio::sync::Mutex::new(sup),
            tx,
            latest,
        }
    }

    /// Every event from now on (plus `error{code: observer_unavailable}` if the observer gives up).
    pub fn subscribe(&self) -> broadcast::Receiver<ObserverEvent> {
        self.tx.subscribe()
    }

    /// The last state, for late subscribers.
    pub fn latest(&self) -> ObserverSnapshot {
        self.latest.lock().clone()
    }

    /// Writes "ax on" / "ax off".
    pub async fn set_ax(&self, on: bool) -> Result<()> {
        let guard = self.supervisor.lock().await;
        match guard.as_ref() {
            Some(sup) => sup.write_stdin(if on { "ax on" } else { "ax off" }).await,
            None => Err(crate::Error::NotRunning {
                name: SIDECAR_MEETING_OBSERVER,
            }),
        }
    }

    /// Closes stdin (the observer exits 0), SIGTERM/SIGKILL fallback.
    pub async fn stop(self) -> Result<()> {
        let sup = self.supervisor.lock().await.take();
        match sup {
            Some(s) => s.stop().await.map(|_| ()),
            None => Ok(()),
        }
    }
}

async fn pump(
    mut rx: mpsc::Receiver<SupervisorEvent<ObserverEvent>>,
    tx: broadcast::Sender<ObserverEvent>,
    latest: Arc<parking_lot::Mutex<ObserverSnapshot>>,
) {
    while let Some(ev) = rx.recv().await {
        let ev = match ev {
            SupervisorEvent::Event(ev) => ev,
            SupervisorEvent::GaveUp { reason } => {
                tracing::warn!(%reason, "meeting observer unavailable for this launch");
                ObserverEvent::Error {
                    code: OBSERVER_UNAVAILABLE.into(),
                    message: Some(reason),
                }
            }
            SupervisorEvent::Restarting {
                attempt, reason, ..
            } => {
                tracing::info!(attempt, ?reason, "meeting observer restarting");
                continue;
            }
            _ => continue,
        };
        if let ObserverEvent::Error { code, message } = &ev {
            tracing::info!(%code, ?message, "meeting observer error");
        }
        latest.lock().apply(&ev);
        // No subscribers is fine.
        let _ = tx.send(ev);
    }
}

/// App-lifetime observer shared by the detector (idle) and the `CaptureSession` (recording).
pub type ObserverShared = Arc<ObserverClient>;

#[cfg(test)]
mod tests {
    use super::*;

    const HELLO: &str = r#"{"type":"hello","v":1,"ts":1730370000000,"version":"0.1.0","ax_trusted":true,"screen_recording":true,"bundle_prefixes":["com.microsoft.teams"],"adapter_version":"2026-10-31","ax_enabled":true,"pid":5120}"#;
    const APPS: &str = r#"{"type":"apps","v":1,"ts":1,"apps":[{"bundle_id":"com.microsoft.teams2","pid":4812,"name":"Microsoft Teams","helper_pids":[4830,4841],"launched_at":1730369000000}]}"#;
    const WINDOWS: &str = r#"{"type":"windows","v":1,"ts":1,"owner_pid":4812,"call_window":{"id":9123,"title":"Weekly sync | Microsoft Teams","meeting_name":"Weekly sync","bounds":{"x":120,"y":80,"w":1440,"h":900},"layer":0,"on_screen":true,"class":"call"},"main_window":{"id":9001,"title":"Chat | Microsoft Teams","meeting_name":null,"bounds":{"x":0,"y":0,"w":1200,"h":800},"layer":0,"on_screen":true,"class":"main"},"compact_window":null,"popout_windows":[],"presenting_toolbar":null,"sharing":"none","all":[{"id":9123,"title":"Weekly sync | Microsoft Teams","meeting_name":"Weekly sync","bounds":{"x":120,"y":80,"w":1440,"h":900},"layer":0,"on_screen":true,"class":"call"},{"id":9002,"title":null,"meeting_name":null,"bounds":{"x":0,"y":0,"w":10,"h":10},"layer":0,"on_screen":true,"class":"stub"}]}"#;
    const ROSTER: &str = r#"{"type":"roster","v":1,"ts":1,"source":"tiles","participants":[{"name":"Priya Natarajan","muted":true,"speaking":false,"role":null},{"name":"Jon Doe","muted":false,"speaking":true,"role":"Organizer"}],"count":2,"truncated":false,"available":true}"#;
    const SPEAKER: &str = r#"{"type":"active_speaker","v":1,"ts":1,"name":"Jon Doe","confidence":"ax_speaking_suffix","available":true}"#;
    const AX_OFF: &str = r#"{"type":"ax_status","v":1,"ts":1,"available":false,"reason":"empty_tree","web_area_pid":null}"#;
    const AX_DENIED: &str = r#"{"type":"error","v":1,"ts":1,"code":"permission_denied","permission":"accessibility","message":"Accessibility permission is not granted"}"#;
    const HEARTBEAT: &str = r#"{"type":"heartbeat","v":1,"ts":1,"uptime_ms":5000}"#;
    const READY: &str = r#"{"type":"ready","v":1,"ts":1,"pid":5120}"#;

    #[test]
    fn every_variant_parses() {
        let mut p = MeetingObserverProtocol {
            bundle_prefixes: vec!["com.microsoft.teams".into()],
            self_pid: 1,
            ax: true,
            adapter_path: None,
            diagnostics_dir: None,
        };
        let hello = p.parse_stdout(HELLO).expect("hello");
        assert_eq!(p.readiness(&hello), Readiness::Ready);
        match p.parse_stdout(APPS).expect("apps") {
            ObserverEvent::Apps { apps } => assert_eq!(apps[0].helper_pids, vec![4830, 4841]),
            other => panic!("{other:?}"),
        }
        match p.parse_stdout(WINDOWS).expect("windows") {
            ObserverEvent::Windows(w) => {
                assert_eq!(w.owner_pid, 4812);
                assert_eq!(w.meeting_title().as_deref(), Some("Weekly sync"));
                assert!(!w.is_presenting());
                assert_eq!(w.all.len(), 2);
            }
            other => panic!("{other:?}"),
        }
        match p.parse_stdout(ROSTER).expect("roster") {
            ObserverEvent::Roster {
                participants,
                count,
                ..
            } => {
                assert_eq!(count, 2);
                assert_eq!(participants[1].role.as_deref(), Some("Organizer"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            p.parse_stdout(SPEAKER),
            Some(ObserverEvent::ActiveSpeaker { name: Some(ref n), .. }) if n == "Jon Doe"
        ));
        assert!(matches!(
            p.parse_stdout(AX_OFF),
            Some(ObserverEvent::AxStatus { available: false, reason: Some(ref r), web_area_pid: None }) if r == "empty_tree"
        ));
        assert!(matches!(
            p.parse_stdout(HEARTBEAT),
            Some(ObserverEvent::Heartbeat { uptime_ms: 5000 })
        ));
        let ready = p.parse_stdout(READY).expect("ready");
        assert!(matches!(ready, ObserverEvent::Unknown));
        assert_eq!(p.readiness(&ready), Readiness::Neutral);
        assert!(p.parse_stdout("[observer] free text").is_none());
        assert!(
            p.parse_stdout(r#"{"type":"windows","v":1}"#).is_none(),
            "malformed is dropped"
        );
    }

    #[test]
    fn accessibility_errors_are_normalised() {
        for line in [
            AX_DENIED,
            r#"{"type":"error","v":1,"ts":1,"code":"ax_not_trusted","message":"x"}"#,
            r#"{"type":"error","v":1,"ts":1,"code":"permission_denied"}"#,
        ] {
            match parse_observer_line(line) {
                Some(ObserverEvent::Error { code, .. }) => assert_eq!(code, AX_NOT_TRUSTED),
                other => panic!("{other:?}"),
            }
        }
        // A different permission keeps its code.
        match parse_observer_line(
            r#"{"type":"error","v":1,"ts":1,"code":"permission_denied","permission":"screen"}"#,
        ) {
            Some(ObserverEvent::Error { code, .. }) => assert_eq!(code, "permission_denied"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn title_cleaning() {
        let w: ObservedWindows = serde_json::from_str(
            r#"{"owner_pid":1,"call_window":{"id":1,"title":"Q4 planning sync | Microsoft Teams","meeting_name":null,"bounds":{"x":0,"y":0,"w":800,"h":600},"layer":0,"on_screen":true}}"#,
        )
        .expect("windows");
        assert_eq!(w.meeting_title().as_deref(), Some("Q4 planning sync"));
        assert_eq!(w.sharing, "unknown");
        let generic: ObservedWindows = serde_json::from_str(
            r#"{"owner_pid":1,"call_window":{"id":1,"title":"Microsoft Teams","bounds":{"x":0,"y":0,"w":800,"h":600}},"presenting_toolbar":{"id":2,"bounds":{"x":0,"y":0,"w":400,"h":60},"layer":25}}"#,
        )
        .expect("windows");
        assert_eq!(generic.meeting_title(), None);
        assert!(generic.is_presenting());
    }

    #[test]
    fn snapshot_tracks_ax_status() {
        let mut s = ObserverSnapshot::default();
        for l in [HELLO, APPS, WINDOWS, ROSTER, SPEAKER] {
            s.apply(&parse_observer_line(l).expect("event"));
        }
        assert_eq!(s.roster.len(), 2);
        assert_eq!(s.active_speaker.as_deref(), Some("Jon Doe"));
        assert!(s.windows.is_some());
        assert_eq!(s.ax_available, None);
        s.apply(&parse_observer_line(AX_OFF).expect("ax"));
        assert_eq!(s.ax_available, Some(false));
        s.apply(&parse_observer_line(r#"{"type":"ax_status","v":1,"ts":1,"available":true,"reason":null,"web_area_pid":4812}"#).expect("ax"));
        assert_eq!(s.ax_available, Some(true));
        s.apply(&parse_observer_line(AX_DENIED).expect("denied"));
        assert_eq!(s.ax_available, Some(false));
        // Teams quit: windows of the old pid are forgotten.
        s.apply(&parse_observer_line(r#"{"type":"apps","v":1,"ts":1,"apps":[]}"#).expect("apps"));
        assert!(s.windows.is_none());
    }

    #[test]
    fn argv_matches_spec() {
        let p = MeetingObserverProtocol {
            bundle_prefixes: vec!["com.microsoft.teams".into()],
            self_pid: 777,
            ax: false,
            adapter_path: Some("/b/teams-adapter.json".into()),
            diagnostics_dir: Some("/s/diagnostics".into()),
        };
        let argv: Vec<String> = p
            .argv()
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            argv,
            [
                "--bundle-prefixes",
                "com.microsoft.teams",
                "--self-pid",
                "777",
                "--apps-interval-ms",
                "1000",
                "--windows-interval-ms",
                "1000",
                "--ax-interval-ms",
                "1000",
                "--roster-interval-ms",
                "5000",
                "--ax",
                "off",
                "--adapter",
                "/b/teams-adapter.json",
                "--diagnostics-dir",
                "/s/diagnostics"
            ]
        );
    }

    #[tokio::test]
    async fn client_broadcasts_and_propagates_give_up() {
        let (ev_tx, ev_rx) = mpsc::channel(16);
        let client = ObserverClient::with_supervisor(None, ev_rx);
        let mut sub = client.subscribe();
        for l in [HELLO, AX_OFF] {
            ev_tx
                .send(SupervisorEvent::Event(
                    parse_observer_line(l).expect("event"),
                ))
                .await
                .expect("send");
        }
        ev_tx
            .send(SupervisorEvent::GaveUp {
                reason: "budget".into(),
            })
            .await
            .expect("send");
        assert!(matches!(sub.recv().await, Ok(ObserverEvent::Hello { .. })));
        assert!(matches!(
            sub.recv().await,
            Ok(ObserverEvent::AxStatus {
                available: false,
                ..
            })
        ));
        assert!(
            matches!(sub.recv().await, Ok(ObserverEvent::Error { ref code, .. }) if code == OBSERVER_UNAVAILABLE)
        );
        let snap = client.latest();
        assert!(snap.unavailable);
        assert_eq!(snap.ax_available, Some(false));
        assert!(client.set_ax(true).await.is_err());
        client.stop().await.expect("stop");
    }
}
