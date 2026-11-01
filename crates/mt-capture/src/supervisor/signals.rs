//! Graceful stop of a child process (BACKEND-SPEC 1.2.1 `StopStrategy`).

use std::time::Duration;

use super::{ExitStatusSummary, StopStrategy};

/// Applies `strategy` to `child` (nix SIGTERM/SIGKILL on unix; plain kill elsewhere) and waits for exit.
/// Closing stdin is the caller's job (the supervisor owns the handle) and is done before calling this with
/// `CloseStdin`.
///
/// Total wait is bounded by `2 * grace` plus the time the kernel needs to reap a SIGKILLed process. After the
/// child is reaped its whole process group is SIGKILLed so grandchildren never outlive a stop.
pub async fn graceful_stop(
    child: &mut tokio::process::Child,
    strategy: &StopStrategy,
) -> std::io::Result<ExitStatusSummary> {
    let pid = child.id();
    if let Some(status) = child.try_wait()? {
        if let Some(pid) = pid {
            reap_group(pid);
        }
        return Ok(summary(status, false));
    }

    match strategy {
        StopStrategy::CloseStdin { grace } => {
            // stdin was closed by the caller: give the child `grace` to exit on its own.
            if let Ok(status) = tokio::time::timeout(*grace, child.wait()).await {
                let status = status?;
                if let Some(pid) = pid {
                    reap_group(pid);
                }
                return Ok(summary(status, false));
            }
            tracing::debug!(?pid, "child ignored stdin EOF; sending SIGTERM");
            term_then_kill(child, pid, *grace).await
        }
        StopStrategy::SigTerm { grace } => term_then_kill(child, pid, *grace).await,
    }
}

async fn term_then_kill(
    child: &mut tokio::process::Child,
    pid: Option<u32>,
    grace: Duration,
) -> std::io::Result<ExitStatusSummary> {
    if let Some(pid) = pid
        && let Err(e) = send_term(pid)
    {
        tracing::debug!(pid, error = %e, "SIGTERM failed (child already gone?)");
    }
    if let Ok(status) = tokio::time::timeout(grace, child.wait()).await {
        let status = status?;
        if let Some(pid) = pid {
            reap_group(pid);
        }
        return Ok(summary(status, false));
    }
    tracing::warn!(
        ?pid,
        grace_ms = grace.as_millis() as u64,
        "child ignored SIGTERM; sending SIGKILL"
    );
    if let Some(pid) = pid
        && let Err(e) = kill_group(pid)
    {
        tracing::debug!(pid, error = %e, "process-group SIGKILL failed");
    }
    // Belt and braces: the direct kill also covers a child that left our process group.
    if let Err(e) = child.start_kill() {
        tracing::debug!(?pid, error = %e, "start_kill failed");
    }
    let status = child.wait().await?;
    Ok(summary(status, true))
}

/// Kills whatever is left in the child's process group after the leader exited (grandchildren).
fn reap_group(pid: u32) {
    if let Err(e) = kill_group(pid) {
        // ESRCH is the normal case: nobody is left in the group.
        tracing::trace!(pid, error = %e, "no process group left to kill");
    }
}

fn summary(status: std::process::ExitStatus, killed: bool) -> ExitStatusSummary {
    ExitStatusSummary {
        code: status.code(),
        signal: exit_signal(&status),
        killed,
    }
}

/// The signal that terminated the process, if any (unix only).
pub(crate) fn exit_signal(status: &std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

#[cfg(unix)]
fn to_pid(pid: u32) -> std::io::Result<nix::unistd::Pid> {
    let raw = i32::try_from(pid)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "pid out of range"))?;
    if raw <= 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to signal pid <= 0",
        ));
    }
    Ok(nix::unistd::Pid::from_raw(raw))
}

/// SIGTERM to a pid (unix) — no-op elsewhere.
pub fn send_term(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        nix::sys::signal::kill(to_pid(pid)?, nix::sys::signal::Signal::SIGTERM)
            .map_err(std::io::Error::from)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        Ok(())
    }
}

/// SIGKILL to the whole process group of `pid` (unix). Sidecars are spawned with `process_group(0)`, so the group
/// id equals the child's pid.
pub fn kill_group(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        nix::sys::signal::killpg(to_pid(pid)?, nix::sys::signal::Signal::SIGKILL)
            .map_err(std::io::Error::from)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        Ok(())
    }
}

/// `kill(pid, 0)`: true when the process exists (including when we lack permission to signal it).
pub fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(p) = to_pid(pid) else {
            return false;
        };
        match nix::sys::signal::kill(p, None) {
            Ok(()) => true,
            Err(nix::errno::Errno::EPERM) => true,
            Err(_) => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_pid_is_alive_and_bogus_is_not() {
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(0));
        assert!(!pid_alive(u32::MAX));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sigterm_strategy_stops_sleep() {
        let mut child = tokio::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .expect("spawn sleep");
        let s = graceful_stop(
            &mut child,
            &StopStrategy::SigTerm {
                grace: Duration::from_secs(2),
            },
        )
        .await
        .expect("stop");
        assert_eq!(s.signal, Some(15));
        assert!(!s.killed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn already_exited_child_reports_code() {
        let mut child = tokio::process::Command::new("true")
            .process_group(0)
            .spawn()
            .expect("spawn true");
        tokio::time::sleep(Duration::from_millis(100)).await;
        let s = graceful_stop(
            &mut child,
            &StopStrategy::SigTerm {
                grace: Duration::from_millis(100),
            },
        )
        .await
        .expect("stop");
        assert_eq!(s.code, Some(0));
    }
}
