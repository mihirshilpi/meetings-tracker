//! `PermissionsService`: 2 s poll (10 s idle), persisted system-audio state, change events, relaunch flag
//! (BACKEND-SPEC 1.5.5, `state/permissions.json` in 5.7).

use chrono::{DateTime, Utc};
use mt_core::ipc::Permissions;
use serde::{Deserialize, Serialize};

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

pub struct PermissionsService {
    current: parking_lot::Mutex<Permissions>,
    screen_at_launch: bool,
}

impl PermissionsService {
    pub fn new(screen_at_launch: bool) -> Self {
        todo!()
    }

    pub fn current(&self) -> Permissions {
        *self.current.lock()
    }

    pub fn screen_granted(&self) -> bool {
        self.current.lock().screen
    }

    /// One poll: reads `platform::tcc`, returns the kinds that changed.
    pub fn poll(&self) -> Vec<mt_core::ipc::PermissionChangedEvent> {
        todo!()
    }
}
