//! Non-macOS stand-ins for `macos/` (BACKEND-SPEC 1.5, 1.6): all permissions granted, recycle = move to
//! `<storage_root>/.trash`, alerts auto-confirm (env `MT_AUTO_CONFIRM`, default yes). Owned by WP5.

pub const ENV_AUTO_CONFIRM: &str = "MT_AUTO_CONFIRM";

pub mod tcc {
    use crate::platform_api::MicStatus;

    pub fn microphone_status() -> MicStatus {
        MicStatus::Authorized
    }
    /// Calls back immediately with `true`.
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
    use camino::{Utf8Path, Utf8PathBuf};
    use mt_core::store::layout::TRASH_DIR;

    fn io(path: &Utf8Path, e: std::io::Error) -> crate::Error {
        crate::Error::Core(mt_core::Error::Io {
            path: path.to_owned(),
            source: e,
        })
    }

    /// Moves `path` to `<storage_root>/.trash/<name>` (the caller passes the storage root). A name already in the
    /// trash gets a ` (2)`, ` (3)`… suffix. A missing `path` is `Error::Io(NotFound)`.
    pub fn recycle(path: &Utf8Path, storage_root: &Utf8Path) -> crate::Result<()> {
        if std::fs::symlink_metadata(path).is_err() {
            return Err(io(
                path,
                std::io::Error::new(std::io::ErrorKind::NotFound, "nothing to recycle"),
            ));
        }
        let trash = storage_root.join(TRASH_DIR);
        std::fs::create_dir_all(&trash).map_err(|e| io(&trash, e))?;
        let name = path.file_name().unwrap_or("item");
        let mut dest: Utf8PathBuf = trash.join(name);
        let mut n = 2;
        while std::fs::symlink_metadata(&dest).is_ok() {
            dest = trash.join(format!("{name} ({n})"));
            n += 1;
        }
        std::fs::rename(path, &dest).map_err(|e| io(path, e))?;
        tracing::info!(from = %path, to = %dest, "recycled");
        Ok(())
    }
}

#[cfg(feature = "desktop")]
pub mod alert {
    /// Auto-confirms unless `MT_AUTO_CONFIRM=0`.
    pub async fn confirm_sheet(
        _window: &tauri::WebviewWindow,
        title: &str,
        _body: &str,
        _ok_label: &str,
        _destructive: bool,
    ) -> bool {
        tracing::debug!(title, "alert auto-answered (non-macOS)");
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
    pub fn watch(_cb: impl Fn(Appearance) + Send + Sync + 'static) {}
}

pub mod displays {
    use crate::platform_api::{DisplayFrame, Rect};

    pub fn display_for_rect(_rect: Rect) -> Option<DisplayFrame> {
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
    pub fn register(_cb: impl Fn(PowerEvent) + Send + Sync + 'static) -> PowerObserver {
        PowerObserver
    }

    /// Stands in for the macOS `IOPMAssertion` guard; holds nothing.
    #[derive(Debug)]
    pub struct SleepAssertion;
    /// Off macOS there is no idle-sleep assertion to take; always succeeds.
    pub fn prevent_idle_sleep(reason: &str) -> crate::Result<SleepAssertion> {
        tracing::debug!(
            reason,
            "power: idle-sleep assertion is a no-op on this platform"
        );
        Ok(SleepAssertion)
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
    /// No bundle ids off macOS.
    pub fn bundle_id_for_pid(_pid: u32) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycle_moves_into_trash_with_dedupe() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");
        for _ in 0..2 {
            let dir = root.join("meetings/m1");
            std::fs::create_dir_all(&dir).expect("mkdir");
            std::fs::write(dir.join("meeting.json"), "{}").expect("write");
            recycle::recycle(&dir, &root).expect("recycle");
            assert!(!dir.exists());
        }
        assert!(root.join(".trash/m1/meeting.json").exists());
        assert!(root.join(".trash/m1 (2)/meeting.json").exists());
        assert!(recycle::recycle(&root.join("meetings/none"), &root).is_err());
    }

    #[test]
    fn stubs_grant_everything() {
        assert_eq!(
            tcc::microphone_status(),
            crate::platform_api::MicStatus::Authorized
        );
        assert!(tcc::screen_recording_granted() && tcc::accessibility_trusted());
        assert_eq!(appearance::current().accent, "#007AFF");
        assert!(process::pid_alive(process::own_pid()));
    }
}
