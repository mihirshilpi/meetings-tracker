//! `Settings` persistence (BACKEND-SPEC 1.1.5). The IPC struct is the on-disk struct; the file adds `schema_version`.

use camino::Utf8Path;
use serde::{Deserialize, Serialize};

pub use crate::ipc::{EngineKind, OnCall, Settings, SnapshotInterval};
use crate::kept_audio::AudioRetention;
use crate::paths::AppPaths;
use crate::store::atomic::{atomic_write_json, io_err};
use crate::{Error, Result};

/// `support_dir/settings.json`: pretty-printed, trailing newline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SettingsFile {
    #[serde(default = "SettingsFile::current_schema_version")]
    pub schema_version: u32,
    #[serde(flatten)]
    pub settings: Settings,
}

impl SettingsFile {
    pub const SCHEMA_VERSION: u32 = 1;

    fn current_schema_version() -> u32 {
        Self::SCHEMA_VERSION
    }
}

/// Every field name of `Settings`, in UI-SPEC 10.4 order; `merge_partial` reports changes with these.
pub const FIELD_NAMES: [&str; 21] = [
    "on_call",
    "record_shortcut",
    "show_menu_bar_timer",
    "launch_at_login",
    "snapshots_enabled",
    "snapshot_interval_s",
    "snapshot_sensitivity",
    "snapshot_drop_repeats",
    "read_speaker_names",
    "diarize",
    "engine",
    "keep_audio",
    "audio_retention",
    "storage_location",
    "onboarding_complete",
    "accessibility_nudge_dismissed",
    "on_call_zoom",
    "on_call_meet",
    "on_call_slack",
    "min_call_seconds",
    "calendar_meetings_only",
];

/// Largest accepted `min_call_seconds`.
pub const MAX_MIN_CALL_SECONDS: u32 = 600;

/// UI-SPEC 10.4 default shortcut.
pub const DEFAULT_RECORD_SHORTCUT: &str = "Control+Alt+Super+R";

/// Modifier names accepted in `record_shortcut` (Tauri global-shortcut syntax, case-insensitive).
const SHORTCUT_MODIFIERS: [&str; 13] = [
    "control",
    "ctrl",
    "alt",
    "option",
    "shift",
    "super",
    "cmd",
    "command",
    "meta",
    "commandorcontrol",
    "commandorctrl",
    "cmdorctrl",
    "cmdorcontrol",
];

/// Named (non-character) keys accepted as the last part of `record_shortcut`.
const SHORTCUT_NAMED_KEYS: [&str; 22] = [
    "space",
    "enter",
    "return",
    "tab",
    "escape",
    "esc",
    "backspace",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
    "arrowup",
    "arrowdown",
    "arrowleft",
    "arrowright",
    "minus",
];

fn settings_err(msg: impl Into<String>) -> Error {
    Error::Settings(msg.into())
}

/// Validates a global shortcut such as `Control+Alt+Super+R`: at least one modifier, exactly one non-modifier key
/// last (a single printable character, `F1`..`F24`, or a named key).
pub fn validate_shortcut(shortcut: &str) -> Result<()> {
    let parts: Vec<&str> = shortcut.split('+').map(str::trim).collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return Err(settings_err(format!(
            "record_shortcut {shortcut:?}: expected Modifier+Key"
        )));
    }
    let (key, mods) = parts
        .split_last()
        .ok_or_else(|| settings_err("empty shortcut"))?;
    for m in mods {
        if !SHORTCUT_MODIFIERS.contains(&m.to_lowercase().as_str()) {
            return Err(settings_err(format!(
                "record_shortcut {shortcut:?}: unknown modifier {m:?}"
            )));
        }
    }
    let k = key.to_lowercase();
    let is_char = key.chars().count() == 1 && key.chars().all(|c| c.is_ascii_graphic());
    let is_fn = k
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    let is_named = SHORTCUT_NAMED_KEYS.contains(&k.as_str())
        || k.strip_prefix("key").is_some_and(|c| c.len() == 1)
        || k.strip_prefix("digit").is_some_and(|c| c.len() == 1);
    if SHORTCUT_MODIFIERS.contains(&k.as_str()) || !(is_char || is_fn || is_named) {
        return Err(settings_err(format!(
            "record_shortcut {shortcut:?}: invalid key {key:?}"
        )));
    }
    Ok(())
}

impl Settings {
    /// UI-SPEC 10.4 defaults. storage_location = paths.support_dir.
    pub fn defaults(paths: &AppPaths) -> Self {
        Self {
            // Teams records by itself out of the box (owner's decision, 2026-12-03); the other apps ask first.
            on_call: OnCall::Always,
            record_shortcut: DEFAULT_RECORD_SHORTCUT.to_owned(),
            show_menu_bar_timer: true,
            launch_at_login: true,
            snapshots_enabled: true,
            snapshot_interval_s: SnapshotInterval::S5,
            snapshot_sensitivity: 3,
            snapshot_drop_repeats: true,
            read_speaker_names: true,
            diarize: true,
            engine: EngineKind::Orukeet,
            keep_audio: AudioRetention::default().keeps_audio(),
            audio_retention: AudioRetention::default(),
            storage_location: paths.support_dir.to_string(),
            onboarding_complete: false,
            accessibility_nudge_dismissed: false,
            on_call_zoom: OnCall::Ask,
            on_call_meet: OnCall::Ask,
            on_call_slack: OnCall::Ask,
            min_call_seconds: crate::ipc::DEFAULT_MIN_CALL_SECONDS,
            calendar_meetings_only: false,
            extra: serde_json::Map::new(),
        }
    }

    /// Unknown fields ignored (kept in `extra`), missing fields defaulted, bad JSON -> backup to
    /// `settings.json.bad-<ts>` and defaults.
    ///
    /// A field with an invalid value (wrong type, out of range) is reset to its default on its own, with a warning;
    /// the rest of the file is kept. A missing file is the defaults. Only a file that is not a JSON object is backed
    /// up. Nothing is written back here; the next `save` persists the repaired settings.
    pub fn load_or_default(paths: &AppPaths) -> Result<Self> {
        let path = &paths.settings_path;
        let defaults = Self::defaults(paths);
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!(%path, "settings: no file, using defaults");
                return Ok(defaults);
            }
            Err(e) => return Err(io_err(path, e)),
        };
        let object = match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(serde_json::Value::Object(map)) => map,
            Ok(_) | Err(_) => {
                let backup = backup_bad_file(path)?;
                tracing::warn!(%path, %backup, "settings: unreadable file backed up; using defaults");
                return Ok(defaults);
            }
        };
        let mut merged = defaults;
        let mut file_version = SettingsFile::SCHEMA_VERSION;
        // A file from before `audio_retention` existed carries only the old on/off switch.
        let legacy_keep_audio = (!object.contains_key("audio_retention")).then(|| {
            object
                .get("keep_audio")
                .and_then(serde_json::Value::as_bool)
        });
        for (k, v) in object {
            if k == "schema_version" {
                file_version = v.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
                continue;
            }
            match merged.with_field(&k, v) {
                Ok(next) => merged = next,
                Err(e) => {
                    tracing::warn!(%path, field = %k, error = %e, "settings: invalid value reset to default")
                }
            }
        }
        if let Some(keep_audio) = legacy_keep_audio {
            merged.audio_retention = AudioRetention::from_legacy_keep_audio(keep_audio);
        }
        merged.keep_audio = merged.audio_retention.keeps_audio();
        if merged.storage_location.trim().is_empty() {
            merged.storage_location = paths.support_dir.to_string();
        }
        if file_version > SettingsFile::SCHEMA_VERSION {
            tracing::warn!(%path, file_version, "settings: file is from a newer version; unknown fields are kept");
        }
        Ok(merged)
    }

    /// `self` with one field replaced by `value`, validated; unknown names go to `extra`.
    fn with_field(&self, name: &str, value: serde_json::Value) -> Result<Self> {
        let mut obj = match serde_json::to_value(self) {
            Ok(serde_json::Value::Object(m)) => m,
            _ => return Err(settings_err("settings did not serialise to an object")),
        };
        obj.insert(name.to_owned(), value);
        let next: Settings = serde_json::from_value(serde_json::Value::Object(obj))
            .map_err(|e| settings_err(format!("{name}: {e}")))?;
        next.validate()?;
        Ok(next)
    }

    /// `atomic_write` of a `SettingsFile`. Invalid settings are refused.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        self.validate()?;
        if let Some(dir) = paths.settings_path.parent() {
            crate::paths::create_private_dir_all(dir)?;
        }
        let file = SettingsFile {
            schema_version: SettingsFile::SCHEMA_VERSION,
            settings: self.clone(),
        };
        atomic_write_json(&paths.settings_path, &file)
    }

    /// Applies `Partial<Settings>`; returns the changed field names.
    ///
    /// All-or-nothing: the patch must be a JSON object of known field names with valid values, otherwise
    /// `Error::Settings` is returned and `self` is unchanged. Unknown keys are refused (the UI never sends them).
    pub fn merge_partial(&mut self, patch: serde_json::Value) -> Result<Vec<&'static str>> {
        let serde_json::Value::Object(patch) = patch else {
            return Err(settings_err("settings patch must be a JSON object"));
        };
        let mut next = self.clone();
        let sets_retention = patch.contains_key("audio_retention");
        let sets_keep_audio = patch.contains_key("keep_audio");
        for (k, v) in patch {
            if !FIELD_NAMES.contains(&k.as_str()) {
                return Err(settings_err(format!("unknown setting {k:?}")));
            }
            next = next.with_field(&k, v)?;
        }
        // `keep_audio` mirrors `audio_retention`. A caller that still sends only the old switch gets the nearest
        // retention: on keeps what was chosen (or everything, coming from off), off is off.
        if !sets_retention
            && sets_keep_audio
            && next.keep_audio != next.audio_retention.keeps_audio()
        {
            next.audio_retention = if next.keep_audio {
                AudioRetention::Forever
            } else {
                AudioRetention::Off
            };
        }
        next.keep_audio = next.audio_retention.keeps_audio();
        if next.storage_location.trim().is_empty() {
            return Err(settings_err("storage_location must not be empty"));
        }
        let before = serde_json::to_value(&*self).map_err(|e| settings_err(e.to_string()))?;
        let after = serde_json::to_value(&next).map_err(|e| settings_err(e.to_string()))?;
        let changed: Vec<&'static str> = FIELD_NAMES
            .iter()
            .copied()
            .filter(|f| before.get(f) != after.get(f))
            .collect();
        *self = next;
        Ok(changed)
    }

    /// snapshot_interval_s in {2,5,10,30}, sensitivity 1..=5, shortcut parses.
    ///
    /// `snapshot_interval_s` is guaranteed by its type. `storage_location` must be an absolute path.
    pub fn validate(&self) -> Result<()> {
        if !(1..=5).contains(&self.snapshot_sensitivity) {
            return Err(settings_err(format!(
                "snapshot_sensitivity must be 1..=5, got {}",
                self.snapshot_sensitivity
            )));
        }
        if self.min_call_seconds > MAX_MIN_CALL_SECONDS {
            return Err(settings_err(format!(
                "min_call_seconds must be 0..={MAX_MIN_CALL_SECONDS}, got {}",
                self.min_call_seconds
            )));
        }
        validate_shortcut(&self.record_shortcut)?;
        if !Utf8Path::new(&self.storage_location).is_absolute() {
            return Err(settings_err(format!(
                "storage_location must be an absolute path, got {:?}",
                self.storage_location
            )));
        }
        Ok(())
    }

    /// What to do when a call of `app` starts. `on_call` is the Microsoft Teams policy (its original meaning);
    /// a manual recording is never "detected", so it maps to `Never`.
    pub fn on_call_for(&self, app: crate::ipc::App) -> OnCall {
        use crate::ipc::App;
        match app {
            App::Teams => self.on_call,
            App::Zoom => self.on_call_zoom,
            App::Meet => self.on_call_meet,
            App::Slack => self.on_call_slack,
            App::Manual => OnCall::Never,
        }
    }

    /// The engine actually used: `whisper` is accepted and stored but resolves to Orukeet in v1 (BACKEND-SPEC 5.5).
    pub fn effective_engine(&self) -> EngineKind {
        if self.engine == EngineKind::Whisper {
            tracing::warn!("settings: engine \"whisper\" is not available in v1; using orukeet");
        }
        EngineKind::Orukeet
    }
}

/// Renames a bad settings/ui-state file to `<name>.bad-<unix_ts>` and returns the backup path.
pub(crate) fn backup_bad_file(path: &Utf8Path) -> Result<camino::Utf8PathBuf> {
    let ts = chrono::Utc::now().timestamp();
    let name = path.file_name().unwrap_or("settings.json");
    let mut backup = path.with_file_name(format!("{name}.bad-{ts}"));
    let mut n = 1;
    while backup.exists() {
        backup = path.with_file_name(format!("{name}.bad-{ts}-{n}"));
        n += 1;
    }
    std::fs::rename(path, &backup).map_err(|e| io_err(path, e))?;
    Ok(backup)
}

/// Sensitivity (1..=5) to the keyframes helper's `--threshold` (fraction of changed thumbnail pixels).
pub fn sensitivity_to_threshold(sensitivity: u8) -> f64 {
    match sensitivity {
        1 => 0.20,
        2 => 0.14,
        4 => 0.07,
        5 => 0.05,
        _ => 0.10,
    }
}

/// `--settle-ms = min(1500, interval_ms)`.
pub fn settle_ms_for(interval: SnapshotInterval) -> u32 {
    interval.as_ms().min(1500)
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;
    use serde_json::json;

    fn paths() -> (tempfile::TempDir, AppPaths) {
        let d = tempfile::tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        (d, AppPaths::for_root(&root))
    }

    #[test]
    fn defaults_equal_ui_spec() {
        let (_d, p) = paths();
        let s = Settings::defaults(&p);
        let v = serde_json::to_value(&s).expect("ser");
        assert_eq!(
            v,
            json!({
                "on_call": "always",
                "record_shortcut": "Control+Alt+Super+R",
                "show_menu_bar_timer": true,
                "launch_at_login": true,
                "snapshots_enabled": true,
                "snapshot_interval_s": 5,
                "snapshot_sensitivity": 3,
                "snapshot_drop_repeats": true,
                "read_speaker_names": true,
                "diarize": true,
                "engine": "orukeet",
                "keep_audio": true,
                "audio_retention": "30d",
                "storage_location": p.support_dir.as_str(),
                "onboarding_complete": false,
                "accessibility_nudge_dismissed": false,
                "on_call_zoom": "ask",
                "on_call_meet": "ask",
                "on_call_slack": "ask",
                "min_call_seconds": 15,
                "calendar_meetings_only": false
            })
        );
        s.validate().expect("defaults are valid");
    }

    #[test]
    fn save_load_round_trip_with_schema_version() {
        let (_d, p) = paths();
        let mut s = Settings::defaults(&p);
        s.keep_audio = true;
        s.save(&p).expect("save");
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&p.settings_path).expect("read"))
                .expect("json");
        assert_eq!(raw["schema_version"], 1);
        assert!(
            std::fs::read_to_string(&p.settings_path)
                .expect("read")
                .ends_with("}\n")
        );
        assert_eq!(Settings::load_or_default(&p).expect("load"), s);
    }

    #[test]
    fn missing_file_is_defaults_and_missing_fields_default() {
        let (_d, p) = paths();
        assert_eq!(
            Settings::load_or_default(&p).expect("load"),
            Settings::defaults(&p)
        );
        std::fs::write(
            &p.settings_path,
            r#"{"schema_version":1,"keep_audio":true,"snapshot_sensitivity":9}"#,
        )
        .expect("write");
        let s = Settings::load_or_default(&p).expect("load");
        assert!(s.keep_audio);
        assert_eq!(s.snapshot_sensitivity, 3, "invalid value reset to default");
        assert_eq!(s.record_shortcut, DEFAULT_RECORD_SHORTCUT);
    }

    #[test]
    fn unknown_fields_preserved() {
        let (_d, p) = paths();
        std::fs::write(
            &p.settings_path,
            r#"{"future_toggle":{"a":1},"diarize":false}"#,
        )
        .expect("write");
        let s = Settings::load_or_default(&p).expect("load");
        assert!(!s.diarize);
        assert_eq!(s.extra["future_toggle"], json!({"a": 1}));
        s.save(&p).expect("save");
        let raw = std::fs::read_to_string(&p.settings_path).expect("read");
        assert!(raw.contains("future_toggle"));
    }

    #[test]
    fn bad_json_is_backed_up() {
        let (_d, p) = paths();
        std::fs::write(&p.settings_path, "{ not json").expect("write");
        let s = Settings::load_or_default(&p).expect("load");
        assert_eq!(s, Settings::defaults(&p));
        assert!(!p.settings_path.exists());
        let backups: Vec<_> = std::fs::read_dir(&p.support_dir)
            .expect("ls")
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("settings.json.bad-")
            })
            .collect();
        assert_eq!(backups.len(), 1);
    }

    #[test]
    fn merge_partial_returns_changed_names() {
        let (_d, p) = paths();
        let mut s = Settings::defaults(&p);
        let changed = s
            .merge_partial(json!({"keep_audio": false, "diarize": true, "snapshot_interval_s": 10}))
            .expect("merge");
        assert_eq!(
            changed,
            vec!["snapshot_interval_s", "keep_audio", "audio_retention"]
        );
        assert_eq!(s.audio_retention, AudioRetention::Off);
        assert_eq!(s.snapshot_interval_s, SnapshotInterval::S10);

        let before = s.clone();
        for bad in [
            json!({"snapshot_interval_s": 7}),
            json!({"snapshot_sensitivity": 0}),
            json!({"record_shortcut": "R"}),
            json!({"record_shortcut": "Control+Banana"}),
            json!({"storage_location": "relative/path"}),
            json!({"nope": 1}),
            json!({"keep_audio": false, "on_call": "sometimes"}),
            json!([1]),
        ] {
            assert!(s.merge_partial(bad.clone()).is_err(), "{bad}");
            assert_eq!(
                s, before,
                "a failed patch leaves settings unchanged ({bad})"
            );
        }
        assert!(s.merge_partial(json!({})).expect("empty").is_empty());
    }

    #[test]
    fn shortcuts() {
        for ok in [
            "Control+Alt+Super+R",
            "CmdOrCtrl+Shift+F12",
            "Alt+Space",
            "Ctrl+1",
            "Super+KeyM",
        ] {
            validate_shortcut(ok).expect(ok);
        }
        for bad in [
            "",
            "R",
            "Control+",
            "Control+Alt",
            "Hyper+R",
            "Control+F25",
            "Control+Enterr",
        ] {
            assert!(validate_shortcut(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn helper_mappings() {
        assert_eq!(sensitivity_to_threshold(1), 0.20);
        assert_eq!(sensitivity_to_threshold(3), 0.10);
        assert_eq!(settle_ms_for(SnapshotInterval::S2), 1500);
        assert_eq!(settle_ms_for(SnapshotInterval::S30), 1500);
        let (_d, p) = paths();
        let mut s = Settings::defaults(&p);
        s.engine = EngineKind::Whisper;
        assert_eq!(s.effective_engine(), EngineKind::Orukeet);
    }

    fn load_json(raw: &str) -> Settings {
        let (_d, p) = paths();
        std::fs::create_dir_all(p.settings_path.parent().expect("dir")).expect("mkdir");
        std::fs::write(&p.settings_path, raw).expect("write");
        Settings::load_or_default(&p).expect("load")
    }

    #[test]
    fn old_keep_audio_switch_becomes_a_retention() {
        // Switched on before retention existed: keep everything.
        let s = load_json(r#"{"schema_version":1,"keep_audio":true}"#);
        assert_eq!(
            (s.audio_retention, s.keep_audio),
            (AudioRetention::Forever, true)
        );
        // Never switched on (the old default): the new default.
        let s = load_json(r#"{"schema_version":1,"keep_audio":false}"#);
        assert_eq!(
            (s.audio_retention, s.keep_audio),
            (AudioRetention::Days30, true)
        );
        let s = load_json(r#"{"schema_version":1}"#);
        assert_eq!(
            (s.audio_retention, s.keep_audio),
            (AudioRetention::Days30, true)
        );
        // Once the new field is in the file it alone decides, whatever the mirror says.
        let s = load_json(r#"{"keep_audio":true,"audio_retention":"off"}"#);
        assert_eq!(
            (s.audio_retention, s.keep_audio),
            (AudioRetention::Off, false)
        );
        let s = load_json(r#"{"keep_audio":false,"audio_retention":"7d"}"#);
        assert_eq!(
            (s.audio_retention, s.keep_audio),
            (AudioRetention::Days7, true)
        );
        // A bad value falls back to the default without losing the rest of the file.
        let s = load_json(r#"{"audio_retention":"2 weeks","diarize":false}"#);
        assert_eq!(
            (s.audio_retention, s.diarize),
            (AudioRetention::Days30, false)
        );
    }

    #[test]
    fn retention_and_the_old_switch_stay_in_step_when_patched() {
        let (_d, p) = paths();
        let mut s = Settings::defaults(&p);
        let changed = s
            .merge_partial(json!({"audio_retention": "off"}))
            .expect("ok");
        assert_eq!(changed, vec!["keep_audio", "audio_retention"]);
        assert!(!s.keep_audio);
        s.merge_partial(json!({"audio_retention": "90d"}))
            .expect("ok");
        assert!(s.keep_audio);
        // The old switch alone still works: on from off keeps everything, on when already on changes nothing.
        s.merge_partial(json!({"keep_audio": true})).expect("ok");
        assert_eq!(s.audio_retention, AudioRetention::Days90);
        s.merge_partial(json!({"keep_audio": false})).expect("ok");
        assert_eq!(s.audio_retention, AudioRetention::Off);
        s.merge_partial(json!({"keep_audio": true})).expect("ok");
        assert_eq!(s.audio_retention, AudioRetention::Forever);
        assert!(s.merge_partial(json!({"audio_retention": "14d"})).is_err());
    }

    #[test]
    fn per_app_policy_and_short_call_defaults() {
        use crate::ipc::App;
        let dir = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
        let paths = AppPaths::for_root(&root);
        let s = Settings::defaults(&paths);
        assert_eq!(s.on_call_for(App::Teams), OnCall::Always);
        for app in [App::Zoom, App::Meet, App::Slack] {
            assert_eq!(s.on_call_for(app), OnCall::Ask, "{app:?}");
        }
        assert_eq!(s.on_call_for(App::Manual), OnCall::Never);
        assert_eq!(s.min_call_seconds, 15);
        assert!(!s.calendar_meetings_only);
    }

    #[test]
    fn a_settings_file_from_before_the_new_fields_keeps_its_policy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf8");
        let paths = AppPaths::for_root(&root);
        paths.ensure_dirs().expect("dirs");
        std::fs::write(
            &paths.settings_path,
            r#"{"schema_version":1,"on_call":"ask","keep_audio":true,"min_call_seconds":9000}"#,
        )
        .expect("write");
        let s = Settings::load_or_default(&paths).expect("load");
        assert_eq!(
            s.on_call,
            OnCall::Ask,
            "an existing choice is not replaced by the new default"
        );
        assert!(s.keep_audio);
        assert_eq!(s.on_call_zoom, OnCall::Ask);
        assert_eq!(
            s.min_call_seconds, 15,
            "an out-of-range value falls back to the default on its own"
        );
        let mut s = s;
        let changed = s
            .merge_partial(serde_json::json!({"on_call_meet": "always", "min_call_seconds": 30}))
            .expect("merge");
        assert_eq!(changed, vec!["on_call_meet", "min_call_seconds"]);
        assert!(
            s.merge_partial(serde_json::json!({"min_call_seconds": 601}))
                .is_err()
        );
    }
}
