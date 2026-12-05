//! Application, sidecar and model paths (BACKEND-SPEC 1.1.4, resolution order in 6.1).

use std::io;

use camino::{Utf8Path, Utf8PathBuf};

use crate::ids::MeetingId;
use crate::store::atomic::{available_space, io_err};
use crate::store::layout;
use crate::{Error, Result};

/// Application folder name under the platform data/log dirs.
pub const APP_DIR_NAME: &str = "MeetingsTracker";
/// Overrides `support_dir` (tests, CI, the fixture root).
pub const ENV_SUPPORT_DIR: &str = "MT_SUPPORT_DIR";
/// Overrides the sidecar directory (tests and CI point it at `target/debug`).
pub const ENV_SIDECAR_DIR: &str = "MT_SIDECAR_DIR";
/// Suffix of dev-layout sidecar binaries on Apple silicon.
pub const DARWIN_ARM64_SUFFIX: &str = "-aarch64-apple-darwin";
/// Dev sidecar directory relative to the repository root.
pub const DEV_BINARIES_REL: &str = "apps/desktop/binaries";
/// How many parent directories `SidecarPaths::discover` walks up looking for the workspace root.
const REPO_SEARCH_DEPTH: usize = 6;

/// `host_suffix` for this build: the Tauri target-triple suffix on macOS arm64, empty elsewhere.
pub const fn host_suffix() -> &'static str {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        DARWIN_ARM64_SUFFIX
    } else {
        ""
    }
}

fn utf8(p: std::path::PathBuf) -> Result<Utf8PathBuf> {
    Utf8PathBuf::from_path_buf(p)
        .map_err(|p| Error::Settings(format!("path is not valid UTF-8: {}", p.display())))
}

/// Every directory and file location the app uses (BACKEND-SPEC 1.1.4).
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
    ///
    /// With `MT_SUPPORT_DIR` set, logs go to `<support_dir>/logs` so a test never writes outside its temp dir.
    // Revision R4: 1.1.4 does not say where logs go under MT_SUPPORT_DIR; `<support_dir>/logs` keeps tests hermetic.
    pub fn discover() -> Result<Self> {
        if let Some(dir) = std::env::var_os(ENV_SUPPORT_DIR).filter(|v| !v.is_empty()) {
            let support = utf8(std::path::PathBuf::from(dir))?;
            let logs = support.join("logs");
            return Ok(Self::from_dirs(support, logs));
        }
        let base = directories::BaseDirs::new()
            .ok_or_else(|| Error::Settings("cannot determine the home directory".into()))?;
        let support = utf8(base.data_dir().to_path_buf())?.join(APP_DIR_NAME);
        let logs = if cfg!(target_os = "macos") {
            utf8(base.home_dir().to_path_buf())?
                .join("Library")
                .join("Logs")
                .join(APP_DIR_NAME)
        } else {
            match base.state_dir() {
                Some(state) => utf8(state.to_path_buf())?.join(APP_DIR_NAME).join("logs"),
                None => support.join("logs"),
            }
        };
        Ok(Self::from_dirs(support, logs))
    }

    /// Paths rooted at an explicit support dir and logs dir; storage root = support dir.
    pub fn from_dirs(support_dir: Utf8PathBuf, logs_dir: Utf8PathBuf) -> Self {
        let storage_root = support_dir.clone();
        Self {
            meetings_dir: storage_root.join(layout::MEETINGS_DIR),
            db_path: storage_root.join(layout::DB_FILE),
            models_dir: support_dir.join(layout::MODELS_DIR),
            settings_path: support_dir.join(layout::SETTINGS_JSON),
            ui_state_path: support_dir.join(layout::UI_STATE_JSON),
            state_dir: support_dir.join(layout::STATE_DIR),
            tmp_dir: support_dir.join(layout::TMP_DIR),
            logs_dir,
            storage_root,
            support_dir,
        }
    }

    /// Paths for a self-contained root (tests, fixtures): support = storage = `root`, logs = `root/logs`.
    pub fn for_root(root: &Utf8Path) -> Self {
        Self::from_dirs(root.to_owned(), root.join("logs"))
    }

    /// Re-points `storage_root`, `meetings_dir` and `db_path`. An empty root keeps the current one.
    pub fn with_storage_root(mut self, root: Utf8PathBuf) -> Self {
        if root.as_str().trim().is_empty() {
            return self;
        }
        self.meetings_dir = root.join(layout::MEETINGS_DIR);
        self.db_path = root.join(layout::DB_FILE);
        self.storage_root = root;
        self
    }

    /// create_dir_all for every dir, 0o700.
    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            &self.support_dir,
            &self.storage_root,
            &self.meetings_dir,
            &self.models_dir,
            &self.state_dir,
            &self.logs_dir,
            &self.tmp_dir,
        ] {
            create_private_dir_all(dir)?;
        }
        Ok(())
    }

    /// `<support_dir>/models` as a [`ModelPaths`].
    pub fn model_paths(&self) -> ModelPaths {
        ModelPaths {
            root: self.models_dir.clone(),
        }
    }

    /// `meetings_dir/<id>`.
    pub fn meeting_dir(&self, id: &MeetingId) -> Utf8PathBuf {
        self.meetings_dir.join(id.as_str())
    }

    /// `fs2::available_space(storage_root)` (on the nearest existing ancestor when the root does not exist yet).
    pub fn free_bytes(&self) -> Result<u64> {
        available_space(&self.storage_root)
    }
}

/// `create_dir_all` with mode 0o700 for every directory it creates (existing directories keep their mode).
pub(crate) fn create_private_dir_all(dir: &Utf8Path) -> Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir).map_err(|e| io_err(dir, e))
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
    ///
    /// `exe_dir` counts as the bundled layout when it contains at least one known sidecar. The dev path is
    /// `<repo>/apps/desktop/binaries`, where `<repo>` is the first ancestor of `exe_dir` (up to 6 levels) holding a
    /// `Cargo.toml` with `[workspace]`, else the compile-time workspace. Falls back to `exe_dir`.
    pub fn discover(exe_dir: &Utf8Path) -> Self {
        let env_dir = std::env::var(ENV_SIDECAR_DIR)
            .ok()
            .filter(|v| !v.trim().is_empty());
        Self::discover_with(exe_dir, env_dir.as_deref())
    }

    /// [`SidecarPaths::discover`] with the environment override passed explicitly (testable without env mutation).
    pub fn discover_with(exe_dir: &Utf8Path, env_dir: Option<&str>) -> Self {
        let suffix = host_suffix();
        let make = |dir: Utf8PathBuf, how: &str| {
            tracing::info!(dir = %dir, how, "sidecar directory");
            Self {
                dir,
                host_suffix: suffix,
            }
        };
        if let Some(dir) = env_dir {
            return make(Utf8PathBuf::from(dir), ENV_SIDECAR_DIR);
        }
        let has_sidecar = |dir: &Utf8Path| {
            ALL_SIDECARS
                .iter()
                .any(|n| dir.join(n).is_file() || dir.join(format!("{n}{suffix}")).is_file())
        };
        if has_sidecar(exe_dir) {
            return make(exe_dir.to_owned(), "bundled");
        }
        let mut probe = Some(exe_dir);
        for _ in 0..=REPO_SEARCH_DEPTH {
            let Some(dir) = probe else { break };
            if is_workspace_root(dir) {
                return make(dir.join(DEV_BINARIES_REL), "repo");
            }
            probe = dir.parent();
        }
        if let Some(manifest) = option_env!("CARGO_MANIFEST_DIR") {
            let dev = Utf8Path::new(manifest).join("../..").join(DEV_BINARIES_REL);
            if dev.is_dir() {
                return make(dev, "compile-time repo");
            }
        }
        make(exe_dir.to_owned(), "fallback")
    }

    /// Tries `<dir>/<name>` then `<dir>/<name><suffix>`; checks the executable bit; sets 0o755 if missing and writable.
    ///
    /// On macOS arm64 the Mach-O header must be arm64 (or a fat binary with an arm64 slice; `#!` scripts pass); a mismatch is
    /// `Error::Settings("sidecar <name> is not arm64")`. A name with a path separator is refused.
    pub fn resolve(&self, name: &str) -> Result<Utf8PathBuf> {
        if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
            return Err(Error::Settings(format!("invalid sidecar name {name:?}")));
        }
        let mut candidates = vec![self.dir.join(name)];
        if !self.host_suffix.is_empty() {
            candidates.push(self.dir.join(format!("{name}{}", self.host_suffix)));
        }
        let Some(path) = candidates.into_iter().find(|p| p.is_file()) else {
            return Err(io_err(
                &self.dir.join(name),
                io::Error::new(io::ErrorKind::NotFound, format!("sidecar {name} not found")),
            ));
        };
        ensure_executable(&path)?;
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            let mut head = [0u8; 4096];
            let n = std::fs::File::open(&path)
                .and_then(|mut f| io::Read::read(&mut f, &mut head))
                .map_err(|e| io_err(&path, e))?;
            // `#!` scripts (test fakes, wrappers) run under their interpreter; only Mach-O needs the arch check.
            if !head[..n].starts_with(b"#!") && !macho_has_arm64(&head[..n]) {
                return Err(Error::Settings(format!("sidecar {name} is not arm64")));
            }
        }
        Ok(path)
    }

    /// Resolves every `SIDECAR_*` once at launch; one `(name, Option<path>)` per sidecar for the startup log line.
    pub fn resolve_all(&self) -> Vec<(&'static str, Option<Utf8PathBuf>)> {
        ALL_SIDECARS
            .iter()
            .map(|name| match self.resolve(name) {
                Ok(p) => {
                    tracing::info!(sidecar = name, path = %p, "sidecar found");
                    (*name, Some(p))
                }
                Err(e) => {
                    tracing::warn!(sidecar = name, error = %e, "sidecar missing");
                    (*name, None)
                }
            })
            .collect()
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
/// Reads the text off snapshots (Apple Vision).
pub const SIDECAR_FRAME_OCR: &str = "macos-frame-ocr";
/// One-shot EventKit reader (calendar linking).
pub const SIDECAR_CALENDAR_EVENTS: &str = "macos-calendar-events";
pub const SIDECAR_SHERPA_ONLINE_WS: &str = "sherpa-onnx-online-ws";
pub const SIDECAR_SHERPA_OFFLINE_WS: &str = "sherpa-onnx-ws";
pub const SIDECAR_SHERPA_DIARIZE: &str = "sherpa-onnx-diarize";
pub const BIN_MEETINGS_MCP: &str = "meetings-mcp";

pub const ALL_SIDECARS: [&str; 9] = [
    SIDECAR_AUDIO_TAP,
    SIDECAR_MIC_LISTENER,
    SIDECAR_SCREEN_KEYFRAMES,
    SIDECAR_MEETING_OBSERVER,
    SIDECAR_FRAME_OCR,
    SIDECAR_CALENDAR_EVENTS,
    SIDECAR_SHERPA_ONLINE_WS,
    SIDECAR_SHERPA_OFFLINE_WS,
    SIDECAR_SHERPA_DIARIZE,
];

/// True when `dir/Cargo.toml` declares a `[workspace]`.
fn is_workspace_root(dir: &Utf8Path) -> bool {
    std::fs::read_to_string(dir.join("Cargo.toml"))
        .map(|s| s.lines().any(|l| l.trim() == "[workspace]"))
        .unwrap_or(false)
}

/// Requires the owner execute bit; adds 0o755 when it is missing and the file can be changed.
fn ensure_executable(path: &Utf8Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(path).map_err(|e| io_err(path, e))?;
        if meta.permissions().mode() & 0o100 == 0 {
            tracing::warn!(%path, "sidecar not executable; setting 0o755");
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| io_err(path, e))?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Mach-O magic of a 64-bit little-endian image (`MH_MAGIC_64` as read from disk).
const MH_MAGIC_64: u32 = 0xfeed_facf;
/// `CPU_TYPE_ARM64`.
const CPU_TYPE_ARM64: u32 = 0x0100_000c;
/// `FAT_MAGIC` / `FAT_MAGIC_64` (big-endian on disk).
const FAT_MAGIC: u32 = 0xcafe_babe;
const FAT_MAGIC_64: u32 = 0xcafe_babf;

/// True for a thin arm64 Mach-O or a fat binary with an arm64 slice (BACKEND-SPEC 6.1).
pub fn macho_has_arm64(head: &[u8]) -> bool {
    let u32_le = |o: usize| {
        head.get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let u32_be = |o: usize| {
        head.get(o..o + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    if u32_le(0) == Some(MH_MAGIC_64) {
        return u32_le(4) == Some(CPU_TYPE_ARM64);
    }
    let arch_size = match u32_be(0) {
        Some(FAT_MAGIC) => 20,
        Some(FAT_MAGIC_64) => 32,
        _ => return false,
    };
    let n = u32_be(4).unwrap_or(0).min(64) as usize;
    (0..n).any(|i| u32_be(8 + i * arch_size) == Some(CPU_TYPE_ARM64))
}

/// Locations of the speech and diarization models under `support_dir/models` (BACKEND-SPEC 6.4).
#[derive(Clone, Debug)]
pub struct ModelPaths {
    pub root: Utf8PathBuf,
}

/// Orukeet model directory name under `models/`.
pub const ORUKEET_DIR: &str = "orukeet-v0.1.0";
/// The four Orukeet files, in `orukeet_files` order.
pub const ORUKEET_FILES: [&str; 4] = [
    "encoder.int8.onnx",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "tokens.txt",
];
/// Diarization model directory name under `models/`.
pub const DIARIZATION_DIR: &str = "diarization";
/// pyannote segmentation model, relative to the diarization dir.
pub const PYANNOTE_REL: &str = "sherpa-onnx-pyannote-segmentation-3-0/model.onnx";
/// 3D-Speaker CAM++ embedding model, relative to the diarization dir.
pub const CAMPPLUS_REL: &str = "3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx";
/// Silero VAD, relative to the diarization dir (not used in v1).
pub const SILERO_REL: &str = "silero_vad.onnx";
/// OpenWhispr's Orukeet cache, relative to the home dir.
pub const OPENWHISPR_ORUKEET_REL: &str = ".cache/openwhispr/parakeet-models/orukeet-v0.1.0";
/// OpenWhispr's diarization cache, relative to the home dir.
pub const OPENWHISPR_DIARIZATION_REL: &str = ".cache/openwhispr/diarization-models";
/// Diarization models shipped inside an installed OpenWhispr.app.
pub const OPENWHISPR_APP_DIARIZATION: &str =
    "/Applications/OpenWhispr.app/Contents/Resources/bin/diarization-models";

/// Size of a non-empty regular file (symlinks followed), else `None`.
fn nonempty_len(p: &Utf8Path) -> Option<u64> {
    std::fs::metadata(p)
        .ok()
        .filter(|m| m.is_file() && m.len() > 0)
        .map(|m| m.len())
}

/// Total size of `files` when every one exists and is non-empty.
fn all_nonempty(files: &[Utf8PathBuf]) -> Option<u64> {
    files.iter().map(|f| nonempty_len(f)).sum()
}

impl ModelPaths {
    /// root/orukeet-v0.1.0
    pub fn orukeet_dir(&self) -> Utf8PathBuf {
        self.root.join(ORUKEET_DIR)
    }

    /// encoder.int8.onnx, decoder.int8.onnx, joiner.int8.onnx, tokens.txt
    pub fn orukeet_files(&self) -> [Utf8PathBuf; 4] {
        Self::orukeet_files_in(&self.orukeet_dir())
    }

    /// The four Orukeet files inside an arbitrary directory (an external candidate).
    pub fn orukeet_files_in(dir: &Utf8Path) -> [Utf8PathBuf; 4] {
        ORUKEET_FILES.map(|f| dir.join(f))
    }

    /// All four exist and are non-empty (follows symlinks).
    pub fn orukeet_installed(&self) -> bool {
        all_nonempty(&self.orukeet_files()).is_some()
    }

    /// root/diarization/sherpa-onnx-pyannote-segmentation-3-0/model.onnx
    pub fn pyannote(&self) -> Utf8PathBuf {
        self.root.join(DIARIZATION_DIR).join(PYANNOTE_REL)
    }

    /// root/diarization/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx
    pub fn campplus(&self) -> Utf8PathBuf {
        self.root.join(DIARIZATION_DIR).join(CAMPPLUS_REL)
    }

    /// root/diarization/silero_vad.onnx
    pub fn silero(&self) -> Utf8PathBuf {
        self.root.join(DIARIZATION_DIR).join(SILERO_REL)
    }

    /// pyannote && campplus
    pub fn speaker_models_installed(&self) -> bool {
        all_nonempty(&[self.pyannote(), self.campplus()]).is_some()
    }

    /// OpenWhispr locations to offer on first run (BACKEND-SPEC 6.4). Returns None if neither exists.
    ///
    /// Orukeet: `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/`. Diarization: `~/.cache/openwhispr/
    /// diarization-models/`, then the installed OpenWhispr.app. A directory counts only when every required file
    /// exists and is non-empty. `total_bytes` sums the required files (plus silero when present).
    // Revision R4: `$MT_MODELS_FROM` and the dev-checkout path of 6.4 belong to `ModelManager::discover_external` (WP3),
    // which can call `find_external_in` with its own candidate list.
    pub fn find_external(home: &Utf8Path) -> Option<ExternalModelSet> {
        Self::find_external_in(
            &[home.join(OPENWHISPR_ORUKEET_REL)],
            &[
                home.join(OPENWHISPR_DIARIZATION_REL),
                Utf8PathBuf::from(OPENWHISPR_APP_DIARIZATION),
            ],
        )
    }

    /// First valid Orukeet dir and first valid diarization dir from explicit candidate lists.
    pub fn find_external_in(
        orukeet_candidates: &[Utf8PathBuf],
        diarization_candidates: &[Utf8PathBuf],
    ) -> Option<ExternalModelSet> {
        let orukeet = orukeet_candidates
            .iter()
            .find_map(|d| all_nonempty(&Self::orukeet_files_in(d)).map(|bytes| (d.clone(), bytes)));
        let diarization = diarization_candidates.iter().find_map(|d| {
            all_nonempty(&[d.join(PYANNOTE_REL), d.join(CAMPPLUS_REL)]).map(|bytes| {
                let silero = nonempty_len(&d.join(SILERO_REL)).unwrap_or(0);
                (d.clone(), bytes + silero)
            })
        });
        if orukeet.is_none() && diarization.is_none() {
            return None;
        }
        let total_bytes =
            orukeet.as_ref().map_or(0, |o| o.1) + diarization.as_ref().map_or(0, |d| d.1);
        Some(ExternalModelSet {
            orukeet_dir: orukeet.map(|o| o.0),
            diarization_dir: diarization.map(|d| d.0),
            total_bytes,
        })
    }
}

/// Model sets found outside the app (OpenWhispr caches), offered for linking or copying.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalModelSet {
    pub orukeet_dir: Option<Utf8PathBuf>,
    pub diarization_dir: Option<Utf8PathBuf>,
    pub total_bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> (tempfile::TempDir, Utf8PathBuf) {
        let d = tempfile::tempdir().expect("tempdir");
        let p = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        (d, p)
    }

    #[test]
    fn app_paths_layout_and_storage_root() {
        let (_d, root) = tmp();
        let p = AppPaths::for_root(&root);
        assert_eq!(p.meetings_dir, root.join("meetings"));
        assert_eq!(p.db_path, root.join("meetings.sqlite"));
        assert_eq!(p.settings_path, root.join("settings.json"));
        let other = root.join("elsewhere");
        let p2 = p.clone().with_storage_root(other.clone());
        assert_eq!(p2.meetings_dir, other.join("meetings"));
        assert_eq!(p2.db_path, other.join("meetings.sqlite"));
        assert_eq!(p2.settings_path, p.settings_path);
        p2.ensure_dirs().expect("ensure");
        for d in [
            &p2.meetings_dir,
            &p2.state_dir,
            &p2.tmp_dir,
            &p2.logs_dir,
            &p2.models_dir,
        ] {
            assert!(d.is_dir(), "{d}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p2.state_dir)
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        assert!(p2.free_bytes().expect("free") > 0);
        let id = MeetingId::parse("2026-10-31T14-02-11Z-k7m2qz").expect("id");
        assert_eq!(
            p2.meeting_dir(&id),
            other.join("meetings").join(id.as_str())
        );
    }

    #[test]
    fn sidecar_discover_order_and_resolve() {
        let (_d, root) = tmp();
        let env_dir = root.join("env");
        let exe_dir = root.join("repo/target/debug");
        std::fs::create_dir_all(&env_dir).expect("mkdir");
        std::fs::create_dir_all(&exe_dir).expect("mkdir");
        std::fs::create_dir_all(root.join("repo").join(DEV_BINARIES_REL)).expect("mkdir");
        std::fs::write(root.join("repo/Cargo.toml"), "[workspace]\nmembers = []\n").expect("toml");

        // 1. env wins.
        let s = SidecarPaths::discover_with(&exe_dir, Some(env_dir.as_str()));
        assert_eq!(s.dir, env_dir);
        // 3. no sidecars beside the exe: the repo dev path.
        let s = SidecarPaths::discover_with(&exe_dir, None);
        assert_eq!(s.dir, root.join("repo").join(DEV_BINARIES_REL));
        // 2. a sidecar beside the exe: bundled layout.
        let bin = exe_dir.join(SIDECAR_AUDIO_TAP);
        std::fs::write(&bin, b"#!/bin/sh\n").expect("bin");
        let s = SidecarPaths::discover_with(&exe_dir, None);
        assert_eq!(s.dir, exe_dir);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        }
        let s = SidecarPaths {
            dir: exe_dir.clone(),
            host_suffix: "",
        };
        assert_eq!(s.resolve(SIDECAR_AUDIO_TAP).expect("resolve"), bin);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&bin).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        assert!(s.resolve(SIDECAR_MIC_LISTENER).is_err());
        assert!(s.resolve("../etc/passwd").is_err());
        let all = s.resolve_all();
        assert_eq!(all.len(), ALL_SIDECARS.len());
        assert_eq!(all.iter().filter(|(_, p)| p.is_some()).count(), 1);

        // Suffixed dev names resolve too.
        let suffixed = SidecarPaths {
            dir: exe_dir.clone(),
            host_suffix: DARWIN_ARM64_SUFFIX,
        };
        let dev_bin = exe_dir.join(format!("{SIDECAR_MIC_LISTENER}{DARWIN_ARM64_SUFFIX}"));
        std::fs::write(&dev_bin, b"#!/bin/sh\n").expect("bin");
        assert_eq!(
            suffixed.resolve(SIDECAR_MIC_LISTENER).expect("suffixed"),
            dev_bin
        );
    }

    #[test]
    fn macho_detection() {
        let mut thin = vec![0u8; 32];
        thin[0..4].copy_from_slice(&MH_MAGIC_64.to_le_bytes());
        thin[4..8].copy_from_slice(&CPU_TYPE_ARM64.to_le_bytes());
        assert!(macho_has_arm64(&thin));
        thin[4..8].copy_from_slice(&0x0100_0007u32.to_le_bytes()); // x86_64
        assert!(!macho_has_arm64(&thin));
        let mut fat = vec![0u8; 64];
        fat[0..4].copy_from_slice(&FAT_MAGIC.to_be_bytes());
        fat[4..8].copy_from_slice(&2u32.to_be_bytes());
        fat[8..12].copy_from_slice(&0x0100_0007u32.to_be_bytes());
        fat[28..32].copy_from_slice(&CPU_TYPE_ARM64.to_be_bytes());
        assert!(macho_has_arm64(&fat));
        assert!(!macho_has_arm64(b"#!/bin/sh"));
    }

    #[test]
    fn model_paths_and_external_discovery() {
        let (_d, root) = tmp();
        let mp = ModelPaths {
            root: root.join("models"),
        };
        assert!(mp.orukeet_dir().ends_with("orukeet-v0.1.0"));
        assert!(!mp.orukeet_installed());
        assert!(!mp.speaker_models_installed());
        for f in mp.orukeet_files() {
            std::fs::create_dir_all(f.parent().expect("parent")).expect("mkdir");
            std::fs::write(&f, b"data").expect("write");
        }
        assert!(mp.orukeet_installed());
        std::fs::write(&mp.orukeet_files()[3], b"").expect("empty tokens");
        assert!(!mp.orukeet_installed());

        let home = root.join("home");
        assert_eq!(ModelPaths::find_external_in(&[home.join("x")], &[]), None);
        // Only the fake home: a real OpenWhispr.app on the test machine must not leak in.
        let find_in_home = |home: &Utf8Path| {
            ModelPaths::find_external_in(
                &[home.join(OPENWHISPR_ORUKEET_REL)],
                &[home.join(OPENWHISPR_DIARIZATION_REL)],
            )
        };
        let ext = home.join(OPENWHISPR_ORUKEET_REL);
        for f in ModelPaths::orukeet_files_in(&ext) {
            std::fs::create_dir_all(f.parent().expect("parent")).expect("mkdir");
            std::fs::write(&f, b"12345").expect("write");
        }
        let found = find_in_home(&home).expect("found");
        assert_eq!(found.orukeet_dir.as_ref(), Some(&ext));
        assert_eq!(found.total_bytes, 20);
        let diar = home.join(OPENWHISPR_DIARIZATION_REL);
        for rel in [PYANNOTE_REL, CAMPPLUS_REL] {
            let f = diar.join(rel);
            std::fs::create_dir_all(f.parent().expect("parent")).expect("mkdir");
            std::fs::write(&f, b"123").expect("write");
        }
        let found = find_in_home(&home).expect("found");
        assert_eq!(found.diarization_dir.as_ref(), Some(&diar));
        assert_eq!(found.total_bytes, 26);
    }
}
