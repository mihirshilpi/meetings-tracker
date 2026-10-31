//! `TrayController`: icon states, menu rebuild, 1 s timer (BACKEND-SPEC 1.5.5).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayIconState {
    Idle,
    Detected,
    Recording,
    Processing,
    Problem,
}

/// Menu item ids.
pub const ITEM_PRIMARY: &str = "primary";
pub const ITEM_SECONDARY: &str = "secondary";
pub const ITEM_OPEN: &str = "open";
pub const ITEM_SETTINGS: &str = "settings";
pub const ITEM_QUIT: &str = "quit";
pub const RECENT_PREFIX: &str = "recent_";
pub const STATUS_PREFIX: &str = "status_";

/// `mm:ss` (or `h:mm:ss`) title while recording.
pub fn format_title(elapsed_ms: u64) -> String {
    todo!()
}

pub struct TrayController {
    state: parking_lot::Mutex<TrayIconState>,
}

impl TrayController {
    pub fn new() -> Self {
        Self {
            state: parking_lot::Mutex::new(TrayIconState::Idle),
        }
    }

    #[cfg(feature = "desktop")]
    pub fn create(&self, app: &tauri::AppHandle) -> crate::Result<()> {
        todo!()
    }

    #[cfg(feature = "desktop")]
    pub fn set_state(&self, app: &tauri::AppHandle, state: TrayIconState) {
        todo!()
    }

    pub fn state(&self) -> TrayIconState {
        *self.state.lock()
    }
}

impl Default for TrayController {
    fn default() -> Self {
        Self::new()
    }
}
