//! Logging init via `mt_core::logging` (BACKEND-SPEC 1.5.5); panics logged through `std::panic::set_hook`.
//!
//! Files go to `~/Library/Logs/MeetingsTracker/meetings-tracker.<date>.log` on macOS (`AppPaths::logs_dir`); dev
//! builds also log to stderr.

use camino::Utf8Path;
use mt_core::logging::WorkerGuard;

/// Log file stem.
pub const LOG_FILE_STEM: &str = "meetings-tracker";

/// `init_logging(logs_dir, "meetings-tracker", is_dev)`; keep the guard for the process lifetime.
pub fn init(logs_dir: &Utf8Path, is_dev: bool) -> crate::Result<WorkerGuard> {
    let guard = mt_core::logging::init_logging(logs_dir, LOG_FILE_STEM, is_dev)?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        pid = std::process::id(),
        "Meetings Tracker starting"
    );
    Ok(guard)
}

/// Installs the panic hook that logs before the default hook runs. Idempotent per process in practice (the last
/// installed hook wins, and it chains to the previous one).
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_owned());
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<non-string panic payload>".to_owned());
        let thread = std::thread::current()
            .name()
            .unwrap_or("<unnamed>")
            .to_owned();
        tracing::error!(%location, %thread, panic = %payload, "panic");
        previous(info);
    }));
}

/// The last `n` lines of the newest log file in `logs_dir` (for `report_issue`).
pub fn tail_latest(logs_dir: &Utf8Path, n: usize) -> String {
    let newest = logs_dir.read_dir_utf8().ok().and_then(|rd| {
        rd.flatten()
            .filter(|e| {
                e.file_name().starts_with(LOG_FILE_STEM) && e.file_type().is_ok_and(|t| t.is_file())
            })
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
            .map(|e| e.path().to_owned())
    });
    let Some(path) = newest else {
        return String::new();
    };
    match std::fs::read(&path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let lines: Vec<&str> = text.lines().collect();
            lines[lines.len().saturating_sub(n)..].join("\n")
        }
        Err(e) => {
            tracing::debug!(%path, error = %e, "log tail unreadable");
            String::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tails_newest_log() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = camino::Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");
        assert_eq!(tail_latest(&dir, 5), "");
        let body: String = (1..=10).map(|i| format!("line {i}\n")).collect();
        std::fs::write(dir.join("meetings-tracker.2026-11-01.log"), body).expect("write");
        std::fs::write(dir.join("other.log"), "x").expect("write");
        assert_eq!(tail_latest(&dir, 2), "line 9\nline 10");
    }
}
