//! `get_storage` computation (du of meetings/, cached 30 s) and disk thresholds (BACKEND-SPEC 1.5, 4.1, 3.6).

use std::time::{Duration, Instant};

use camino::Utf8Path;
use mt_core::ipc::Storage;
use mt_core::paths::AppPaths;
use mt_core::store::dir_size;
use mt_core::store::layout::{AUDIO_DIR, FRAMES_DIR};

use crate::consts::{DISK_FULL_BYTES, DISK_LOW_BYTES, DISK_RESUME_BYTES, STORAGE_CACHE_MS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskLevel {
    Ok,
    /// < DISK_LOW_BYTES: snapshots paused until > DISK_RESUME_BYTES.
    Low,
    /// < DISK_FULL_BYTES: stop(DiskFull).
    Full,
}

/// Hysteresis: `Low` persists until free space exceeds `DISK_RESUME_BYTES`.
pub fn disk_level(free_bytes: u64, previous: DiskLevel) -> DiskLevel {
    let recovering = previous != DiskLevel::Ok && free_bytes <= DISK_RESUME_BYTES;
    if free_bytes < DISK_FULL_BYTES {
        DiskLevel::Full
    } else if free_bytes < DISK_LOW_BYTES || recovering {
        DiskLevel::Low
    } else {
        DiskLevel::Ok
    }
}

/// Walks `meetings/` and classifies bytes: `frames/` → snapshots, `audio/` → audio, everything else (meeting.json,
/// transcripts, journals) → transcripts. `used_bytes` also counts `meetings.sqlite`.
pub fn compute(paths: &AppPaths) -> crate::Result<Storage> {
    let free_bytes = match paths.free_bytes() {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(root = %paths.storage_root, error = %e, "storage: free-space query failed");
            0
        }
    };
    let mut snapshots = 0u64;
    let mut audio = 0u64;
    let mut transcripts = 0u64;
    match paths.meetings_dir.read_dir_utf8() {
        Ok(rd) => {
            for entry in rd.flatten() {
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_file() {
                    transcripts += entry.metadata().map(|m| m.len()).unwrap_or(0);
                    continue;
                }
                if !ft.is_dir() {
                    continue;
                }
                let (s, a, t) = classify_meeting(entry.path());
                snapshots += s;
                audio += a;
                transcripts += t;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(mt_core::Error::Io {
                path: paths.meetings_dir.clone(),
                source: e,
            }
            .into());
        }
    }
    let db = file_len(&paths.db_path)
        + file_len(&paths.db_path.with_extension("sqlite-wal"))
        + file_len(&paths.db_path.with_extension("sqlite-shm"));
    Ok(Storage {
        location: paths.storage_root.to_string(),
        used_bytes: snapshots + audio + transcripts + db,
        free_bytes,
        snapshots_bytes: snapshots,
        transcripts_bytes: transcripts,
        audio_bytes: audio,
    })
}

fn file_len(p: &Utf8Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

/// `(snapshots, audio, other)` bytes of one meeting folder.
fn classify_meeting(dir: &Utf8Path) -> (u64, u64, u64) {
    let mut snapshots = 0;
    let mut audio = 0;
    let mut other = 0;
    let Ok(rd) = dir.read_dir_utf8() else {
        return (0, 0, 0);
    };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            let size = dir_size(e.path());
            match e.file_name() {
                FRAMES_DIR => snapshots += size,
                AUDIO_DIR => audio += size,
                _ => other += size,
            }
        } else if ft.is_file() {
            other += e.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    (snapshots, audio, other)
}

/// `get_storage` cache: the du walk runs at most once per 30 s per storage root.
#[derive(Debug, Default)]
pub struct StorageCache {
    entry: parking_lot::Mutex<Option<(Instant, String, Storage)>>,
}

impl StorageCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cached value when fresh and for the same root; free bytes are always re-read (cheap `statvfs`).
    pub fn get(&self, paths: &AppPaths, now: Instant) -> crate::Result<Storage> {
        if let Some((at, root, cached)) = self.entry.lock().as_ref()
            && *root == paths.storage_root.as_str()
            && now.saturating_duration_since(*at) < Duration::from_millis(STORAGE_CACHE_MS)
        {
            let mut s = cached.clone();
            if let Ok(free) = paths.free_bytes() {
                s.free_bytes = free;
            }
            return Ok(s);
        }
        let fresh = compute(paths)?;
        *self.entry.lock() = Some((now, paths.storage_root.to_string(), fresh.clone()));
        Ok(fresh)
    }

    /// Drops the cached value (a meeting finished or was deleted).
    pub fn invalidate(&self) {
        *self.entry.lock() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;

    #[test]
    fn thresholds_with_hysteresis() {
        use DiskLevel::*;
        assert_eq!(disk_level(10 * GB, Ok), Ok);
        assert_eq!(disk_level(2 * GB - 1, Ok), Low);
        assert_eq!(disk_level(2 * GB + 1, Low), Low, "stays low below 2.5 GiB");
        assert_eq!(disk_level(DISK_RESUME_BYTES, Low), Low);
        assert_eq!(disk_level(DISK_RESUME_BYTES + 1, Low), Ok);
        assert_eq!(disk_level(2 * GB + 1, Ok), Ok);
        assert_eq!(disk_level(DISK_FULL_BYTES - 1, Ok), Full);
        assert_eq!(disk_level(DISK_FULL_BYTES, Full), Low);
        assert_eq!(disk_level(3 * GB, Full), Ok);
    }

    #[test]
    fn compute_classifies_bytes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");
        let paths = AppPaths::for_root(&root);
        let m = paths.meetings_dir.join("2026-10-31T14-02-11Z-k3m9qa");
        std::fs::create_dir_all(m.join("frames/thumbs")).expect("mkdir");
        std::fs::create_dir_all(m.join("audio")).expect("mkdir");
        std::fs::write(m.join("frames/frame-000001000.jpg"), vec![0u8; 100]).expect("w");
        std::fs::write(m.join("frames/thumbs/frame-000001000.jpg"), vec![0u8; 10]).expect("w");
        std::fs::write(m.join("audio/system.wav"), vec![0u8; 1000]).expect("w");
        std::fs::write(m.join("meeting.json"), vec![0u8; 7]).expect("w");
        std::fs::write(m.join("transcript.jsonl"), vec![0u8; 3]).expect("w");
        let s = compute(&paths).expect("compute");
        assert_eq!(s.snapshots_bytes, 110);
        assert_eq!(s.audio_bytes, 1000);
        assert_eq!(s.transcripts_bytes, 10);
        assert_eq!(s.used_bytes, 1120);
        assert_eq!(s.location, root.as_str());

        let cache = StorageCache::new();
        let now = Instant::now();
        assert_eq!(cache.get(&paths, now).expect("get").used_bytes, 1120);
        std::fs::write(m.join("audio/mic.wav"), vec![0u8; 5]).expect("w");
        assert_eq!(cache.get(&paths, now).expect("cached").used_bytes, 1120);
        cache.invalidate();
        assert_eq!(cache.get(&paths, now).expect("fresh").used_bytes, 1125);
    }

    #[test]
    fn missing_meetings_dir_is_empty() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8PathBuf::from_path_buf(tmp.path().join("nope")).expect("utf8");
        let s = compute(&AppPaths::for_root(&root)).expect("compute");
        assert_eq!(s.used_bytes, 0);
    }
}
