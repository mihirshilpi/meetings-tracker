//! Process helpers: liveness (`kill(pid, 0)`), own pid, and the bundle id of a running application.

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSRunningApplication;

/// `kill(pid, 0)`: true when the process exists, including when we may not signal it.
pub fn pid_alive(pid: u32) -> bool {
    mt_capture::supervisor::signals::pid_alive(pid)
}

/// This process's pid.
pub fn own_pid() -> u32 {
    std::process::id()
}

/// `NSRunningApplication(processIdentifier:).bundleIdentifier`: `None` for a pid that is not a running
/// application (a helper without a bundle, a daemon, an exited process) or that does not fit a `pid_t`.
///
/// `platform_stub::process::bundle_id_for_pid` is the `None` twin.
pub fn bundle_id_for_pid(pid: u32) -> Option<String> {
    let pid = i32::try_from(pid).ok()?;
    autoreleasepool(|_| {
        NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            .and_then(|app| app.bundleIdentifier())
            .map(|id| id.to_string())
    })
}
