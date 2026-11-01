//! Screen keyframes sidecar client (BACKEND-SPEC 1.2.5, argv in 6.2).
//!
//! `macos-screen-keyframes` writes `frame-<offset9>.jpg` files into `--output-dir` and reports each one as an NDJSON
//! `frame` line on stderr. stdin takes `presenting on|off|auto` and `snapshot`; EOF is the normal stop.

use camino::{Utf8Path, Utf8PathBuf};
use mt_core::paths::{SIDECAR_SCREEN_KEYFRAMES, SidecarPaths};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::Result;
use crate::audio_tap::parse_json_line;
use crate::constants::{FRAMES_BACKOFF, FRAMES_MAX_RESTARTS, FRAMES_RESTART_WINDOW_MS};
use crate::supervisor::{
    Readiness, RestartPolicy, SidecarProtocol, StdinMode, StdoutMode, StopStrategy, Supervisor,
    SupervisorEvent,
};

/// argv of `macos-screen-keyframes` (BACKEND-SPEC 6.2).
#[derive(Clone, Debug)]
pub struct ScreenFramesProtocol {
    /// `<meeting>/frames`
    pub output_dir: Utf8PathBuf,
    /// `started_at` in epoch ms: the helper stamps offsets on the meeting clock.
    pub start_epoch_ms: i64,
    /// `settings.snapshot_interval_s * 1000`
    pub interval_ms: u32,
    /// `min(1500, interval_ms)`
    pub settle_ms: u32,
    /// 300000 (6.2) — the 60000 in 1.2.5 is superseded by the argv table.
    pub heartbeat_ms: u32,
    /// Change threshold from the sensitivity map.
    pub threshold: f64,
    /// 1920
    pub max_long_edge: u32,
    /// `com.microsoft.teams2,com.microsoft.teams`
    pub bundle_ids: Vec<String>,
    /// Our own bundle id.
    pub exclude_bundle_ids: Vec<String>,
}

impl ScreenFramesProtocol {
    /// The 6.2 defaults for a meeting folder: Teams bundle ids, 300 s heartbeat, 1920 px.
    pub fn for_meeting(
        frames_dir: Utf8PathBuf,
        start_epoch_ms: i64,
        interval_ms: u32,
        threshold: f64,
        own_bundle_id: &str,
    ) -> Self {
        Self {
            output_dir: frames_dir,
            start_epoch_ms,
            interval_ms,
            settle_ms: interval_ms.min(1_500),
            heartbeat_ms: crate::constants::FRAMES_HEARTBEAT_MS,
            threshold,
            max_long_edge: crate::constants::FRAMES_MAX_LONG_EDGE,
            bundle_ids: vec!["com.microsoft.teams2".into(), "com.microsoft.teams".into()],
            exclude_bundle_ids: vec![own_bundle_id.to_owned()],
        }
    }
}

/// One stderr NDJSON line of the keyframes helper.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FramesEvent {
    /// Capture loop running.
    Ready {
        /// Echo of `--output-dir`.
        #[serde(rename = "outputDir")]
        output_dir: String,
    },
    /// Ack of a `presenting` command.
    PresentingMode {
        /// auto | on | off
        mode: String,
    },
    /// A JPEG was written.
    Frame {
        /// Absolute path of the JPEG.
        path: String,
        /// Meeting offset (from `--start-epoch-ms`).
        #[serde(rename = "offsetMs")]
        offset_ms: u64,
        /// teams_window | display
        source: String,
        /// first | source_switch | manual | change | heartbeat
        reason: String,
        /// Change score that triggered the frame.
        #[serde(rename = "changeScore", default)]
        change_score: Option<f64>,
        /// Pixel width.
        width: u32,
        /// Pixel height.
        height: u32,
    },
    /// De-duplicated by code.
    Error {
        /// permission_denied | capture_failed | write_failed | start_failed | unsupported_os
        code: String,
        /// Human-readable.
        #[serde(default)]
        message: Option<String>,
    },
    /// Forward compatibility.
    #[serde(other)]
    Unknown,
}

impl SidecarProtocol for ScreenFramesProtocol {
    const NAME: &'static str = SIDECAR_SCREEN_KEYFRAMES;
    type Event = FramesEvent;

    /// Exactly the argv of BACKEND-SPEC 6.2.
    fn argv(&self) -> Vec<std::ffi::OsString> {
        let mut v: Vec<std::ffi::OsString> = vec![
            "--output-dir".into(),
            self.output_dir.as_str().into(),
            "--start-epoch-ms".into(),
            self.start_epoch_ms.to_string().into(),
            "--interval-ms".into(),
            self.interval_ms.to_string().into(),
            "--settle-ms".into(),
            self.settle_ms.to_string().into(),
            "--heartbeat-ms".into(),
            self.heartbeat_ms.to_string().into(),
            "--threshold".into(),
            format!("{}", self.threshold).into(),
            "--max-long-edge".into(),
            self.max_long_edge.to_string().into(),
        ];
        if !self.bundle_ids.is_empty() {
            v.push("--bundle-id".into());
            v.push(self.bundle_ids.join(",").into());
        }
        if !self.exclude_bundle_ids.is_empty() {
            v.push("--exclude-bundle-id".into());
            v.push(self.exclude_bundle_ids.join(",").into());
        }
        v
    }
    fn stdin(&self) -> StdinMode {
        StdinMode::Piped
    }
    fn stdout(&self) -> StdoutMode {
        StdoutMode::Null
    }
    fn parse_stderr(&mut self, line: &str) -> Option<FramesEvent> {
        parse_json_line(line, Self::NAME)
    }
    /// Ready -> Ready; Error{start_failed|unsupported_os} -> Fatal; Error{permission_denied} -> Neutral.
    fn readiness(&self, ev: &FramesEvent) -> Readiness {
        match ev {
            FramesEvent::Ready { .. } => Readiness::Ready,
            FramesEvent::Error { code, .. }
                if code == "start_failed" || code == "unsupported_os" =>
            {
                Readiness::Fatal(code.clone())
            }
            _ => Readiness::Neutral,
        }
    }
    fn ready_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(crate::constants::FRAMES_READY_TIMEOUT_MS)
    }
    /// { max_restarts: 3, window: 30 s, backoff: [0, 2 s, 5 s], restart_on_fatal_ready: false }
    fn restart(&self) -> RestartPolicy {
        RestartPolicy {
            max_restarts: FRAMES_MAX_RESTARTS,
            window: std::time::Duration::from_millis(FRAMES_RESTART_WINDOW_MS),
            backoff: &FRAMES_BACKOFF,
            restart_on_fatal_ready: false,
        }
    }
    fn stop(&self) -> StopStrategy {
        StopStrategy::CloseStdin {
            grace: std::time::Duration::from_millis(crate::constants::FRAMES_STOP_GRACE_MS),
        }
    }
}

/// Where the helper writes the frame for `offset_ms` (`frame-%09d.jpg`, `mt_core::store::layout`).
pub fn frame_path(output_dir: &Utf8Path, offset_ms: u64) -> Utf8PathBuf {
    output_dir.join(mt_core::store::layout::frame_file_name(offset_ms))
}

/// What the helper captures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentingMode {
    /// Whole display (local screen share).
    On,
    /// The Teams call window.
    Off,
    /// Let the helper decide (UNVERIFIED).
    Auto,
}

impl PresentingMode {
    /// The stdin command for this mode.
    pub fn command(self) -> &'static str {
        match self {
            PresentingMode::On => "presenting on",
            PresentingMode::Off => "presenting off",
            PresentingMode::Auto => "presenting auto",
        }
    }
}

/// Owns the keyframes supervisor for one meeting.
pub struct ScreenFramesClient {
    supervisor: Supervisor<ScreenFramesProtocol>,
}

impl ScreenFramesClient {
    /// Spawns the helper (within a Tokio runtime). The raw supervisor events are returned: `GaveUp` after the 4th
    /// failure in 30 s means snapshots are off for the rest of the meeting.
    pub fn start(
        paths: SidecarPaths,
        p: ScreenFramesProtocol,
    ) -> (Self, mpsc::Receiver<SupervisorEvent<FramesEvent>>) {
        let (supervisor, rx) = Supervisor::spawn(paths, p);
        (Self { supervisor }, rx)
    }

    /// Writes "presenting on|off|auto".
    pub async fn set_presenting(&self, mode: PresentingMode) -> Result<()> {
        self.supervisor.write_stdin(mode.command()).await
    }

    /// Writes "snapshot".
    pub async fn snapshot_now(&self) -> Result<()> {
        self.supervisor.write_stdin("snapshot").await
    }

    /// Closes stdin (the helper flushes its last frame and exits 0), SIGTERM after 3 s, SIGKILL after 6 s.
    pub async fn stop(self) -> Result<()> {
        let summary = self.supervisor.stop().await?;
        tracing::debug!(?summary, "screen keyframes stopped");
        Ok(())
    }

    /// Resolves once the helper reported `ready`.
    pub async fn wait_ready(&self) -> Result<u32> {
        self.supervisor.wait_ready().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proto() -> ScreenFramesProtocol {
        ScreenFramesProtocol::for_meeting(
            "/m/2026-10-31T14-02-11Z-k7m2qz/frames".into(),
            1_730_383_331_000,
            5_000,
            0.1,
            "com.mihirshilpi.meetingstracker",
        )
    }

    #[test]
    fn argv_matches_spec_table() {
        let argv: Vec<String> = proto()
            .argv()
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            argv,
            [
                "--output-dir",
                "/m/2026-10-31T14-02-11Z-k7m2qz/frames",
                "--start-epoch-ms",
                "1730383331000",
                "--interval-ms",
                "5000",
                "--settle-ms",
                "1500",
                "--heartbeat-ms",
                "300000",
                "--threshold",
                "0.1",
                "--max-long-edge",
                "1920",
                "--bundle-id",
                "com.microsoft.teams2,com.microsoft.teams",
                "--exclude-bundle-id",
                "com.mihirshilpi.meetingstracker",
            ]
        );
        assert_eq!(
            ScreenFramesProtocol::for_meeting("/x".into(), 0, 1_000, 0.2, "a").settle_ms,
            1_000
        );
    }

    #[test]
    fn parses_every_event() {
        let mut p = proto();
        let ready = p
            .parse_stderr(r#"{"type":"ready","outputDir":"/m/frames"}"#)
            .expect("ready");
        assert_eq!(p.readiness(&ready), Readiness::Ready);
        let frame = p
            .parse_stderr(r#"{"type":"frame","path":"/m/frames/frame-000061230.jpg","offsetMs":61230,"source":"teams_window","reason":"change","changeScore":0.42,"width":1440,"height":900}"#)
            .expect("frame");
        match frame {
            FramesEvent::Frame {
                offset_ms,
                ref path,
                width,
                change_score,
                ..
            } => {
                assert_eq!(offset_ms, 61_230);
                assert_eq!(width, 1440);
                assert_eq!(change_score, Some(0.42));
                assert_eq!(
                    Utf8PathBuf::from(path.as_str()),
                    frame_path("/m/frames".into(), offset_ms)
                );
            }
            other => panic!("{other:?}"),
        }
        let first = p
            .parse_stderr(r#"{"type":"frame","path":"/f/frame-000000000.jpg","offsetMs":0,"source":"display","reason":"first","width":10,"height":10}"#)
            .expect("frame without changeScore");
        assert!(matches!(
            first,
            FramesEvent::Frame {
                change_score: None,
                ..
            }
        ));
        let pm = p
            .parse_stderr(r#"{"type":"presenting_mode","mode":"on"}"#)
            .expect("ack");
        assert!(matches!(pm, FramesEvent::PresentingMode { ref mode } if mode == "on"));
        let denied = p
            .parse_stderr(r#"{"type":"error","code":"permission_denied","message":"no"}"#)
            .expect("error");
        assert_eq!(p.readiness(&denied), Readiness::Neutral);
        for code in ["start_failed", "unsupported_os"] {
            let e = p
                .parse_stderr(&format!(r#"{{"type":"error","code":"{code}"}}"#))
                .expect("error");
            assert_eq!(p.readiness(&e), Readiness::Fatal(code.into()));
        }
        assert!(matches!(
            p.parse_stderr(r#"{"type":"stats","n":1}"#),
            Some(FramesEvent::Unknown)
        ));
        assert!(p.parse_stderr("plain text").is_none());
    }

    #[test]
    fn presenting_commands() {
        assert_eq!(PresentingMode::On.command(), "presenting on");
        assert_eq!(PresentingMode::Off.command(), "presenting off");
        assert_eq!(PresentingMode::Auto.command(), "presenting auto");
    }

    #[test]
    fn offset_to_file_name() {
        assert_eq!(
            frame_path("/a".into(), 61_230).as_str(),
            "/a/frame-000061230.jpg"
        );
    }

    #[test]
    fn restart_policy() {
        let r = proto().restart();
        assert_eq!(r.max_restarts, 3);
        assert_eq!(r.window, std::time::Duration::from_secs(30));
        assert!(matches!(proto().stop(), StopStrategy::CloseStdin { .. }));
    }
}
