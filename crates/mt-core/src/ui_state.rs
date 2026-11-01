//! `ui-state.json` persistence (BACKEND-SPEC 1.1 module list; shape in UI-SPEC 10.2 `get_ui_state`).
//!
//! The file is frontend-owned: the backend only checks that a patch is a JSON object, merges it, caps the size at
//! 64 KiB and writes it atomically (BACKEND-SPEC 5.5).

use crate::Error;
use crate::Result;
pub use crate::ipc::UiState;
use crate::paths::AppPaths;
use crate::settings::backup_bad_file;
use crate::store::atomic::{atomic_write, io_err};

/// Maximum serialised size of `ui-state.json`.
pub const UI_STATE_MAX_BYTES: usize = 64 * 1024;

fn ui_err(msg: impl Into<String>) -> Error {
    Error::Settings(format!("ui-state: {}", msg.into()))
}

impl UiState {
    /// Missing or unreadable file -> `UiState::default()` (a bad file is backed up like settings.json).
    ///
    /// Known fields with a wrong type are reset individually; unknown keys are kept in `extra`.
    pub fn load_or_default(paths: &AppPaths) -> Result<Self> {
        let path = &paths.ui_state_path;
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(io_err(path, e)),
        };
        match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(v @ serde_json::Value::Object(_)) => {
                let mut state = Self::default();
                if let Err(e) = state.merge_partial(v) {
                    tracing::warn!(%path, error = %e, "ui-state: partially invalid; bad fields reset");
                }
                Ok(state)
            }
            _ => {
                let backup = backup_bad_file(path)?;
                tracing::warn!(%path, %backup, "ui-state: unreadable file backed up; using defaults");
                Ok(Self::default())
            }
        }
    }

    /// `atomic_write_json` to `paths.ui_state_path`. Refused above 64 KiB.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(|e| ui_err(e.to_string()))?;
        bytes.push(b'\n');
        if bytes.len() > UI_STATE_MAX_BYTES {
            return Err(ui_err(format!(
                "{} bytes exceeds the {UI_STATE_MAX_BYTES}-byte cap",
                bytes.len()
            )));
        }
        if let Some(dir) = paths.ui_state_path.parent() {
            crate::paths::create_private_dir_all(dir)?;
        }
        atomic_write(&paths.ui_state_path, &bytes)
    }

    /// Applies `Partial<UiState>`; `scroll` entries are merged key by key.
    ///
    /// A `scroll` entry set to `null` removes that key. Unknown keys are stored in `extra` (`null` removes them).
    /// Every valid field is applied; if any field was invalid, `Error::Settings` names the first one after the rest
    /// of the patch has been applied. A non-object patch changes nothing.
    pub fn merge_partial(&mut self, patch: serde_json::Value) -> Result<()> {
        let serde_json::Value::Object(patch) = patch else {
            return Err(ui_err("patch must be a JSON object"));
        };
        let mut first_err: Option<Error> = None;
        let mut note = |e: Error| {
            if first_err.is_none() {
                first_err = Some(e);
            }
        };
        for (k, v) in patch {
            match k.as_str() {
                "sidebar_collapsed" => match serde_json::from_value(v) {
                    Ok(x) => self.sidebar_collapsed = x,
                    Err(e) => note(ui_err(format!("sidebar_collapsed: {e}"))),
                },
                "sidebar_width" => match serde_json::from_value(v) {
                    Ok(x) => self.sidebar_width = x,
                    Err(e) => note(ui_err(format!("sidebar_width: {e}"))),
                },
                "list_width" => match serde_json::from_value(v) {
                    Ok(x) => self.list_width = x,
                    Err(e) => note(ui_err(format!("list_width: {e}"))),
                },
                "scope" => match serde_json::from_value(v) {
                    Ok(x) => self.scope = x,
                    Err(e) => note(ui_err(format!("scope: {e}"))),
                },
                "selected_id" => match serde_json::from_value(v) {
                    Ok(x) => self.selected_id = x,
                    Err(e) => note(ui_err(format!("selected_id: {e}"))),
                },
                "scroll" => match v {
                    serde_json::Value::Object(entries) => {
                        for (sk, sv) in entries {
                            match sv {
                                serde_json::Value::Null => {
                                    self.scroll.remove(&sk);
                                }
                                other => match other.as_f64().filter(|f| f.is_finite()) {
                                    Some(f) => {
                                        self.scroll.insert(sk, f);
                                    }
                                    None => note(ui_err(format!("scroll.{sk}: not a number"))),
                                },
                            }
                        }
                    }
                    serde_json::Value::Null => self.scroll.clear(),
                    _ => note(ui_err("scroll: not an object")),
                },
                _ => {
                    if v.is_null() {
                        self.extra.remove(&k);
                    } else {
                        self.extra.insert(k, v);
                    }
                }
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::SidebarScope;
    use camino::Utf8PathBuf;
    use serde_json::json;

    fn paths() -> (tempfile::TempDir, AppPaths) {
        let d = tempfile::tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        (d, AppPaths::for_root(&root))
    }

    #[test]
    fn merge_scroll_key_by_key_and_extra() {
        let mut s = UiState::default();
        s.merge_partial(
            json!({"scroll": {"a": 1.5, "b": 2.0}, "scope": "today", "splitter": 0.32}),
        )
        .expect("merge");
        s.merge_partial(json!({"scroll": {"a": null, "c": 3}}))
            .expect("merge");
        assert_eq!(s.scroll.len(), 2);
        assert_eq!(s.scroll.get("c"), Some(&3.0));
        assert_eq!(s.scope, SidebarScope::Today);
        assert_eq!(s.extra["splitter"], json!(0.32));
        assert!(
            s.merge_partial(json!({"sidebar_width": "wide", "list_width": 400}))
                .is_err()
        );
        assert_eq!(s.list_width, 400, "valid fields still apply");
        assert_eq!(s.sidebar_width, 220);
        assert!(s.merge_partial(json!("x")).is_err());
        assert!(s.merge_partial(json!({"selected_id": "../etc"})).is_err());
    }

    #[test]
    fn save_load_and_cap() {
        let (_d, p) = paths();
        assert_eq!(
            UiState::load_or_default(&p).expect("load"),
            UiState::default()
        );
        let mut s = UiState {
            sidebar_collapsed: true,
            ..UiState::default()
        };
        s.save(&p).expect("save");
        assert_eq!(UiState::load_or_default(&p).expect("load"), s);
        s.extra
            .insert("blob".into(), json!("x".repeat(UI_STATE_MAX_BYTES)));
        assert!(s.save(&p).is_err());
        std::fs::write(&p.ui_state_path, "[]").expect("write");
        assert_eq!(
            UiState::load_or_default(&p).expect("load"),
            UiState::default()
        );
        assert!(!p.ui_state_path.exists(), "bad file backed up");
    }
}
