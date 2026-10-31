//! `ui-state.json` persistence (BACKEND-SPEC 1.1 module list; shape in UI-SPEC 10.2 `get_ui_state`).

use crate::Result;
pub use crate::ipc::UiState;
use crate::paths::AppPaths;

impl UiState {
    /// Missing or unreadable file -> `UiState::default()` (a bad file is backed up like settings.json).
    pub fn load_or_default(paths: &AppPaths) -> Result<Self> {
        todo!()
    }

    /// `atomic_write_json` to `paths.ui_state_path`.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        todo!()
    }

    /// Applies `Partial<UiState>`; `scroll` entries are merged key by key.
    pub fn merge_partial(&mut self, patch: serde_json::Value) -> Result<()> {
        todo!()
    }
}
