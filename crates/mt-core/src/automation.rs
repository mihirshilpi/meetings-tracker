//! `automation.json`: the settings of the mark shortcut, auto-export and the meeting-ended hook.
//!
//! Kept apart from `settings.json` so these features can change without touching the frozen `ipc::Settings`
//! contract. Same conventions: unknown fields are ignored, a missing file is the defaults, a patch is
//! all-or-nothing.

use camino::{Utf8Path, Utf8PathBuf};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::autoexport::{DEFAULT_TEMPLATE, ExportConfig, ExportFormat, valid_webhook_url};
use crate::settings::validate_shortcut;
use crate::store::atomic::{atomic_write_json, read_json_opt};
use crate::{Error, Result};

/// Default mark shortcut (the record shortcut's neighbour).
pub const DEFAULT_MARK_SHORTCUT: &str = "Control+Alt+Super+K";

/// The automation settings. Everything is off until a folder, command or address is given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Automation {
    /// Global shortcut that marks the current moment of a recording.
    pub mark_shortcut: String,
    pub auto_export_enabled: bool,
    /// Absolute folder; empty means not chosen yet.
    pub auto_export_dir: String,
    pub auto_export_format: ExportFormat,
    /// File name template (see `autoexport::render_template`).
    pub auto_export_template: String,
    /// Copy snapshot images next to the Markdown file.
    pub auto_export_frames: bool,
    /// Shell command run when a meeting is ready; empty means none.
    pub meeting_ended_command: String,
    /// Address that gets a POST when a meeting is ready; empty means none.
    pub meeting_ended_webhook: String,
}

impl Default for Automation {
    fn default() -> Self {
        Self {
            mark_shortcut: DEFAULT_MARK_SHORTCUT.to_owned(),
            auto_export_enabled: false,
            auto_export_dir: String::new(),
            auto_export_format: ExportFormat::Markdown,
            auto_export_template: DEFAULT_TEMPLATE.to_owned(),
            auto_export_frames: true,
            meeting_ended_command: String::new(),
            meeting_ended_webhook: String::new(),
        }
    }
}

/// Every field name, for change reporting.
pub const FIELD_NAMES: [&str; 8] = [
    "mark_shortcut",
    "auto_export_enabled",
    "auto_export_dir",
    "auto_export_format",
    "auto_export_template",
    "auto_export_frames",
    "meeting_ended_command",
    "meeting_ended_webhook",
];

fn err(msg: impl Into<String>) -> Error {
    Error::Settings(msg.into())
}

impl Automation {
    /// Reads the file. Missing, unreadable or invalid is the defaults (with a warning).
    pub fn load(path: &Utf8Path) -> Self {
        match read_json_opt::<Self>(path) {
            Ok(Some(a)) => match a.validate() {
                Ok(()) => a,
                Err(e) => {
                    tracing::warn!(%path, error = %e, "automation: invalid file; using defaults");
                    Self::default()
                }
            },
            Ok(None) => Self::default(),
            Err(e) => {
                tracing::warn!(%path, error = %e, "automation: unreadable file; using defaults");
                Self::default()
            }
        }
    }

    /// Writes the file.
    pub fn save(&self, path: &Utf8Path) -> Result<()> {
        self.validate()?;
        atomic_write_json(path, self)
    }

    /// The shortcut parses, the folder is absolute (or empty), the template is not empty, the address is http(s)
    /// (or empty), and auto-export is not on without a folder.
    pub fn validate(&self) -> Result<()> {
        validate_shortcut(&self.mark_shortcut)
            .map_err(|e| err(e.to_string().replace("record_shortcut", "mark_shortcut")))?;
        let dir = self.auto_export_dir.trim();
        if !dir.is_empty() && !Utf8Path::new(dir).is_absolute() {
            return Err(err("auto_export_dir must be an absolute path"));
        }
        if self.auto_export_enabled && dir.is_empty() {
            return Err(err("choose a folder before turning auto-export on"));
        }
        if self.auto_export_template.trim().is_empty() {
            return Err(err("auto_export_template must not be empty"));
        }
        let url = self.meeting_ended_webhook.trim();
        if !url.is_empty() && !valid_webhook_url(url) {
            return Err(err(
                "meeting_ended_webhook must be an http or https address",
            ));
        }
        Ok(())
    }

    /// Applies a partial object; returns the changed field names. All-or-nothing; unknown keys are refused.
    pub fn merge_partial(&mut self, patch: serde_json::Value) -> Result<Vec<&'static str>> {
        let serde_json::Value::Object(patch) = patch else {
            return Err(err("automation patch must be a JSON object"));
        };
        let before = serde_json::to_value(&*self).map_err(|e| err(e.to_string()))?;
        let mut obj = before.clone();
        for (k, v) in patch {
            if !FIELD_NAMES.contains(&k.as_str()) {
                return Err(err(format!("unknown automation setting {k:?}")));
            }
            obj[k.as_str()] = v;
        }
        let mut next: Self = serde_json::from_value(obj).map_err(|e| err(e.to_string()))?;
        for s in [
            &mut next.auto_export_dir,
            &mut next.auto_export_template,
            &mut next.meeting_ended_command,
            &mut next.meeting_ended_webhook,
        ] {
            *s = s.trim().to_owned();
        }
        next.validate()?;
        let after = serde_json::to_value(&next).map_err(|e| err(e.to_string()))?;
        let changed = FIELD_NAMES
            .iter()
            .copied()
            .filter(|f| before.get(f) != after.get(f))
            .collect();
        *self = next;
        Ok(changed)
    }

    /// The export configuration, when auto-export is on.
    pub fn export_config(&self) -> Option<ExportConfig> {
        (self.auto_export_enabled && !self.auto_export_dir.is_empty()).then(|| ExportConfig {
            dir: Utf8PathBuf::from(&self.auto_export_dir),
            format: self.auto_export_format,
            template: self.auto_export_template.clone(),
            frames: self.auto_export_frames,
        })
    }

    /// A hook command or address is set.
    pub fn has_hook(&self) -> bool {
        !self.meeting_ended_command.is_empty() || !self.meeting_ended_webhook.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_are_off_and_valid() {
        let a = Automation::default();
        a.validate().unwrap();
        assert!(a.export_config().is_none());
        assert!(!a.has_hook());
    }

    #[test]
    fn patch_is_all_or_nothing() {
        let mut a = Automation::default();
        assert!(
            a.merge_partial(json!({"auto_export_enabled": true}))
                .is_err()
        );
        assert!(a.merge_partial(json!({"nope": 1})).is_err());
        assert!(a.merge_partial(json!({"mark_shortcut": "K"})).is_err());
        assert!(
            a.merge_partial(json!({"meeting_ended_webhook": "ftp://x"}))
                .is_err()
        );
        assert!(
            a.merge_partial(json!({"auto_export_dir": "relative"}))
                .is_err()
        );
        assert_eq!(a, Automation::default());
        let changed = a
            .merge_partial(json!({
                "auto_export_enabled": true,
                "auto_export_dir": " /tmp/vault ",
                "auto_export_format": "both",
                "meeting_ended_command": "  say done ",
            }))
            .unwrap();
        assert_eq!(
            changed,
            [
                "auto_export_enabled",
                "auto_export_dir",
                "auto_export_format",
                "meeting_ended_command"
            ]
        );
        let cfg = a.export_config().unwrap();
        assert_eq!(
            (cfg.dir.as_str(), cfg.format),
            ("/tmp/vault", ExportFormat::Both)
        );
        assert_eq!(a.meeting_ended_command, "say done");
        assert!(a.has_hook());
        assert!(
            a.merge_partial(json!({"auto_export_dir": ""})).is_err(),
            "still enabled"
        );
    }

    #[test]
    fn file_round_trip_and_bad_files() {
        let tmp = tempfile::tempdir().unwrap();
        let path = Utf8Path::from_path(tmp.path())
            .unwrap()
            .join("automation.json");
        assert_eq!(Automation::load(&path), Automation::default());
        let mut a = Automation::default();
        a.merge_partial(json!({"meeting_ended_webhook": "http://127.0.0.1:9000/x"}))
            .unwrap();
        a.save(&path).unwrap();
        assert_eq!(Automation::load(&path), a);
        std::fs::write(&path, r#"{"mark_shortcut":"bogus","future_field":1}"#).unwrap();
        assert_eq!(Automation::load(&path), Automation::default());
        std::fs::write(&path, r#"{"auto_export_template":"{id}","future_field":1}"#).unwrap();
        assert_eq!(Automation::load(&path).auto_export_template, "{id}");
    }
}
