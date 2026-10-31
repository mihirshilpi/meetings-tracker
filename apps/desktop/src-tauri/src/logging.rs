//! Logging init via `mt_core::logging` (BACKEND-SPEC 1.5.5); panics logged through `std::panic::set_hook`.

use camino::Utf8Path;
use mt_core::logging::WorkerGuard;

/// `init_logging(logs_dir, "meetings-tracker", is_dev)`; keep the guard for the process lifetime.
pub fn init(logs_dir: &Utf8Path, is_dev: bool) -> crate::Result<WorkerGuard> {
    todo!()
}

/// Installs the panic hook that logs before the default hook runs.
pub fn install_panic_hook() {
    todo!()
}
