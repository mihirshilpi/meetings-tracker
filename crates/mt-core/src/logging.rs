//! tracing setup shared by the app and `meetings-mcp` (BACKEND-SPEC 1.1.17).

use camino::Utf8Path;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::Result;
use crate::store::atomic::io_err;

/// Daily rolling files `<file_stem>.YYYY-MM-DD.log` in `logs_dir`, 14 kept, human format with target and span,
/// `RUST_LOG` honoured, default `info,mt_capture=debug,mt_transcribe=debug`. `to_stderr` adds a stderr layer
/// (`meetings-mcp` always; the app in dev). Keep the returned guard alive for the process lifetime.
///
/// If a global subscriber is already installed (tests, or a second call), the existing one is kept, a warning is
/// logged through it, and the returned guard owns an idle file writer.
pub fn init_logging(
    logs_dir: &Utf8Path,
    file_stem: &str,
    to_stderr: bool,
) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    crate::paths::create_private_dir_all(logs_dir)?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix(file_stem)
        .filename_suffix("log")
        .max_log_files(MAX_LOG_FILES)
        .build(logs_dir)
        .map_err(|e| io_err(logs_dir, std::io::Error::other(e.to_string())))?;
    let (file_writer, guard) = tracing_appender::non_blocking(appender);

    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(file_writer)
        .with_ansi(false)
        .with_target(true);
    let stderr_layer = to_stderr.then(|| {
        tracing_subscriber::fmt::layer()
            .with_writer(std::io::stderr)
            .with_ansi(false)
            .with_target(true)
    });
    let installed = tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stderr_layer)
        .try_init();
    match installed {
        Ok(()) => tracing::info!(dir = %logs_dir, stem = file_stem, "logging initialised"),
        Err(e) => {
            tracing::warn!(error = %e, "logging: a global subscriber is already set; keeping it")
        }
    }
    Ok(guard)
}

pub const DEFAULT_FILTER: &str = "info,mt_capture=debug,mt_transcribe=debug";
pub const MAX_LOG_FILES: usize = 14;

pub use tracing_appender::non_blocking::WorkerGuard;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_dir_and_writes_daily_file() {
        let d = tempfile::tempdir().expect("tempdir");
        let dir = Utf8Path::from_path(d.path()).expect("utf8").join("logs");
        let guard = init_logging(&dir, "meetings-test", false).expect("init");
        tracing::info!("hello from the logging test");
        drop(guard);
        assert!(dir.is_dir());
        let files: Vec<String> = std::fs::read_dir(&dir)
            .expect("ls")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            files
                .iter()
                .any(|f| f.starts_with("meetings-test.") && f.ends_with(".log")),
            "{files:?}"
        );
        // A second init does not fail.
        let _g = init_logging(&dir, "meetings-test", true).expect("second init");
    }
}
