//! NSColor.controlAccentColor, NSApp.effectiveAppearance, NSWorkspace accessibility display options; change
//! notifications (AppleInterfaceThemeChangedNotification, AppleColorPreferencesChangedNotification,
//! NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification).
use mt_core::ipc::Appearance;

pub fn current() -> Appearance {
    todo!()
}
pub fn watch(cb: impl Fn(Appearance) + Send + Sync + 'static) {
    todo!()
}
