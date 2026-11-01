//! Records of the sidecars this process has spawned, so none outlives the app.
//!
//! Every sidecar runs in its own process group (so a stop can kill its grandchildren), which also means nothing
//! kills it when the app dies without running destructors: a crash, `kill -9`, a power-button force quit, or
//! `app.exit()` while a background task (the diarizer) still owns a child. A crashed app used to leave
//! `sherpa-onnx-online-ws` resident with the model loaded and its loopback port taken, and a quit during processing
//! left `sherpa-onnx-diarize` burning CPU for up to an hour.
//!
//! Two layers:
//! - in process, every live child is listed; [`kill_all`] SIGKILLs their groups synchronously (app exit);
//! - on disk, when a directory is set with [`set_dir`], one `<pid>.pid` file per live child holds the canonical
//!   path of its binary. [`reap_orphans`] (app launch, before anything is spawned) kills the group of every recorded
//!   pid that is still running *that* binary and deletes the records. A pid that was reused by an unrelated program
//!   is left alone.

use std::collections::HashMap;
use std::sync::LazyLock;

use camino::{Utf8Path, Utf8PathBuf};

use super::signals;

/// Extension of a record file.
const RECORD_EXT: &str = "pid";

static DIR: LazyLock<parking_lot::RwLock<Option<Utf8PathBuf>>> =
    LazyLock::new(|| parking_lot::RwLock::new(None));
static LIVE: LazyLock<parking_lot::Mutex<HashMap<u32, &'static str>>> =
    LazyLock::new(|| parking_lot::Mutex::new(HashMap::new()));

/// Where records of newly spawned sidecars are written (`None`: in-process tracking only). Children already
/// running keep their records where they were.
pub fn set_dir(dir: Option<Utf8PathBuf>) {
    if let Some(d) = &dir
        && let Err(e) = std::fs::create_dir_all(d)
    {
        tracing::warn!(dir = %d, error = %e, "sidecar registry directory unavailable");
    }
    *DIR.write() = dir;
}

/// The pids of the sidecars this process is running right now.
pub fn live_pids() -> Vec<u32> {
    let mut v: Vec<u32> = LIVE.lock().keys().copied().collect();
    v.sort_unstable();
    v
}

/// SIGKILLs the process group of every sidecar this process is running (app exit, after the graceful stops had
/// their chance). Synchronous, so it completes before `exit()`. Returns how many groups were signalled.
pub fn kill_all() -> usize {
    let live: Vec<(u32, &'static str)> = LIVE.lock().iter().map(|(p, n)| (*p, *n)).collect();
    let mut n = 0;
    for (pid, name) in live {
        match signals::kill_group(pid) {
            Ok(()) => {
                tracing::info!(sidecar = name, pid, "killed at exit");
                n += 1;
            }
            Err(e) => tracing::debug!(sidecar = name, pid, error = %e, "kill at exit"),
        }
    }
    n
}

/// Kills the leftovers of a previous run recorded in `dir`: each recorded pid whose process still runs the recorded
/// binary has its group SIGKILLed. Every record is removed. Returns the pids that were killed.
pub fn reap_orphans(dir: &Utf8Path) -> Vec<u32> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            tracing::warn!(%dir, error = %e, "sidecar registry unreadable");
            return Vec::new();
        }
    };
    let own = std::process::id();
    let mut killed = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some(RECORD_EXT) {
            continue;
        }
        let pid = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<u32>().ok());
        let recorded = std::fs::read_to_string(&path).ok();
        if let (Some(pid), Some(recorded)) = (pid, recorded)
            && pid != own
            && pid > 1
        {
            let recorded = recorded.trim();
            match executable_of(pid) {
                Some(exe) if same_file(&exe, recorded) => match signals::kill_group(pid) {
                    Ok(()) => {
                        tracing::warn!(
                            pid,
                            binary = recorded,
                            "killed a sidecar left over from a previous run"
                        );
                        killed.push(pid);
                    }
                    Err(e) => tracing::debug!(pid, error = %e, "orphan kill"),
                },
                Some(exe) => {
                    tracing::debug!(pid, %recorded, running = %exe.display(), "pid reused by another program; left alone")
                }
                None => tracing::debug!(pid, "recorded sidecar is gone"),
            }
        }
        if let Err(e) = std::fs::remove_file(&path) {
            tracing::debug!(path = %path.display(), error = %e, "sidecar record not removed");
        }
    }
    killed
}

/// RAII record of one live child: listed in process (and on disk) until dropped.
pub(crate) struct Registration {
    pid: u32,
    file: Option<Utf8PathBuf>,
}

/// Records `pid` (running `program`) until the returned guard drops.
pub(crate) fn register(pid: u32, name: &'static str, program: &Utf8Path) -> Registration {
    if pid == 0 {
        return Registration { pid, file: None };
    }
    LIVE.lock().insert(pid, name);
    let dir = DIR.read().clone();
    let file = dir.and_then(|dir| {
        let path = dir.join(format!("{pid}.{RECORD_EXT}"));
        let canonical = std::fs::canonicalize(program.as_std_path())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| program.to_string());
        match std::fs::write(&path, canonical) {
            Ok(()) => Some(path),
            Err(e) => {
                tracing::debug!(%path, error = %e, "sidecar record not written");
                None
            }
        }
    });
    Registration { pid, file }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if self.pid != 0 {
            LIVE.lock().remove(&self.pid);
        }
        if let Some(f) = self.file.take()
            && let Err(e) = std::fs::remove_file(&f)
        {
            tracing::trace!(path = %f, error = %e, "sidecar record removal");
        }
    }
}

fn same_file(exe: &std::path::Path, recorded: &str) -> bool {
    let recorded = std::path::Path::new(recorded);
    if exe == recorded {
        return true;
    }
    match (std::fs::canonicalize(exe), std::fs::canonicalize(recorded)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The executable a running process was started from; `None` when it is gone or cannot be inspected.
#[cfg(target_os = "linux")]
fn executable_of(pid: u32) -> Option<std::path::PathBuf> {
    // A zombie has no exe link; that is "gone" too.
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

/// The executable a running process was started from; `None` when it is gone or cannot be inspected.
#[cfg(target_os = "macos")]
fn executable_of(pid: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    // PROC_PIDPATHINFO_MAXSIZE
    let mut buf = vec![0u8; 4 * 1024];
    let pid = i32::try_from(pid).ok()?;
    // SAFETY: `buf` is a writable buffer of the size passed; proc_pidpath writes at most that many bytes and
    // returns the length written (0 or negative on failure).
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    let n = usize::try_from(n).ok().filter(|n| *n > 0)?;
    buf.truncate(n);
    Some(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&buf)))
}

/// Not inspectable on this platform: orphans are never killed (only records are cleaned up).
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn executable_of(_pid: u32) -> Option<std::path::PathBuf> {
    None
}
