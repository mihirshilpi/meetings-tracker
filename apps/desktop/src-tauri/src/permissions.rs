//! `PermissionsService`: 2 s poll (10 s idle), persisted system-audio state, change events, relaunch flag
//! (BACKEND-SPEC 1.5.5, `state/permissions.json` in 5.7).
//!
//! `screen = CGPreflightScreenCaptureAccess() && system_audio != denied`; `screen_needs_relaunch` is true when the
//! grant was not present at launch and is now (macOS applies ScreenCaptureKit grants after a relaunch).

use chrono::{DateTime, Utc};
use mt_core::ipc::{PermissionChangedEvent, PermissionKind, Permissions};
use mt_core::paths::AppPaths;
use mt_core::store::atomic::atomic_write_json;
use mt_core::store::layout::PERMISSIONS_JSON;
use serde::{Deserialize, Serialize};

use crate::platform::tcc;
use crate::platform_api::MicStatus;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemAudioState {
    Granted,
    Denied,
    Unknown,
}

/// `state/permissions.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermissionsFile {
    pub system_audio: SystemAudioState,
    pub checked_at: Option<DateTime<Utc>>,
    pub screen_needs_relaunch: bool,
}

impl Default for PermissionsFile {
    fn default() -> Self {
        Self {
            system_audio: SystemAudioState::Unknown,
            checked_at: None,
            screen_needs_relaunch: false,
        }
    }
}

impl PermissionsFile {
    /// Reads `state/permissions.json`; missing or unreadable → defaults (logged).
    pub fn load(paths: &AppPaths) -> Self {
        let path = paths.state_dir.join(PERMISSIONS_JSON);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!(%path, error = %e, "permissions.json unreadable; using defaults");
                Self::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                tracing::warn!(%path, error = %e, "permissions.json unreadable; using defaults");
                Self::default()
            }
        }
    }

    /// Atomic write of `state/permissions.json`.
    pub fn save(&self, paths: &AppPaths) -> crate::Result<()> {
        std::fs::create_dir_all(&paths.state_dir).map_err(|e| mt_core::Error::Io {
            path: paths.state_dir.clone(),
            source: e,
        })?;
        atomic_write_json(&paths.state_dir.join(PERMISSIONS_JSON), self)?;
        Ok(())
    }
}

/// A raw TCC reading (what the platform layer reports right now).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TccReading {
    pub microphone: bool,
    pub screen_preflight: bool,
    pub accessibility: bool,
}

impl TccReading {
    /// Reads `platform::tcc`.
    pub fn now() -> Self {
        Self {
            microphone: tcc::microphone_status() == MicStatus::Authorized,
            screen_preflight: tcc::screen_recording_granted(),
            accessibility: tcc::accessibility_trusted(),
        }
    }
}

pub struct PermissionsService {
    current: parking_lot::Mutex<Permissions>,
    screen_at_launch: bool,
    system_audio: parking_lot::Mutex<SystemAudioState>,
}

impl PermissionsService {
    /// `screen_at_launch` is the Screen Recording state persisted/observed at launch (drives `screen_needs_relaunch`).
    pub fn new(screen_at_launch: bool) -> Self {
        let svc = Self {
            current: parking_lot::Mutex::new(Permissions {
                microphone: false,
                screen: false,
                accessibility: false,
                screen_needs_relaunch: false,
            }),
            screen_at_launch,
            system_audio: parking_lot::Mutex::new(SystemAudioState::Unknown),
        };
        *svc.current.lock() = svc.compute(TccReading::now());
        svc
    }

    pub fn current(&self) -> Permissions {
        *self.current.lock()
    }

    pub fn screen_granted(&self) -> bool {
        self.current.lock().screen
    }

    /// Records the outcome of the system-audio probe (`mt_capture::permissions::probe_system_audio`).
    pub fn set_system_audio(&self, state: SystemAudioState) {
        *self.system_audio.lock() = state;
    }

    /// The last known system-audio state.
    pub fn system_audio(&self) -> SystemAudioState {
        *self.system_audio.lock()
    }

    fn compute(&self, r: TccReading) -> Permissions {
        let screen = r.screen_preflight && *self.system_audio.lock() != SystemAudioState::Denied;
        Permissions {
            microphone: r.microphone,
            screen,
            accessibility: r.accessibility,
            screen_needs_relaunch: !self.screen_at_launch && screen,
        }
    }

    /// One poll: reads `platform::tcc`, returns the kinds that changed.
    pub fn poll(&self) -> Vec<PermissionChangedEvent> {
        self.apply(TccReading::now())
    }

    /// Applies a reading (the poll's pure core); returns one event per kind whose state or relaunch flag changed.
    pub fn apply(&self, reading: TccReading) -> Vec<PermissionChangedEvent> {
        let next = self.compute(reading);
        let mut cur = self.current.lock();
        let prev = *cur;
        *cur = next;
        drop(cur);
        let mut out = Vec::new();
        if prev.microphone != next.microphone {
            out.push(PermissionChangedEvent {
                kind: PermissionKind::Microphone,
                granted: next.microphone,
                needs_relaunch: false,
            });
        }
        if prev.screen != next.screen || prev.screen_needs_relaunch != next.screen_needs_relaunch {
            out.push(PermissionChangedEvent {
                kind: PermissionKind::Screen,
                granted: next.screen,
                needs_relaunch: next.screen_needs_relaunch,
            });
        }
        if prev.accessibility != next.accessibility {
            out.push(PermissionChangedEvent {
                kind: PermissionKind::Accessibility,
                granted: next.accessibility,
                needs_relaunch: false,
            });
        }
        for ev in &out {
            tracing::info!(kind = ?ev.kind, granted = ev.granted, needs_relaunch = ev.needs_relaunch, "permission changed");
        }
        out
    }

    /// The persisted record of the current state.
    pub fn to_file(&self) -> PermissionsFile {
        let cur = self.current();
        PermissionsFile {
            system_audio: self.system_audio(),
            checked_at: Some(Utc::now()),
            screen_needs_relaunch: cur.screen_needs_relaunch,
        }
    }

    /// Poll period: 2 s while a window is visible or a recording is live, else 10 s.
    pub fn poll_interval_ms(active: bool) -> u64 {
        if active {
            crate::consts::PERMISSION_POLL_ACTIVE_MS
        } else {
            crate::consts::PERMISSION_POLL_IDLE_MS
        }
    }
}

impl crate::hooks::PermissionView for PermissionsService {
    fn screen(&self) -> bool {
        self.screen_granted()
    }
    fn microphone(&self) -> bool {
        self.current().microphone
    }
    fn accessibility(&self) -> bool {
        self.current().accessibility
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(mic: bool, screen: bool, ax: bool) -> TccReading {
        TccReading {
            microphone: mic,
            screen_preflight: screen,
            accessibility: ax,
        }
    }

    #[test]
    fn changes_are_reported_once() {
        let svc = PermissionsService::new(true);
        svc.apply(reading(true, true, true));
        assert!(svc.apply(reading(true, true, true)).is_empty());
        let ev = svc.apply(reading(true, false, true));
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, PermissionKind::Screen);
        assert!(!ev[0].granted);
        let ev = svc.apply(reading(false, false, false));
        assert_eq!(ev.len(), 2);
        assert!(!svc.current().microphone);
    }

    #[test]
    fn relaunch_flag_when_granted_after_launch() {
        let svc = PermissionsService::new(false);
        svc.apply(reading(true, false, true));
        let ev = svc.apply(reading(true, true, true));
        assert_eq!(ev[0].kind, PermissionKind::Screen);
        assert!(ev[0].granted && ev[0].needs_relaunch);
        assert!(svc.current().screen_needs_relaunch);
    }

    #[test]
    fn denied_system_audio_masks_screen() {
        let svc = PermissionsService::new(true);
        svc.apply(reading(true, true, true));
        svc.set_system_audio(SystemAudioState::Denied);
        let ev = svc.apply(reading(true, true, true));
        assert_eq!(ev.len(), 1);
        assert!(!svc.screen_granted());
    }

    #[test]
    fn file_round_trip() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");
        let paths = AppPaths::for_root(&root);
        assert_eq!(PermissionsFile::load(&paths), PermissionsFile::default());
        let f = PermissionsFile {
            system_audio: SystemAudioState::Granted,
            checked_at: None,
            screen_needs_relaunch: true,
        };
        f.save(&paths).expect("save");
        assert_eq!(PermissionsFile::load(&paths), f);
    }
}
