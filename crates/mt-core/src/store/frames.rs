//! `frames/frames.json` and thumbnails (BACKEND-SPEC 1.1.11, 5.3).

use camino::Utf8Path;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::ids::MeetingId;
use crate::ipc;

pub const FRAMES_VERSION: u32 = 2;
/// Hash algorithm name written by the keyframes helper.
pub const HASH_ALG: &str = "thumb64x36-delta24";

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct FrameIndex {
    /// 2
    pub version: u32,
    pub meeting_id: MeetingId,
    pub start_epoch_ms: i64,
    /// "thumb64x36-delta24" (helper)
    pub hash_alg: String,
    pub frames: Vec<FrameEntry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrameEntry {
    pub offset_ms: u64,
    /// basename
    pub file: String,
    /// `"thumbs/<basename>"`
    pub thumb: String,
    pub source: FrameSource,
    pub reason: FrameReason,
    pub change_score: Option<f64>,
    pub width: u32,
    pub height: u32,
    /// From the observer's last known call-window title at capture time (BACKEND-SPEC 2.3).
    pub window_title: Option<String>,
    /// "Microsoft Teams" when source == teams_window
    pub app: Option<String>,
    /// base64 image_hasher 8x8 DCT, computed by mt-core on insert (not used for decisions in v1).
    pub phash: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FrameSource {
    TeamsWindow,
    Display,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FrameReason {
    First,
    SourceSwitch,
    Manual,
    Change,
    Heartbeat,
}

impl FrameIndex {
    pub fn new(meeting_id: MeetingId, start_epoch_ms: i64) -> Self {
        Self {
            version: FRAMES_VERSION,
            meeting_id,
            start_epoch_ms,
            hash_alg: HASH_ALG.to_owned(),
            frames: Vec::new(),
        }
    }

    /// Missing file -> empty index (the `meeting_id` is taken from the folder name).
    pub fn load(meeting_dir: &Utf8Path) -> Result<Self> {
        todo!()
    }

    /// Atomic.
    pub fn save(&self, meeting_dir: &Utf8Path) -> Result<()> {
        todo!()
    }

    /// Insert or replace by offset_ms, keep sorted. Returns the index of the entry.
    pub fn upsert(&mut self, entry: FrameEntry) -> usize {
        todo!()
    }

    /// Latest with offset <= t, else first.
    pub fn frame_at(&self, offset_ms: u64) -> Option<(usize, &FrameEntry)> {
        todo!()
    }

    /// Absolute paths for path/thumb_path; `index` is the position in `frames`.
    pub fn to_ipc(&self, meeting_dir: &Utf8Path) -> Vec<ipc::Frame> {
        todo!()
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

/// Builds the 192x120 letterboxed thumbnail and the phash for a freshly written frame. Blocking; call via
/// `spawn_blocking`. Returns `(thumb relative path, phash base64)`.
pub fn process_new_frame(meeting_dir: &Utf8Path, jpg_abs: &Utf8Path) -> Result<(String, String)> {
    todo!()
}
