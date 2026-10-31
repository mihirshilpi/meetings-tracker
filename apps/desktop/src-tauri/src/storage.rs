//! `get_storage` computation (du of meetings/, cached 30 s) and disk thresholds (BACKEND-SPEC 1.5, 4.1).

use mt_core::ipc::Storage;
use mt_core::paths::AppPaths;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskLevel {
    Ok,
    /// < DISK_LOW_BYTES: snapshots paused until > DISK_RESUME_BYTES.
    Low,
    /// < DISK_FULL_BYTES: stop(DiskFull).
    Full,
}

/// Hysteresis: `Low` persists until free space exceeds `DISK_RESUME_BYTES`.
pub fn disk_level(free_bytes: u64, previous: DiskLevel) -> DiskLevel {
    todo!()
}

pub fn compute(paths: &AppPaths) -> crate::Result<Storage> {
    todo!()
}
