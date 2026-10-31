//! `Settings` persistence (BACKEND-SPEC 1.1.5). The IPC struct is the on-disk struct; the file adds `schema_version`.

use serde::{Deserialize, Serialize};

use crate::Result;
pub use crate::ipc::{EngineKind, OnCall, Settings, SnapshotInterval};
use crate::paths::AppPaths;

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

impl Settings {
    /// UI-SPEC 10.4 defaults. storage_location = paths.support_dir.
    pub fn defaults(paths: &AppPaths) -> Self {
        todo!()
    }

    /// Unknown fields ignored (kept in `extra`), missing fields defaulted, bad JSON -> backup to
    /// `settings.json.bad-<ts>` and defaults.
    pub fn load_or_default(paths: &AppPaths) -> Result<Self> {
        todo!()
    }

    /// `atomic_write` of a `SettingsFile`.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        todo!()
    }

    /// Applies `Partial<Settings>`; returns the changed field names.
    pub fn merge_partial(&mut self, patch: serde_json::Value) -> Result<Vec<&'static str>> {
        todo!()
    }

    /// snapshot_interval_s in {2,5,10,30}, sensitivity 1..=5, shortcut parses.
    pub fn validate(&self) -> Result<()> {
        todo!()
    }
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
