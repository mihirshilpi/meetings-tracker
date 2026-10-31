//! Non-macOS stand-ins for `macos/` (BACKEND-SPEC 1.5, 1.6): all permissions granted, recycle = move to
//! `<storage_root>/.trash`, alerts auto-confirm (env `MT_AUTO_CONFIRM`, default yes). Owned by WP5.

pub const ENV_AUTO_CONFIRM: &str = "MT_AUTO_CONFIRM";

pub mod tcc {
    use crate::platform_api::MicStatus;

    pub fn microphone_status() -> MicStatus {
        MicStatus::Authorized
    }
    pub fn request_microphone(cb: impl FnOnce(bool) + Send + 'static) {
        cb(true)
    }
    pub fn screen_recording_granted() -> bool {
        true
    }
    pub fn request_screen_recording() -> bool {
        true
    }
    pub fn accessibility_trusted() -> bool {
        true
    }
    pub fn request_accessibility() -> bool {
        true
    }
}

pub mod recycle {
    use camino::Utf8Path;

    /// Moves `path` to `<storage_root>/.trash/<name>` (the caller passes the storage root).
    pub fn recycle(path: &Utf8Path, storage_root: &Utf8Path) -> crate::Result<()> {
        todo!()
    }
}

#[cfg(feature = "desktop")]
pub mod alert {
    /// Auto-confirms unless `MT_AUTO_CONFIRM=0`.
    pub async fn confirm_sheet(
        window: &tauri::WebviewWindow,
        title: &str,
        body: &str,
        ok_label: &str,
        destructive: bool,
    ) -> bool {
        std::env::var(super::ENV_AUTO_CONFIRM)
            .map(|v| v != "0")
            .unwrap_or(true)
    }
}

pub mod appearance {
    use mt_core::ipc::Appearance;

    /// Defaults: macOS blue accent, light, no reduce-*.
    pub fn current() -> Appearance {
        Appearance {
            accent: "#007AFF".to_owned(),
            accent_text: "#FFFFFF".to_owned(),
            dark: false,
            reduce_motion: false,
            reduce_transparency: false,
            increase_contrast: false,
        }
    }
    /// Never fires off macOS.
    pub fn watch(cb: impl Fn(Appearance) + Send + Sync + 'static) {}
}

pub mod displays {
    use crate::platform_api::{DisplayFrame, Rect};

    pub fn display_for_rect(rect: Rect) -> Option<DisplayFrame> {
        None
    }
    pub fn main_display() -> DisplayFrame {
        let frame = Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        };
        DisplayFrame {
            id: 0,
            frame,
            visible: frame,
            scale: 1.0,
        }
    }
    pub fn menu_bar_height() -> f64 {
        0.0
    }
}

pub mod power {
    use crate::platform_api::PowerEvent;

    /// Never fires off macOS; keep the guard alive to stay registered.
    pub struct PowerObserver;
    pub fn register(cb: impl Fn(PowerEvent) + Send + Sync + 'static) -> PowerObserver {
        PowerObserver
    }
}

pub mod process {
    /// `kill(pid, 0)` via nix-equivalent `mt_capture` helper.
    pub fn pid_alive(pid: u32) -> bool {
        mt_capture::supervisor::signals::pid_alive(pid)
    }
    pub fn own_pid() -> u32 {
        std::process::id()
    }
}
