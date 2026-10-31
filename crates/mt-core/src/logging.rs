//! tracing setup shared by the app and `meetings-mcp` (BACKEND-SPEC 1.1.17).

use camino::Utf8Path;

use crate::Result;

/// Daily rolling files `<file_stem>.YYYY-MM-DD.log` in `logs_dir`, 14 kept, human format with target and span,
/// `RUST_LOG` honoured, default `info,mt_capture=debug,mt_transcribe=debug`. `to_stderr` adds a stderr layer
/// (`meetings-mcp` always; the app in dev). Keep the returned guard alive for the process lifetime.
pub fn init_logging(
    logs_dir: &Utf8Path,
    file_stem: &str,
    to_stderr: bool,
) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    todo!()
}

pub const DEFAULT_FILTER: &str = "info,mt_capture=debug,mt_transcribe=debug";
pub const MAX_LOG_FILES: usize = 14;

pub use tracing_appender::non_blocking::WorkerGuard;
