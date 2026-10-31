//! Window helpers: `main` from tauri.conf.json, `settings` / `onboarding` on demand, close→hide, Dock reopen,
//! vibrancy fallback (BACKEND-SPEC 1.5.5).

pub const MAIN: &str = "main";
pub const SETTINGS: &str = "settings";
pub const ONBOARDING: &str = "onboarding";

pub fn show_main(app: &tauri::AppHandle) -> crate::Result<()> {
    todo!()
}

pub fn show_settings(app: &tauri::AppHandle, pane: Option<&str>) -> crate::Result<()> {
    todo!()
}

pub fn show_onboarding(app: &tauri::AppHandle) -> crate::Result<()> {
    todo!()
}

pub fn any_visible(app: &tauri::AppHandle) -> bool {
    todo!()
}
