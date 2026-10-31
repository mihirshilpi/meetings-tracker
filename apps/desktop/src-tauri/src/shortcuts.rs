//! Global shortcut registration/rebinding (BACKEND-SPEC 1.5.5): `record_shortcut` and `Control+Alt+Super+M`.

pub const FOCUS_SEARCH_SHORTCUT: &str = "Control+Alt+Super+M";

pub fn register(app: &tauri::AppHandle, record_shortcut: &str) -> crate::Result<()> {
    todo!()
}

pub fn rebind(app: &tauri::AppHandle, old: &str, new: &str) -> crate::Result<()> {
    todo!()
}
