//! Atomic file primitives and the disk guard (BACKEND-SPEC 1.1.6).

use std::fs::File;

use camino::Utf8Path;

use crate::Result;

pub use crate::consts::{DISK_FULL_BYTES, DISK_LOW_BYTES};

/// Write bytes to `<path>.tmp-<6 random>` in the same directory, fsync file, rename over `path`, fsync directory.
pub fn atomic_write(path: &Utf8Path, bytes: &[u8]) -> Result<()> {
    todo!()
}

/// Pretty JSON with a trailing newline, through `atomic_write`.
pub fn atomic_write_json<T: serde::Serialize>(path: &Utf8Path, value: &T) -> Result<()> {
    todo!()
}

/// Append-only writer with fsync per record. Opens O_APPEND; `append_line` writes `line + "\n"` and fsyncs the file.
pub struct AppendLog {
    file: File,
}

impl AppendLog {
    /// Creates if missing.
    pub fn open(path: &Utf8Path) -> Result<Self> {
        todo!()
    }

    pub fn append_line(&mut self, line: &str) -> Result<()> {
        todo!()
    }

    pub fn len_bytes(&self) -> Result<u64> {
        todo!()
    }
}

/// Reads a jsonl file tolerating a torn last line (returns records parsed so far plus `truncated_tail: bool`).
pub fn read_jsonl_tolerant<T: serde::de::DeserializeOwned>(
    path: &Utf8Path,
) -> Result<(Vec<T>, bool)> {
    todo!()
}

pub fn fsync_dir(dir: &Utf8Path) -> Result<()> {
    todo!()
}

/// Every writer checks free space at most once per 5 s (cached) and returns `Error::DiskFull` below `DISK_FULL_BYTES`.
#[derive(Debug)]
pub struct DiskGuard {
    root: camino::Utf8PathBuf,
    last_check: Option<std::time::Instant>,
    last_free: u64,
}

impl DiskGuard {
    pub const CHECK_INTERVAL_MS: u64 = 5_000;

    pub fn new(root: camino::Utf8PathBuf) -> Self {
        Self {
            root,
            last_check: None,
            last_free: u64::MAX,
        }
    }

    /// `Ok(free_bytes)` or `Err(Error::DiskFull)`.
    pub fn check(&mut self, now: std::time::Instant) -> Result<u64> {
        todo!()
    }
}
