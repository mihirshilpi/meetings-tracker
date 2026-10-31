//! `CaptureSession`: wires tap + mic + frames + observer for one meeting (BACKEND-SPEC 1.2.11).

use std::sync::Arc;
use std::time::Instant;

use camino::Utf8PathBuf;
use chrono::{DateTime, Utc};
use mt_core::ids::MeetingId;
use mt_core::ipc::{ProblemCode, Source};
use mt_core::paths::SidecarPaths;
use mt_core::store::meeting_json::StreamsSeen;
use tokio::sync::mpsc;

use crate::Result;
use crate::activity::Activity;
use crate::levels::LevelsMeter;
use crate::mic::MicSource;
use crate::mic_listener::{ExternalMicState, MicListenerShared};
use crate::observer::{ObserverEvent, ObserverShared};
use crate::screen_frames::{FramesEvent, PresentingMode, ScreenFramesProtocol};

pub struct CaptureConfig {
    pub meeting_dir: Utf8PathBuf,
    pub meeting_id: MeetingId,
    pub started_at: DateTime<Utc>,
    pub t0: Instant,
    pub sidecars: SidecarPaths,
    pub snapshots: Option<ScreenFramesProtocol>,
    /// read_speaker_names && accessibility granted
    pub names: bool,
    pub mic: Option<Box<dyn MicSource>>,
    /// screen permission granted
    pub system_audio: bool,
    pub keep_mic_wav: bool,
    pub own_bundle_id: String,
}

#[derive(Debug)]
// Shape fixed by BACKEND-SPEC 2.3 / 1.2.11; events are short-lived, boxing would change the agreed API.
#[allow(clippy::large_enum_variant)]
pub enum CaptureEvent {
    /// Consumed by mt-transcribe (via the Tauri crate), the wav writers and LevelsMeter.
    Pcm {
        source: Source,
        offset_ms: u64,
        samples: Vec<i16>,
    },
    /// Tauri crate converts via `mt_core::store::frames`.
    FrameKept {
        entry_raw: FramesEvent,
    },
    StreamUp(StreamKind),
    StreamDown {
        kind: StreamKind,
        reason: String,
        permanent: bool,
    },
    /// roster / active speaker / windows forwarded
    Observer(ObserverEvent),
    /// From ActivityMonitor at 1 Hz on change.
    Activity(Activity),
    ExternalMic(ExternalMicState),
    Problem(ProblemCode),
    ProblemCleared(ProblemCode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    Mic,
    System,
    Snapshots,
    Names,
}

pub struct CaptureSession {
    levels: Arc<parking_lot::Mutex<LevelsMeter>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureStats {
    pub streams_seen: StreamsSeen,
    pub system_wav_bytes: u64,
    pub mic_wav_bytes: u64,
    pub frames: u32,
}

impl CaptureSession {
    pub async fn start(
        cfg: CaptureConfig,
        shared_mic_listener: Option<Arc<MicListenerShared>>,
        shared_observer: Option<ObserverShared>,
    ) -> Result<(Self, mpsc::Receiver<CaptureEvent>)> {
        todo!()
    }

    pub fn levels(&self) -> Arc<parking_lot::Mutex<LevelsMeter>> {
        self.levels.clone()
    }

    pub async fn set_presenting(&self, mode: PresentingMode) -> Result<()> {
        todo!()
    }

    /// After a permission re-grant: respawn tap / frames without touching the meeting.
    pub async fn resume_stream(&mut self, kind: StreamKind) -> Result<()> {
        todo!()
    }

    /// Stops tap, mic, frames; observer/mic-listener are app-lifetime and shared.
    pub async fn stop(self) -> Result<CaptureStats> {
        todo!()
    }
}
