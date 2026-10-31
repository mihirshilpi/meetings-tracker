//! Application, sidecar and model paths (BACKEND-SPEC 1.1.4, resolution order in 6.1).

use camino::{Utf8Path, Utf8PathBuf};

use crate::Result;
use crate::ids::MeetingId;

#[derive(Clone, Debug)]
pub struct AppPaths {
    /// ~/Library/Application Support/MeetingsTracker (macOS); $XDG_DATA_HOME/MeetingsTracker (Linux). Holds settings, ui-state, models, state/.
    pub support_dir: Utf8PathBuf,
    /// settings.storage_location; defaults to support_dir. Holds meetings/ and meetings.sqlite.
    pub storage_root: Utf8PathBuf,
    /// storage_root/meetings
    pub meetings_dir: Utf8PathBuf,
    /// storage_root/meetings.sqlite
    pub db_path: Utf8PathBuf,
    /// support_dir/models
    pub models_dir: Utf8PathBuf,
    /// support_dir/settings.json
    pub settings_path: Utf8PathBuf,
    /// support_dir/ui-state.json
    pub ui_state_path: Utf8PathBuf,
    /// support_dir/state (active.json, permissions.json, engines.json)
    pub state_dir: Utf8PathBuf,
    /// ~/Library/Logs/MeetingsTracker (macOS); $XDG_STATE_HOME/MeetingsTracker/logs (Linux)
    pub logs_dir: Utf8PathBuf,
    /// support_dir/tmp (diarization wavs, download parts); purged at launch
    pub tmp_dir: Utf8PathBuf,
}

impl AppPaths {
    /// Resolves from the environment. `MT_SUPPORT_DIR` overrides support_dir (tests). storage_location comes from
    /// Settings after load; call `with_storage_root`.
    pub fn discover() -> Result<Self> {
        todo!()
    }

    pub fn with_storage_root(self, root: Utf8PathBuf) -> Self {
        todo!()
    }

    /// create_dir_all for every dir, 0o700.
    pub fn ensure_dirs(&self) -> Result<()> {
        todo!()
    }

    pub fn meeting_dir(&self, id: &MeetingId) -> Utf8PathBuf {
        self.meetings_dir.join(id.as_str())
    }

    /// `fs2::available_space(storage_root)`.
    pub fn free_bytes(&self) -> Result<u64> {
        todo!()
    }
}

/// Sidecar binaries. Resolution order in BACKEND-SPEC 6.1.
#[derive(Clone, Debug)]
pub struct SidecarPaths {
    pub dir: Utf8PathBuf,
    /// "-aarch64-apple-darwin" or "".
    pub host_suffix: &'static str,
}

impl SidecarPaths {
    /// `MT_SIDECAR_DIR` env > exe_dir (bundled) > repo dev path.
    pub fn discover(exe_dir: &Utf8Path) -> Self {
        todo!()
    }

    /// Tries `<dir>/<name>` then `<dir>/<name><suffix>`; checks the executable bit; sets 0o755 if missing and writable.
    pub fn resolve(&self, name: &str) -> Result<Utf8PathBuf> {
        todo!()
    }

    /// Resolves every `SIDECAR_*` once at launch; one `(name, Option<path>)` per sidecar for the startup log line.
    pub fn resolve_all(&self) -> Vec<(&'static str, Option<Utf8PathBuf>)> {
        todo!()
    }

    /// == dir; libonnxruntime.dylib must be here.
    pub fn dylib_dir(&self) -> Utf8PathBuf {
        self.dir.clone()
    }
}

pub const SIDECAR_AUDIO_TAP: &str = "macos-audio-tap";
pub const SIDECAR_MIC_LISTENER: &str = "macos-mic-listener";
pub const SIDECAR_SCREEN_KEYFRAMES: &str = "macos-screen-keyframes";
pub const SIDECAR_MEETING_OBSERVER: &str = "macos-meeting-observer";
pub const SIDECAR_SHERPA_ONLINE_WS: &str = "sherpa-onnx-online-ws";
pub const SIDECAR_SHERPA_OFFLINE_WS: &str = "sherpa-onnx-ws";
pub const SIDECAR_SHERPA_DIARIZE: &str = "sherpa-onnx-diarize";
pub const BIN_MEETINGS_MCP: &str = "meetings-mcp";

pub const ALL_SIDECARS: [&str; 7] = [
    SIDECAR_AUDIO_TAP,
    SIDECAR_MIC_LISTENER,
    SIDECAR_SCREEN_KEYFRAMES,
    SIDECAR_MEETING_OBSERVER,
    SIDECAR_SHERPA_ONLINE_WS,
    SIDECAR_SHERPA_OFFLINE_WS,
    SIDECAR_SHERPA_DIARIZE,
];

#[derive(Clone, Debug)]
pub struct ModelPaths {
    pub root: Utf8PathBuf,
}

impl ModelPaths {
    /// root/orukeet-v0.1.0
    pub fn orukeet_dir(&self) -> Utf8PathBuf {
        todo!()
    }

    /// encoder.int8.onnx, decoder.int8.onnx, joiner.int8.onnx, tokens.txt
    pub fn orukeet_files(&self) -> [Utf8PathBuf; 4] {
        todo!()
    }

    /// All four exist and are non-empty (follows symlinks).
    pub fn orukeet_installed(&self) -> bool {
        todo!()
    }

    /// root/diarization/sherpa-onnx-pyannote-segmentation-3-0/model.onnx
    pub fn pyannote(&self) -> Utf8PathBuf {
        todo!()
    }

    /// root/diarization/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx
    pub fn campplus(&self) -> Utf8PathBuf {
        todo!()
    }

    /// root/diarization/silero_vad.onnx
    pub fn silero(&self) -> Utf8PathBuf {
        todo!()
    }

    /// pyannote && campplus
    pub fn speaker_models_installed(&self) -> bool {
        todo!()
    }

    /// OpenWhispr locations to offer on first run (BACKEND-SPEC 6.4). Returns None if neither exists.
    pub fn find_external(home: &Utf8Path) -> Option<ExternalModelSet> {
        todo!()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalModelSet {
    pub orukeet_dir: Option<Utf8PathBuf>,
    pub diarization_dir: Option<Utf8PathBuf>,
    pub total_bytes: u64,
}
