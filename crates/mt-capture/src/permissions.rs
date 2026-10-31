//! System-audio permission probe (BACKEND-SPEC 1.2.13).

use mt_core::paths::SidecarPaths;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeResult {
    Granted,
    Denied,
    Unknown(String),
}

/// Spawns the tap with stdout null, waits up to 60 s for start (Granted) or error.code == permission_denied
/// (Denied), then stops it. Serialised: a probe never runs while a recording session holds the tap.
pub async fn probe_system_audio(paths: &SidecarPaths) -> ProbeResult {
    todo!()
}
