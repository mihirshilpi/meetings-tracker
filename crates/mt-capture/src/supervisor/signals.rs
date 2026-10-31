//! Graceful stop of a child process (BACKEND-SPEC 1.2.1 `StopStrategy`).

use super::{ExitStatusSummary, StopStrategy};

/// Applies `strategy` to `child` (nix SIGTERM/SIGKILL on unix; plain kill elsewhere) and waits for exit.
/// Closing stdin is the caller's job (the supervisor owns the handle) and is done before calling this with
/// `CloseStdin`.
pub async fn graceful_stop(
    child: &mut tokio::process::Child,
    strategy: &StopStrategy,
) -> std::io::Result<ExitStatusSummary> {
    todo!()
}

/// SIGTERM to a pid (unix) — no-op elsewhere.
pub fn send_term(pid: u32) -> std::io::Result<()> {
    todo!()
}

/// SIGKILL to the whole process group of `pid` (unix).
pub fn kill_group(pid: u32) -> std::io::Result<()> {
    todo!()
}

/// `kill(pid, 0)`.
pub fn pid_alive(pid: u32) -> bool {
    todo!()
}
