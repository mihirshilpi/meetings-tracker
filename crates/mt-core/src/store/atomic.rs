//! Atomic file primitives and the disk guard (BACKEND-SPEC 1.1.6).
//!
//! Every file in a meeting folder is written through [`atomic_write`] (temp file in the same directory, fsync,
//! rename, fsync of the directory) except `transcript.jsonl`, which is an [`AppendLog`] with an fsync per line.
//!
//! Writes that repeat all through a recording (transcript lines, the journal heartbeat, `frames.json`) use
//! [`Durability::Barrier`]; see there for what that costs and what it still guarantees.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use camino::{Utf8Path, Utf8PathBuf};

use super::layout::TMP_FILE_PREFIX;
use crate::{Error, Result};

pub use crate::consts::{DISK_FULL_BYTES, DISK_LOW_BYTES};

/// Wraps an `io::Error` with the path it happened on.
pub(crate) fn io_err(path: &Utf8Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        source,
    }
}

/// Wraps a `serde_json::Error` with the path it happened on.
pub(crate) fn json_err(path: &Utf8Path, source: serde_json::Error) -> Error {
    Error::Json {
        path: path.to_owned(),
        source,
    }
}

/// How hard a write is pushed towards the disk.
///
/// On macOS `File::sync_all` and `File::sync_data` are `F_FULLFSYNC`: the drive empties its whole write cache,
/// which takes tens of milliseconds and keeps the SSD controller awake. A recording used to do that for every
/// transcript line, twice for every journal heartbeat (file and directory) and twice for every kept frame.
/// `Barrier` is `F_BARRIERFSYNC`: the data reaches the drive and is ordered before every later write, without the
/// cache flush. After an app crash or a kernel panic nothing is lost either way; after a sudden power cut a
/// `Barrier` write may be missing, but the file is still the old or the new version, never a mix. Everywhere but
/// macOS both levels are `fdatasync`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Durability {
    /// Survives a power cut once the call returns. For files written once or rarely (`meeting.json`, the final
    /// transcript, settings).
    Full,
    /// Survives a crash at once and a power cut shortly after. For the writes a recording repeats.
    Barrier,
}

/// Syncs `file` at the given level.
pub fn sync_file(file: &File, durability: Durability) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    if durability == Durability::Barrier {
        use std::os::fd::AsRawFd;
        // SAFETY: `fcntl` on a descriptor this `File` owns for the whole call; F_BARRIERFSYNC takes no argument.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_BARRIERFSYNC) } != -1 {
            return Ok(());
        }
        // Not every volume supports it (network shares, some external disks): fall through to the full sync.
    }
    match durability {
        Durability::Full => file.sync_all(),
        Durability::Barrier => file.sync_data(),
    }
}

/// `<path>.tmp-<pid>-<6 random>`: unique per process and call, and matched by the stale-temp purge
/// (`journal::purge_stale_tmp_files`), which looks for [`TMP_FILE_PREFIX`] in the file name.
fn tmp_path_for(path: &Utf8Path) -> Utf8PathBuf {
    let name = path.file_name().unwrap_or("file");
    let tmp_name = format!(
        "{name}{TMP_FILE_PREFIX}{}-{}",
        std::process::id(),
        crate::ids::shortid()
    );
    path.with_file_name(tmp_name)
}

/// Write bytes to `<path>.tmp-<6 random>` in the same directory, fsync file, rename over `path`, fsync directory.
///
/// A crash at any point leaves either the old file or the new file at `path`, never a mix; at worst a stray temp
/// file remains, which recovery deletes. The parent directory must exist.
pub fn atomic_write(path: &Utf8Path, bytes: &[u8]) -> Result<()> {
    atomic_write_with(path, bytes, Durability::Full)
}

/// [`atomic_write`] at a chosen [`Durability`]. The crash guarantee (old file or new file, never a mix) holds at
/// both levels.
pub fn atomic_write_with(path: &Utf8Path, bytes: &[u8], durability: Durability) -> Result<()> {
    let tmp = tmp_path_for(path);
    let write_tmp = || -> io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        sync_file(&f, durability)
    };
    if let Err(e) = write_tmp() {
        // Best effort: the temp file may not exist if `open` failed.
        let _ = std::fs::remove_file(&tmp);
        return Err(io_err(&tmp, e));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io_err(path, e));
    }
    let dir = match path.parent() {
        Some(dir) if !dir.as_str().is_empty() => dir,
        _ => Utf8Path::new("."),
    };
    fsync_dir_with(dir, durability)
}

/// Pretty JSON with a trailing newline, through `atomic_write`.
pub fn atomic_write_json<T: serde::Serialize>(path: &Utf8Path, value: &T) -> Result<()> {
    atomic_write_json_with(path, value, Durability::Full)
}

/// [`atomic_write_json`] at a chosen [`Durability`].
pub fn atomic_write_json_with<T: serde::Serialize>(
    path: &Utf8Path,
    value: &T,
    durability: Durability,
) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|e| json_err(path, e))?;
    bytes.push(b'\n');
    atomic_write_with(path, &bytes, durability)
}

/// Reads and parses a JSON file. `Ok(None)` when the file does not exist.
pub(crate) fn read_json_opt<T: serde::de::DeserializeOwned>(path: &Utf8Path) -> Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| json_err(path, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(path, e)),
    }
}

/// Removes a file, treating "not found" as success, then fsyncs the parent so the removal is durable.
pub(crate) fn remove_file_durable(path: &Utf8Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_err(path, e)),
    }
    match path.parent() {
        Some(dir) if !dir.as_str().is_empty() => fsync_dir(dir),
        _ => Ok(()),
    }
}

/// The file an [`AppendLog`] writes through. Implemented by [`File`]; tests wrap it to inject failures (a disk that
/// fills up halfway through a record) without needing a tiny filesystem.
pub trait LogFile: Send {
    /// Current length in bytes.
    fn log_len(&self) -> io::Result<u64>;
    /// Writes the whole buffer at the end of the file (the file is opened for appending).
    fn log_write(&mut self, buf: &[u8]) -> io::Result<()>;
    /// Full sync ([`Durability::Full`]).
    fn log_sync(&mut self) -> io::Result<()>;
    /// Cheap sync ([`Durability::Barrier`]); the full one unless the file knows better.
    fn log_sync_barrier(&mut self) -> io::Result<()> {
        self.log_sync()
    }
    /// Truncates (or extends) the file to `len` bytes.
    fn log_set_len(&mut self, len: u64) -> io::Result<()>;
}

impl LogFile for File {
    fn log_len(&self) -> io::Result<u64> {
        self.metadata().map(|m| m.len())
    }
    fn log_write(&mut self, buf: &[u8]) -> io::Result<()> {
        Write::write_all(self, buf)
    }
    fn log_sync(&mut self) -> io::Result<()> {
        File::sync_data(self)
    }
    fn log_sync_barrier(&mut self) -> io::Result<()> {
        sync_file(self, Durability::Barrier)
    }
    fn log_set_len(&mut self, len: u64) -> io::Result<()> {
        File::set_len(self, len)
    }
}

/// Append-only writer with a sync per record. Opens O_APPEND; `append_line` writes `line + "\n"` and syncs the file.
///
/// The per-record sync is [`Durability::Barrier`]; a [`Durability::Full`] one replaces it once every
/// [`APPEND_FULL_SYNC_EVERY`], and [`AppendLog::sync_full`] (also run on drop) does one on demand. So a crash
/// loses nothing, and a power cut loses at most the records of the last `APPEND_FULL_SYNC_EVERY`.
///
/// A record that fails part-way (disk full mid-write, a failed fsync) is cut off again before the error is
/// returned, so the file still ends on a record boundary and the next append does not run into torn bytes. If even
/// that truncation fails, the next append retries it first and refuses to write until it succeeds.
pub struct AppendLog {
    file: Box<dyn LogFile>,
    path: Utf8PathBuf,
    /// Length of the file's last good record boundary, set while a failed append's bytes may still be on disk.
    repair_to: Option<u64>,
    /// When the last full sync ran.
    last_full_sync: Instant,
    /// Records were appended since the last full sync.
    dirty: bool,
}

/// Longest stretch of appended records that only had barrier syncs.
pub const APPEND_FULL_SYNC_EVERY: Duration = Duration::from_secs(30);

impl AppendLog {
    /// Creates if missing.
    pub fn open(path: &Utf8Path) -> Result<Self> {
        let existed = path.exists();
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .map_err(|e| io_err(path, e))?;
        if !existed {
            // Make the new directory entry durable before the first record relies on it.
            if let Some(dir) = path.parent().filter(|d| !d.as_str().is_empty()) {
                fsync_dir(dir)?;
            }
        }
        Ok(Self::with_file(path, Box::new(file)))
    }

    /// An append log over an already open file (`path` is only used in errors). The file must be in append mode.
    pub fn with_file(path: &Utf8Path, file: Box<dyn LogFile>) -> Self {
        Self {
            file,
            path: path.to_owned(),
            repair_to: None,
            last_full_sync: Instant::now(),
            dirty: false,
        }
    }

    /// Pushes everything appended so far through a full sync. No-op when nothing is pending.
    pub fn sync_full(&mut self) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        self.file.log_sync().map_err(|e| io_err(&self.path, e))?;
        self.dirty = false;
        self.last_full_sync = Instant::now();
        Ok(())
    }

    /// Cuts the file back to `len` and makes that durable.
    fn truncate_to(&mut self, len: u64) -> io::Result<()> {
        self.file.log_set_len(len)?;
        self.file.log_sync()
    }

    /// Appends one record. `line` must not contain a newline (that would split the record).
    pub fn append_line(&mut self, line: &str) -> Result<()> {
        if line.contains('\n') {
            return Err(io_err(
                &self.path,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "append_line: record contains a newline",
                ),
            ));
        }
        if let Some(len) = self.repair_to {
            // An earlier append failed and its torn bytes could not be removed then: remove them first.
            self.truncate_to(len).map_err(|e| io_err(&self.path, e))?;
            self.repair_to = None;
        }
        let before = self.file.log_len().map_err(|e| io_err(&self.path, e))?;
        let mut buf = Vec::with_capacity(line.len() + 1);
        buf.extend_from_slice(line.as_bytes());
        buf.push(b'\n');
        // One write call per record so a crash tears at most this record.
        let full = self.last_full_sync.elapsed() >= APPEND_FULL_SYNC_EVERY;
        let written = self.file.log_write(&buf).and_then(|()| {
            if full {
                self.file.log_sync()
            } else {
                self.file.log_sync_barrier()
            }
        });
        if let Err(e) = written {
            match self.truncate_to(before) {
                Ok(()) => {
                    tracing::warn!(path = %self.path, error = %e, "append failed; partial record removed")
                }
                Err(te) => {
                    tracing::error!(path = %self.path, error = %e, truncate_error = %te, "append failed and the partial record could not be removed yet");
                    self.repair_to = Some(before);
                }
            }
            return Err(io_err(&self.path, e));
        }
        if full {
            self.dirty = false;
            self.last_full_sync = Instant::now();
        } else {
            self.dirty = true;
        }
        Ok(())
    }

    /// Current file length in bytes.
    pub fn len_bytes(&self) -> Result<u64> {
        self.file.log_len().map_err(|e| io_err(&self.path, e))
    }

    /// The file this log appends to.
    pub fn path(&self) -> &Utf8Path {
        &self.path
    }
}

impl Drop for AppendLog {
    fn drop(&mut self) {
        if let Err(e) = self.sync_full() {
            tracing::warn!(path = %self.path, error = %e, "append log: final sync failed");
        }
    }
}

/// Reads a jsonl file tolerating a torn last line (returns records parsed so far plus `truncated_tail: bool`).
///
/// A final line that does not parse is the torn tail (a crash mid-append) and sets the flag. An unparseable line
/// in the middle of the file is skipped with a warning (it cannot be a crash artefact; it is corruption).
pub fn read_jsonl_tolerant<T: serde::de::DeserializeOwned>(
    path: &Utf8Path,
) -> Result<(Vec<T>, bool)> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|mut f| f.read_to_end(&mut bytes))
        .map_err(|e| io_err(path, e))?;
    Ok(parse_jsonl_tolerant(path, &bytes))
}

pub(crate) fn parse_jsonl_tolerant<T: serde::de::DeserializeOwned>(
    path: &Utf8Path,
    bytes: &[u8],
) -> (Vec<T>, bool) {
    let mut records = Vec::new();
    let mut torn = false;
    let lines: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
    let last_idx = lines.len().saturating_sub(1);
    for (i, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_slice::<T>(trimmed) {
            Ok(v) => records.push(v),
            Err(e) => {
                // The last non-empty line is the tail: either the unterminated remainder or the final record.
                let is_tail =
                    i == last_idx || lines[i + 1..].iter().all(|l| l.trim_ascii().is_empty());
                if is_tail {
                    tracing::warn!(%path, line = i + 1, error = %e, "jsonl: dropping torn tail");
                    torn = true;
                } else {
                    tracing::warn!(%path, line = i + 1, error = %e, "jsonl: skipping corrupt line");
                }
            }
        }
    }
    (records, torn)
}

/// fsyncs a directory so renames and creations inside it are durable. A no-op where directories cannot be opened
/// for syncing (non-unix).
pub fn fsync_dir(dir: &Utf8Path) -> Result<()> {
    fsync_dir_with(dir, Durability::Full)
}

/// [`fsync_dir`] at a chosen [`Durability`].
pub fn fsync_dir_with(dir: &Utf8Path, durability: Durability) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)
            .and_then(|d| match durability {
                Durability::Full => d.sync_all(),
                Durability::Barrier => sync_file(&d, durability),
            })
            .map_err(|e| io_err(dir, e))
    }
    #[cfg(not(unix))]
    {
        let _ = (dir, durability);
        Ok(())
    }
}

/// `fs2::available_space` on `path`, or on its nearest existing ancestor when `path` does not exist yet.
pub(crate) fn available_space(path: &Utf8Path) -> Result<u64> {
    let mut probe: &Utf8Path = path;
    loop {
        if probe.exists() {
            return fs2::available_space(probe).map_err(|e| io_err(probe, e));
        }
        match probe.parent() {
            Some(p) if !p.as_str().is_empty() => probe = p,
            _ => {
                return Err(io_err(
                    path,
                    io::Error::new(io::ErrorKind::NotFound, "no existing ancestor"),
                ));
            }
        }
    }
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

    /// A guard for the filesystem holding `root`; the first `check` queries it.
    pub fn new(root: camino::Utf8PathBuf) -> Self {
        Self {
            root,
            last_check: None,
            last_free: u64::MAX,
        }
    }

    /// `Ok(free_bytes)` or `Err(Error::DiskFull)`.
    ///
    /// Queries the filesystem only when the cached value is older than [`Self::CHECK_INTERVAL_MS`]. If the query
    /// itself fails the previous value is kept (a failing `statvfs` must not stop a recording).
    pub fn check(&mut self, now: std::time::Instant) -> Result<u64> {
        let due = self.last_check.is_none_or(|last| {
            now.saturating_duration_since(last) >= Duration::from_millis(Self::CHECK_INTERVAL_MS)
        });
        if due {
            match available_space(&self.root) {
                Ok(free) => self.last_free = free,
                Err(e) => {
                    tracing::warn!(root = %self.root, error = %e, "disk guard: free-space query failed")
                }
            }
            self.last_check = Some(now);
        }
        self.evaluate()
    }

    /// Records a free-space reading taken elsewhere (tests, or a caller that already ran `statvfs`).
    pub fn observe(&mut self, now: Instant, free_bytes: u64) -> Result<u64> {
        self.last_check = Some(now);
        self.last_free = free_bytes;
        self.evaluate()
    }

    /// The last known free byte count (`u64::MAX` before the first check).
    pub fn last_free(&self) -> u64 {
        self.last_free
    }

    fn evaluate(&self) -> Result<u64> {
        if self.last_free < DISK_FULL_BYTES {
            Err(Error::DiskFull {
                path: self.root.clone(),
                free_bytes: self.last_free,
            })
        } else {
            Ok(self.last_free)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that fails like a disk filling up: the `fail_at`-th write lands only half its bytes, then errors;
    /// `truncate_fails` makes the first `set_len` fail too.
    struct FullDisk {
        inner: File,
        writes: u32,
        fail_at: u32,
        truncate_fails: u32,
    }

    impl LogFile for FullDisk {
        fn log_len(&self) -> io::Result<u64> {
            self.inner.log_len()
        }
        fn log_write(&mut self, buf: &[u8]) -> io::Result<()> {
            self.writes += 1;
            if self.writes == self.fail_at {
                Write::write_all(&mut self.inner, &buf[..buf.len() / 2])?;
                return Err(io::Error::from(io::ErrorKind::StorageFull));
            }
            Write::write_all(&mut self.inner, buf)
        }
        fn log_sync(&mut self) -> io::Result<()> {
            self.inner.sync_data()
        }
        fn log_set_len(&mut self, len: u64) -> io::Result<()> {
            if self.truncate_fails > 0 {
                self.truncate_fails -= 1;
                return Err(io::Error::from(io::ErrorKind::StorageFull));
            }
            self.inner.set_len(len)
        }
    }

    fn full_disk_log(path: &Utf8Path, fail_at: u32, truncate_fails: u32) -> AppendLog {
        let inner = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .expect("open");
        AppendLog::with_file(
            path,
            Box::new(FullDisk {
                inner,
                writes: 0,
                fail_at,
                truncate_fails,
            }),
        )
    }

    #[test]
    fn failed_append_is_cut_off_so_the_next_one_starts_clean() {
        let (_d, dir) = tmpdir();
        let p = dir.join("t.jsonl");
        let mut log = full_disk_log(&p, 2, 0);
        log.append_line(r#"{"a":1}"#).expect("first");
        let e = log
            .append_line(r#"{"a":2,"pad":"xxxxxxxxxxxx"}"#)
            .expect_err("disk full");
        assert!(
            matches!(&e, Error::Io { source, .. } if source.kind() == io::ErrorKind::StorageFull)
        );
        assert_eq!(std::fs::read_to_string(&p).expect("read"), "{\"a\":1}\n");
        log.append_line(r#"{"a":3}"#)
            .expect("after space was freed");
        let (vals, torn) = read_jsonl_tolerant::<serde_json::Value>(&p).expect("read");
        assert!(!torn);
        assert_eq!(
            vals,
            vec![serde_json::json!({"a":1}), serde_json::json!({"a":3})]
        );
    }

    #[test]
    fn torn_bytes_that_could_not_be_cut_are_cut_before_the_next_append() {
        let (_d, dir) = tmpdir();
        let p = dir.join("t.jsonl");
        let mut log = full_disk_log(&p, 2, 1);
        log.append_line(r#"{"a":1}"#).expect("first");
        log.append_line(r#"{"a":2,"pad":"xxxxxxxxxxxx"}"#)
            .expect_err("disk full");
        assert_ne!(
            std::fs::read_to_string(&p).expect("read"),
            "{\"a\":1}\n",
            "torn bytes left for now"
        );
        log.append_line(r#"{"a":3}"#)
            .expect("repairs, then appends");
        assert_eq!(
            std::fs::read_to_string(&p).expect("read"),
            "{\"a\":1}\n{\"a\":3}\n"
        );
    }

    fn tmpdir() -> (tempfile::TempDir, Utf8PathBuf) {
        let d = tempfile::tempdir().expect("tempdir");
        let p = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        (d, p)
    }

    /// Counts the two kinds of sync.
    struct CountingLog {
        inner: File,
        full: std::sync::Arc<std::sync::atomic::AtomicU32>,
        barrier: std::sync::Arc<std::sync::atomic::AtomicU32>,
    }

    impl LogFile for CountingLog {
        fn log_len(&self) -> io::Result<u64> {
            self.inner.log_len()
        }
        fn log_write(&mut self, buf: &[u8]) -> io::Result<()> {
            Write::write_all(&mut self.inner, buf)
        }
        fn log_sync(&mut self) -> io::Result<()> {
            self.full.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn log_sync_barrier(&mut self) -> io::Result<()> {
            self.barrier
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn log_set_len(&mut self, len: u64) -> io::Result<()> {
            self.inner.set_len(len)
        }
    }

    #[test]
    fn append_log_uses_barrier_syncs_and_a_full_one_on_demand_and_on_drop() {
        use std::sync::atomic::Ordering::SeqCst;
        let d = tempfile::tempdir().expect("tempdir");
        let p = Utf8PathBuf::from_path_buf(d.path().join("t.jsonl")).expect("utf8");
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&p)
            .expect("open");
        let full = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let barrier = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let mut log = AppendLog::with_file(
            &p,
            Box::new(CountingLog {
                inner: file,
                full: full.clone(),
                barrier: barrier.clone(),
            }),
        );
        log.sync_full().expect("nothing pending");
        assert_eq!(full.load(SeqCst), 0);
        for i in 0..20 {
            log.append_line(&format!("{{\"n\":{i}}}")).expect("append");
        }
        assert_eq!((barrier.load(SeqCst), full.load(SeqCst)), (20, 0));
        log.sync_full().expect("sync");
        log.sync_full().expect("second is a no-op");
        assert_eq!(full.load(SeqCst), 1);
        // Once the interval has passed, the record's own sync is the full one.
        log.last_full_sync = Instant::now() - APPEND_FULL_SYNC_EVERY;
        log.append_line("{}").expect("append");
        assert_eq!((barrier.load(SeqCst), full.load(SeqCst)), (20, 2));
        log.append_line("{}").expect("append");
        drop(log);
        assert_eq!((barrier.load(SeqCst), full.load(SeqCst)), (21, 3));
        assert_eq!(
            std::fs::read_to_string(&p).expect("read").lines().count(),
            22
        );
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_tmp() {
        let (_d, dir) = tmpdir();
        let p = dir.join("a.json");
        atomic_write(&p, b"one").expect("write 1");
        atomic_write(&p, b"two").expect("write 2");
        assert_eq!(std::fs::read(&p).expect("read"), b"two");
        let names: Vec<_> = std::fs::read_dir(&dir)
            .expect("ls")
            .map(|e| e.expect("entry").file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
    }

    #[test]
    fn crash_between_tmp_and_rename_keeps_old_file() {
        let (_d, dir) = tmpdir();
        let p = dir.join("meeting.json");
        atomic_write(&p, b"old").expect("write");
        // Simulate a crash: the temp file was written but the process died before the rename.
        let tmp = tmp_path_for(&p);
        std::fs::write(&tmp, b"new-but-never-renamed").expect("tmp");
        assert_eq!(std::fs::read(&p).expect("read"), b"old");
        assert!(tmp.file_name().expect("name").contains(TMP_FILE_PREFIX));
        // A later write still succeeds and the stray temp is independent.
        atomic_write(&p, b"newer").expect("write");
        assert_eq!(std::fs::read(&p).expect("read"), b"newer");
    }

    #[test]
    fn atomic_write_json_pretty_trailing_newline() {
        let (_d, dir) = tmpdir();
        let p = dir.join("x.json");
        atomic_write_json(&p, &serde_json::json!({"a": 1})).expect("write");
        let s = std::fs::read_to_string(&p).expect("read");
        assert_eq!(s, "{\n  \"a\": 1\n}\n");
    }

    #[test]
    fn append_log_appends_lines() {
        let (_d, dir) = tmpdir();
        let p = dir.join("t.jsonl");
        let mut log = AppendLog::open(&p).expect("open");
        log.append_line("{\"n\":1}").expect("append");
        log.append_line("{\"n\":2}").expect("append");
        assert_eq!(log.len_bytes().expect("len"), 16);
        assert!(log.append_line("a\nb").is_err());
        drop(log);
        let mut log = AppendLog::open(&p).expect("reopen");
        log.append_line("{\"n\":3}").expect("append");
        let (v, torn): (Vec<serde_json::Value>, bool) = read_jsonl_tolerant(&p).expect("read");
        assert_eq!(v.len(), 3);
        assert!(!torn);
    }

    #[test]
    fn jsonl_drops_exactly_one_torn_tail() {
        let (_d, dir) = tmpdir();
        let p = dir.join("t.jsonl");
        std::fs::write(&p, "{\"n\":1}\n{\"n\":2}\n{\"n\":3, \"tex").expect("write");
        let (v, torn): (Vec<serde_json::Value>, bool) = read_jsonl_tolerant(&p).expect("read");
        assert_eq!(v.len(), 2);
        assert!(torn);

        // Corruption in the middle is skipped but is not a torn tail.
        std::fs::write(&p, "{\"n\":1}\ngarbage\n{\"n\":3}\n").expect("write");
        let (v, torn): (Vec<serde_json::Value>, bool) = read_jsonl_tolerant(&p).expect("read");
        assert_eq!(v.len(), 2);
        assert!(!torn);

        // A complete final record without its newline is kept.
        std::fs::write(&p, "{\"n\":1}\n{\"n\":2}").expect("write");
        let (v, torn): (Vec<serde_json::Value>, bool) = read_jsonl_tolerant(&p).expect("read");
        assert_eq!(v.len(), 2);
        assert!(!torn);
    }

    #[test]
    fn disk_guard_caches_and_trips() {
        let (_d, dir) = tmpdir();
        let mut g = DiskGuard::new(dir.join("not-yet-created"));
        let t0 = Instant::now();
        let free = g.check(t0).expect("real disk has space");
        assert!(free > 0);
        assert!(g.observe(t0, DISK_FULL_BYTES - 1).is_err());
        // Within the interval the cached (full) value is reused.
        assert!(matches!(
            g.check(t0 + Duration::from_millis(100)),
            Err(Error::DiskFull { .. })
        ));
        // After the interval the real value comes back.
        assert!(
            g.check(t0 + Duration::from_millis(DiskGuard::CHECK_INTERVAL_MS))
                .is_ok()
        );
    }
}
