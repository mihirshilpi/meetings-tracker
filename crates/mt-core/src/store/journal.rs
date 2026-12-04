//! Recording/processing journals, the active pointer and the recovery scan (BACKEND-SPEC 1.1.12, 5.7, 5.8).

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};

use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::atomic::{
    Durability, atomic_write_json, atomic_write_json_with, io_err, read_json_opt,
    remove_file_durable,
};
use super::layout::{
    ACTIVE_JSON, FRAMES_DIR, FRAMES_JSON, MEETING_JSON, PROCESSING_JOURNAL, RECORDING_JOURNAL,
    TRANSCRIPT_JSONL, is_tmp_file_name,
};
use super::meeting_json::{MeetingJson, StreamsSeen};
use crate::ids::{CallId, MeetingId};
use crate::index::Index;
use crate::ipc::{App, ProcessingStage};
use crate::paths::AppPaths;
use crate::{Error, Result};

pub const JOURNAL_SCHEMA_VERSION: u32 = 1;
pub use crate::consts::JOURNAL_HEARTBEAT_MS;

/// `.recording.json`: what a crashed recording needs to be finished at the next launch (BACKEND-SPEC 5.7).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordingJournal {
    pub schema_version: u32,
    pub meeting_id: MeetingId,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
    pub app: App,
    pub call_id: Option<CallId>,
    pub state: JournalState,
    /// Rewritten every `JOURNAL_HEARTBEAT_MS`.
    pub last_heartbeat: DateTime<Utc>,
    /// max(offset+duration) flushed so far.
    pub last_segment_offset_ms: u64,
    /// Data bytes written so far (for header repair).
    pub system_wav_bytes: u64,
    pub mic_wav_bytes: u64,
    pub streams: StreamsSeen,
}

/// Recording phase at the last heartbeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalState {
    Recording,
    Grace,
    Finishing,
}

/// `.processing.json`: `{stage, started_at, attempt}`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProcessingJournal {
    pub stage: ProcessingStage,
    pub started_at: DateTime<Utc>,
    pub attempt: u32,
}

/// `state/active.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActivePointer {
    pub meeting_id: MeetingId,
    pub pid: u32,
    pub started_at: DateTime<Utc>,
}

impl RecordingJournal {
    /// Atomic.
    pub fn write(&self, meeting_dir: &Utf8Path) -> Result<()> {
        atomic_write_json(&meeting_dir.join(RECORDING_JOURNAL), self)
    }

    /// The 5 s heartbeat: atomic, at [`Durability::Barrier`]. A heartbeat lost to a power cut leaves the one
    /// before it, which recovery handles like any other stale journal.
    pub fn write_heartbeat(&self, meeting_dir: &Utf8Path) -> Result<()> {
        atomic_write_json_with(
            &meeting_dir.join(RECORDING_JOURNAL),
            self,
            Durability::Barrier,
        )
    }

    /// `Ok(None)` when no journal exists; `Error::Json` when it cannot be parsed.
    pub fn read(meeting_dir: &Utf8Path) -> Result<Option<Self>> {
        read_json_opt(&meeting_dir.join(RECORDING_JOURNAL))
    }

    /// Idempotent: a missing journal is not an error.
    pub fn remove(meeting_dir: &Utf8Path) -> Result<()> {
        remove_file_durable(&meeting_dir.join(RECORDING_JOURNAL))
    }

    /// A journal for a recording that has just started (`state = recording`, heartbeat = `started_at`).
    pub fn start(
        meeting_id: MeetingId,
        pid: u32,
        started_at: DateTime<Utc>,
        app: App,
        call_id: Option<CallId>,
    ) -> Self {
        Self {
            schema_version: JOURNAL_SCHEMA_VERSION,
            meeting_id,
            pid,
            started_at,
            app,
            call_id,
            state: JournalState::Recording,
            last_heartbeat: started_at,
            last_segment_offset_ms: 0,
            system_wav_bytes: 0,
            mic_wav_bytes: 0,
            streams: StreamsSeen::default(),
        }
    }
}

/// A `.recording.json` whose heartbeat is older than this (or this far in the future: a clock change) is not being
/// written by a live recorder, whatever its pid says. The heartbeat is rewritten every 5 s; a stop can hold it for
/// up to about 40 s while the engines drain.
pub const JOURNAL_LIVE_WINDOW_SECS: i64 = 120;

impl RecordingJournal {
    /// True when another live process is plausibly recording this meeting: its pid runs, is not us, and the
    /// heartbeat is recent. A pid alone is not enough: after a crash or a reboot the pid is often reused by an
    /// unrelated process, and the meeting would then be skipped (never finished, never indexed) at every launch.
    pub fn is_live_elsewhere(&self, now: DateTime<Utc>, pid_alive: &dyn Fn(u32) -> bool) -> bool {
        // pid 0 means "unknown" (a rebuilt journal); never probe it, `kill(0, 0)` targets our own group.
        let fresh = (now - self.last_heartbeat).num_seconds().abs() <= JOURNAL_LIVE_WINDOW_SECS;
        self.pid != 0 && self.pid != std::process::id() && fresh && pid_alive(self.pid)
    }
}

impl ProcessingJournal {
    /// Atomic.
    pub fn write(&self, meeting_dir: &Utf8Path) -> Result<()> {
        atomic_write_json(&meeting_dir.join(PROCESSING_JOURNAL), self)
    }

    /// `Ok(None)` when no journal exists; `Error::Json` when it cannot be parsed.
    pub fn read(meeting_dir: &Utf8Path) -> Result<Option<Self>> {
        read_json_opt(&meeting_dir.join(PROCESSING_JOURNAL))
    }

    /// Idempotent: a missing journal is not an error.
    pub fn remove(meeting_dir: &Utf8Path) -> Result<()> {
        remove_file_durable(&meeting_dir.join(PROCESSING_JOURNAL))
    }
}

/// Recovery skips a processing stage once it has been attempted this many times (BACKEND-SPEC 5.7).
pub const MAX_PROCESSING_ATTEMPTS: u32 = 3;

impl ActivePointer {
    /// Atomic; creates `state/` when needed.
    pub fn write(&self, paths: &AppPaths) -> Result<()> {
        std::fs::create_dir_all(&paths.state_dir).map_err(|e| io_err(&paths.state_dir, e))?;
        atomic_write_json(&paths.state_dir.join(ACTIVE_JSON), self)
    }

    /// `Ok(None)` when no pointer exists. An unparseable pointer is logged and treated as absent (recovery scans
    /// every folder anyway).
    pub fn read(paths: &AppPaths) -> Result<Option<Self>> {
        let path = paths.state_dir.join(ACTIVE_JSON);
        match read_json_opt(&path) {
            Ok(v) => Ok(v),
            Err(Error::Json { source, .. }) => {
                tracing::warn!(%path, error = %source, "active pointer unreadable; ignoring");
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Idempotent.
    pub fn clear(paths: &AppPaths) -> Result<()> {
        remove_file_durable(&paths.state_dir.join(ACTIVE_JSON))
    }
}

/// One finding of [`scan_for_recovery`] (BACKEND-SPEC 5.8).
#[derive(Clone, Debug)]
pub enum RecoveryItem {
    /// .recording.json present and (pid dead or pid == ours after restart). Finish it.
    UnfinishedRecording {
        id: MeetingId,
        journal: RecordingJournal,
    },
    /// .processing.json present. Re-run processing from that stage.
    UnfinishedProcessing {
        id: MeetingId,
        stage: ProcessingStage,
        attempt: u32,
    },
    /// Folder exists, index row missing or stale (mtime newer). Reindex.
    Unindexed { id: MeetingId },
    /// Folder exists but meeting.json unreadable. Mark unreadable in index.
    Unreadable { id: MeetingId, reason: String },
    /// Index row exists but folder is gone. Delete row.
    Orphan { id: MeetingId },
}

/// Scans meetings_dir and the index. Pure listing; the Tauri crate acts on it (BACKEND-SPEC 3.4, 5.8).
///
/// Per meeting folder, in this order (first match wins):
/// 1. `.recording.json` present: pid alive, not this process and heartbeat recent → skipped (another instance records
///    it, [`RecordingJournal::is_live_elsewhere`]); otherwise `UnfinishedRecording`. An unparseable journal is rebuilt from `meeting.json` with pid 0 (dead).
/// 2. `.processing.json` present → `UnfinishedProcessing` (an unparseable one restarts at `finalising`, attempt 1).
/// 3. `meeting.json` missing or unparseable → `Unreadable` unless the index already marks it unreadable at the same
///    file mtime.
/// 4. No index row, or the row's `indexed_mtime` is older than the folder's files → `Unindexed`.
///
/// Then every index row whose folder is gone is `Orphan`. Items are sorted by meeting id within each kind, and
/// kinds come in the order above with orphans last. Hidden entries and names that are not valid ids are ignored.
pub fn scan_for_recovery(
    paths: &AppPaths,
    index: &Index,
    pid_alive: &dyn Fn(u32) -> bool,
) -> Result<Vec<RecoveryItem>> {
    let now = Utc::now();
    let rows: HashMap<MeetingId, (i64, bool)> = index
        .index_state()?
        .into_iter()
        .map(|(id, mtime, unreadable)| (id, (mtime, unreadable)))
        .collect();

    let mut recording = Vec::new();
    let mut processing = Vec::new();
    let mut unreadable = Vec::new();
    let mut unindexed = Vec::new();

    for (id, dir) in list_meeting_dirs(&paths.meetings_dir)? {
        match RecordingJournal::read(&dir) {
            Ok(Some(journal)) => {
                if journal.is_live_elsewhere(now, pid_alive) {
                    tracing::warn!(meeting = %id, pid = journal.pid, "recovery: another instance is recording; skipping");
                } else {
                    recording.push(RecoveryItem::UnfinishedRecording { id, journal });
                }
                continue;
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(meeting = %id, error = %e, "recovery: recording journal unreadable");
                match MeetingJson::read(&dir) {
                    Ok(m) => {
                        let journal = journal_from_meeting(&m);
                        recording.push(RecoveryItem::UnfinishedRecording { id, journal });
                    }
                    Err(me) => unreadable.push(RecoveryItem::Unreadable {
                        id,
                        reason: format!("recording journal and meeting.json unreadable: {me}"),
                    }),
                }
                continue;
            }
        }

        match ProcessingJournal::read(&dir) {
            Ok(Some(pj)) => {
                processing.push(RecoveryItem::UnfinishedProcessing {
                    id,
                    stage: pj.stage,
                    attempt: pj.attempt,
                });
                continue;
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(meeting = %id, error = %e, "recovery: processing journal unreadable; restarting at finalising");
                processing.push(RecoveryItem::UnfinishedProcessing {
                    id,
                    stage: ProcessingStage::Finalising,
                    attempt: 1,
                });
                continue;
            }
        }

        let mtime = folder_mtime_ns(&dir);
        let row = rows.get(&id).copied();
        match MeetingJson::read(&dir) {
            Err(e) => {
                let already = row.is_some_and(|(m, u)| u && m >= mtime);
                if !already {
                    let reason = match &e {
                        Error::Io { source, .. }
                            if source.kind() == std::io::ErrorKind::NotFound =>
                        {
                            "meeting.json is missing".to_owned()
                        }
                        other => other.to_string(),
                    };
                    unreadable.push(RecoveryItem::Unreadable { id, reason });
                }
            }
            Ok(_) => {
                let stale = row.is_none_or(|(m, u)| u || m < mtime);
                if stale {
                    unindexed.push(RecoveryItem::Unindexed { id });
                }
            }
        }
    }

    let mut orphans: Vec<RecoveryItem> = rows
        .keys()
        .filter(|id| !paths.meeting_dir(id).is_dir())
        .map(|id| RecoveryItem::Orphan { id: id.clone() })
        .collect();
    orphans.sort_by(|a, b| a.id().cmp(b.id()));

    let mut items = recording;
    items.extend(processing);
    items.extend(unreadable);
    items.extend(unindexed);
    items.extend(orphans);
    Ok(items)
}

impl RecoveryItem {
    /// The meeting this item is about.
    pub fn id(&self) -> &MeetingId {
        match self {
            RecoveryItem::UnfinishedRecording { id, .. }
            | RecoveryItem::UnfinishedProcessing { id, .. }
            | RecoveryItem::Unindexed { id }
            | RecoveryItem::Unreadable { id, .. }
            | RecoveryItem::Orphan { id } => id,
        }
    }
}

/// A best-effort journal for a folder whose `.recording.json` could not be parsed (pid 0 = not running).
fn journal_from_meeting(m: &MeetingJson) -> RecordingJournal {
    let duration = i64::try_from(m.duration_ms).unwrap_or(i64::MAX);
    let mut j = RecordingJournal::start(m.id.clone(), 0, m.started_at, m.app, m.call_id.clone());
    j.last_heartbeat = m.started_at + chrono::Duration::milliseconds(duration);
    j.last_segment_offset_ms = m.duration_ms;
    j.streams = m.streams;
    j
}

/// Valid meeting folders under `meetings_dir`, sorted by id. A missing `meetings_dir` is empty.
pub(crate) fn list_meeting_dirs(meetings_dir: &Utf8Path) -> Result<Vec<(MeetingId, Utf8PathBuf)>> {
    let rd = match meetings_dir.read_dir_utf8() {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_err(meetings_dir, e)),
    };
    let mut out = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| io_err(meetings_dir, e))?;
        let name = entry.file_name();
        if name.starts_with('.') {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if !is_dir {
            continue;
        }
        match MeetingId::parse(name) {
            Ok(id) if !id.is_test() => out.push((id, entry.path().to_owned())),
            _ => tracing::debug!(name, "recovery: ignoring non-meeting entry"),
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Max mtime (ns since the epoch) of `meeting.json`, `transcript.jsonl` and `frames/frames.json`; 0 when none exist.
/// This is the `indexed_mtime` the index stores and recovery compares against (BACKEND-SPEC 5.6).
pub fn folder_mtime_ns(meeting_dir: &Utf8Path) -> i64 {
    [
        meeting_dir.join(MEETING_JSON),
        meeting_dir.join(TRANSCRIPT_JSONL),
        meeting_dir.join(FRAMES_DIR).join(FRAMES_JSON),
    ]
    .iter()
    .filter_map(|p| std::fs::metadata(p).ok()?.modified().ok())
    .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    .map(|d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
    .max()
    .unwrap_or(0)
}

/// Repairs a WAV whose header says 0 data bytes: patches RIFF/data sizes from file length. Idempotent.
/// Returns the data byte count.
///
/// The `data` chunk is found by walking the RIFF chunks (falling back to a byte search in the first 4 KiB); its size
/// becomes `file_len - data_start` rounded down to whole 16-bit samples (an odd trailing byte is cut off), and the
/// RIFF size becomes `file_len - 8`. Files over 4 GiB cannot be described by a RIFF header and are refused.
pub fn repair_wav_header(path: &Utf8Path) -> Result<u64> {
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| io_err(path, e))?;
    let len = f.metadata().map_err(|e| io_err(path, e))?.len();
    let bad = |msg: &str| {
        io_err(
            path,
            std::io::Error::new(std::io::ErrorKind::InvalidData, msg.to_owned()),
        )
    };
    if len < 44 {
        return Err(bad("wav: file shorter than a header"));
    }
    let head_len = usize::try_from(len.min(4096)).unwrap_or(4096);
    let mut head = vec![0u8; head_len];
    f.read_exact(&mut head).map_err(|e| io_err(path, e))?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err(bad("wav: not a RIFF/WAVE file"));
    }
    let data_size_pos = find_data_chunk(&head).ok_or_else(|| bad("wav: no data chunk"))?;
    let data_start = (data_size_pos + 4) as u64;
    let mut data_bytes = len.saturating_sub(data_start);
    if data_bytes % 2 == 1 {
        data_bytes -= 1;
        f.set_len(data_start + data_bytes)
            .map_err(|e| io_err(path, e))?;
    }
    let file_len = data_start + data_bytes;
    let riff_size = u32::try_from(file_len - 8).map_err(|_| bad("wav: larger than 4 GiB"))?;
    let data_size = u32::try_from(data_bytes).map_err(|_| bad("wav: larger than 4 GiB"))?;
    f.seek(SeekFrom::Start(4)).map_err(|e| io_err(path, e))?;
    f.write_all(&riff_size.to_le_bytes())
        .map_err(|e| io_err(path, e))?;
    f.seek(SeekFrom::Start(data_size_pos as u64))
        .map_err(|e| io_err(path, e))?;
    f.write_all(&data_size.to_le_bytes())
        .map_err(|e| io_err(path, e))?;
    f.sync_all().map_err(|e| io_err(path, e))?;
    tracing::info!(%path, data_bytes, "wav header repaired");
    Ok(data_bytes)
}

/// Position of the `data` chunk's size field within `head`.
fn find_data_chunk(head: &[u8]) -> Option<usize> {
    let mut pos = 12usize;
    while pos + 8 <= head.len() {
        let id = &head[pos..pos + 4];
        let size = u32::from_le_bytes([head[pos + 4], head[pos + 5], head[pos + 6], head[pos + 7]]);
        if id == b"data" {
            return Some(pos + 4);
        }
        // Chunks are word-aligned.
        let next = pos
            .checked_add(8)?
            .checked_add(usize::try_from(size).ok()?)?
            .checked_add((size % 2) as usize)?;
        if next <= pos || next >= head.len() {
            break;
        }
        pos = next;
    }
    head.windows(4)
        .skip(12)
        .position(|w| w == b"data")
        .map(|p| p + 12 + 4)
        .filter(|p| p + 4 <= head.len())
}

/// Age after which a stray temp file is deleted (BACKEND-SPEC 5.8, last row).
pub const STALE_TMP_AGE_SECS: i64 = 3_600;

/// Deletes `.tmp-*` files older than one hour anywhere under `meetings_dir` (recovery table, last row).
///
/// Walks at most 4 levels deep (meeting folder, `frames/`, `frames/thumbs/`, `audio/`). Returns the number of files
/// deleted; failures to delete one file are logged and skipped.
pub fn purge_stale_tmp_files(paths: &AppPaths, now: DateTime<Utc>) -> Result<u32> {
    let cutoff = now - chrono::Duration::seconds(STALE_TMP_AGE_SECS);
    let mut removed = 0u32;
    let mut stack: Vec<(Utf8PathBuf, u32)> = vec![(paths.meetings_dir.clone(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let rd = match dir.read_dir_utf8() {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                tracing::warn!(%dir, error = %e, "tmp purge: cannot list directory");
                continue;
            }
        };
        for entry in rd.flatten() {
            let path = entry.path().to_owned();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                if depth < 4 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !ft.is_file() || !is_tmp_file_name(entry.file_name()) {
                continue;
            }
            let modified: Option<DateTime<Utc>> = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .map(DateTime::<Utc>::from);
            if modified.is_some_and(|m| m < cutoff) {
                match std::fs::remove_file(&path) {
                    Ok(()) => {
                        removed += 1;
                        tracing::info!(%path, "tmp purge: removed stale temp file");
                    }
                    Err(e) => tracing::warn!(%path, error = %e, "tmp purge: remove failed"),
                }
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::WavWriter16k;
    use crate::ipc::EngineKind;
    use crate::store::MeetingStore;

    struct Tree {
        _d: tempfile::TempDir,
        paths: AppPaths,
        index: Index,
    }

    fn tree() -> Tree {
        let d = tempfile::tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        let paths = AppPaths::for_root(&root);
        paths.ensure_dirs().expect("dirs");
        let index = Index::open_rw(&paths.db_path).expect("index");
        Tree {
            _d: d,
            paths,
            index,
        }
    }

    fn id(s: &str) -> MeetingId {
        MeetingId::parse(s).expect("id")
    }

    fn make_meeting(t: &Tree, name: &str) -> Utf8PathBuf {
        let m = MeetingJson::new(id(name), App::Teams, Utc::now(), None, EngineKind::Orukeet);
        MeetingStore::new(t.paths.clone())
            .create(&m)
            .expect("create")
    }

    fn scan(t: &Tree, alive: &dyn Fn(u32) -> bool) -> Vec<RecoveryItem> {
        scan_for_recovery(&t.paths, &t.index, alive).expect("scan")
    }

    fn kinds(items: &[RecoveryItem]) -> Vec<(&'static str, String)> {
        items
            .iter()
            .map(|i| {
                let k = match i {
                    RecoveryItem::UnfinishedRecording { .. } => "recording",
                    RecoveryItem::UnfinishedProcessing { .. } => "processing",
                    RecoveryItem::Unindexed { .. } => "unindexed",
                    RecoveryItem::Unreadable { .. } => "unreadable",
                    RecoveryItem::Orphan { .. } => "orphan",
                };
                (k, i.id().to_string())
            })
            .collect()
    }

    fn journal(name: &str, pid: u32) -> RecordingJournal {
        RecordingJournal::start(id(name), pid, Utc::now(), App::Teams, None)
    }

    #[test]
    fn journal_round_trip_and_remove_is_idempotent() {
        let t = tree();
        let dir = make_meeting(&t, "m1");
        assert!(RecordingJournal::read(&dir).expect("read").is_none());
        let mut j = journal("m1", 42);
        j.system_wav_bytes = 64_000;
        j.state = JournalState::Grace;
        j.write(&dir).expect("write");
        let back = RecordingJournal::read(&dir).expect("read").expect("some");
        assert_eq!(back.system_wav_bytes, 64_000);
        assert_eq!(back.state, JournalState::Grace);
        RecordingJournal::remove(&dir).expect("remove");
        RecordingJournal::remove(&dir).expect("remove again");

        let pj = ProcessingJournal {
            stage: ProcessingStage::Diarizing,
            started_at: Utc::now(),
            attempt: 2,
        };
        pj.write(&dir).expect("write");
        assert_eq!(
            ProcessingJournal::read(&dir)
                .expect("read")
                .map(|p| p.attempt),
            Some(2)
        );
        ProcessingJournal::remove(&dir).expect("remove");

        let ap = ActivePointer {
            meeting_id: id("m1"),
            pid: 7,
            started_at: Utc::now(),
        };
        ap.write(&t.paths).expect("write");
        assert_eq!(
            ActivePointer::read(&t.paths).expect("read").map(|a| a.pid),
            Some(7)
        );
        ActivePointer::clear(&t.paths).expect("clear");
        ActivePointer::clear(&t.paths).expect("clear again");
        assert!(ActivePointer::read(&t.paths).expect("read").is_none());
        std::fs::write(t.paths.state_dir.join(ACTIVE_JSON), "{bad").expect("write");
        assert!(ActivePointer::read(&t.paths).expect("tolerant").is_none());
    }

    #[test]
    fn row_recording_pid_alive_other_instance_is_skipped() {
        let t = tree();
        let dir = make_meeting(&t, "m1");
        journal("m1", 999_999).write(&dir).expect("journal");
        assert!(scan(&t, &|_| true).is_empty());
    }

    #[test]
    fn row_recording_pid_reused_after_a_crash_is_unfinished() {
        // The recorder crashed (or the Mac lost power) an hour ago; its pid now belongs to some other process.
        let t = tree();
        let dir = make_meeting(&t, "m1");
        let mut j = journal("m1", 999_999);
        j.last_heartbeat = Utc::now() - chrono::Duration::hours(1);
        j.write(&dir).expect("journal");
        assert_eq!(
            kinds(&scan(&t, &|_| true)),
            vec![("recording", "m1".into())]
        );
        // A heartbeat "in the future" (the clock was set back) is not proof of life either.
        j.last_heartbeat = Utc::now() + chrono::Duration::hours(1);
        j.write(&dir).expect("journal");
        assert_eq!(
            kinds(&scan(&t, &|_| true)),
            vec![("recording", "m1".into())]
        );
    }

    #[test]
    fn row_recording_pid_dead_or_ours_is_unfinished() {
        let t = tree();
        let dir = make_meeting(&t, "m1");
        journal("m1", 999_999).write(&dir).expect("journal");
        assert_eq!(
            kinds(&scan(&t, &|_| false)),
            vec![("recording", "m1".into())]
        );
        journal("m1", std::process::id())
            .write(&dir)
            .expect("journal");
        assert_eq!(
            kinds(&scan(&t, &|_| true)),
            vec![("recording", "m1".into())]
        );
        // A corrupt journal is rebuilt from meeting.json (pid 0).
        std::fs::write(dir.join(RECORDING_JOURNAL), "{").expect("corrupt");
        match &scan(&t, &|_| true)[..] {
            [RecoveryItem::UnfinishedRecording { journal, .. }] => assert_eq!(journal.pid, 0),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn row_processing_any() {
        let t = tree();
        let dir = make_meeting(&t, "m1");
        ProcessingJournal {
            stage: ProcessingStage::Indexing,
            started_at: Utc::now(),
            attempt: 3,
        }
        .write(&dir)
        .expect("write");
        match &scan(&t, &|_| false)[..] {
            [RecoveryItem::UnfinishedProcessing { stage, attempt, .. }] => {
                assert_eq!((*stage, *attempt), (ProcessingStage::Indexing, 3));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn row_folder_without_index_row_then_stale_mtime() {
        let mut t = tree();
        let dir = make_meeting(&t, "m1");
        assert_eq!(
            kinds(&scan(&t, &|_| false)),
            vec![("unindexed", "m1".into())]
        );
        t.index.index_folder(&dir).expect("index");
        assert!(
            scan(&t, &|_| false).is_empty(),
            "fresh row is not re-indexed"
        );
        // Touch a file so it is newer than the indexed mtime.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join(TRANSCRIPT_JSONL), "").expect("touch");
        assert_eq!(
            kinds(&scan(&t, &|_| false)),
            vec![("unindexed", "m1".into())]
        );
    }

    #[test]
    fn row_unparseable_meeting_json() {
        let mut t = tree();
        let dir = make_meeting(&t, "m1");
        std::fs::write(dir.join(MEETING_JSON), "{ nope").expect("corrupt");
        assert_eq!(
            kinds(&scan(&t, &|_| false)),
            vec![("unreadable", "m1".into())]
        );
        assert!(!t.index.index_folder(&dir).expect("index as unreadable"));
        assert!(t.index.get_summary(&id("m1")).expect("row").unreadable);
        assert!(scan(&t, &|_| false).is_empty(), "already marked unreadable");
        // Missing meeting.json is unreadable too.
        let dir2 = t.paths.meetings_dir.join("m2");
        std::fs::create_dir_all(&dir2).expect("mkdir");
        match &scan(&t, &|_| false)[..] {
            [RecoveryItem::Unreadable { id, reason }] => {
                assert_eq!(id.as_str(), "m2");
                assert!(reason.contains("missing"), "{reason}");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn row_index_row_without_folder_is_orphan() {
        let mut t = tree();
        let dir = make_meeting(&t, "m1");
        t.index.index_folder(&dir).expect("index");
        std::fs::remove_dir_all(&dir).expect("rm");
        assert_eq!(kinds(&scan(&t, &|_| false)), vec![("orphan", "m1".into())]);
    }

    #[test]
    fn ignores_hidden_and_invalid_entries_and_orders_kinds() {
        let t = tree();
        std::fs::create_dir_all(t.paths.meetings_dir.join(".trash")).expect("mkdir");
        std::fs::create_dir_all(t.paths.meetings_dir.join("bad name")).expect("mkdir");
        std::fs::write(t.paths.meetings_dir.join("stray.txt"), "x").expect("write");
        let b = make_meeting(&t, "b");
        make_meeting(&t, "a");
        journal("b", 1).write(&b).expect("journal");
        assert_eq!(
            kinds(&scan(&t, &|_| false)),
            vec![("recording", "b".into()), ("unindexed", "a".into())]
        );
    }

    #[test]
    fn stale_tmp_files_are_purged() {
        let t = tree();
        let dir = make_meeting(&t, "m1");
        let tmp = dir.join("frames").join("frames.json.tmp-1-abcdef");
        std::fs::write(&tmp, "x").expect("write");
        assert_eq!(
            purge_stale_tmp_files(&t.paths, Utc::now()).expect("purge"),
            0
        );
        let later = Utc::now() + chrono::Duration::seconds(STALE_TMP_AGE_SECS + 5);
        assert_eq!(purge_stale_tmp_files(&t.paths, later).expect("purge"), 1);
        assert!(!tmp.exists());
        assert!(dir.join(MEETING_JSON).exists());
    }

    #[test]
    fn repair_wav_with_zero_header() {
        let t = tree();
        let path = t.paths.tmp_dir.join("system.wav");
        let mut w = WavWriter16k::create(&path).expect("create");
        w.write(&vec![1000i16; 8_000]).expect("write");
        w.finalize().expect("finalize");
        // Simulate a crash: zero the sizes and append a sample plus a torn half-sample.
        let mut bytes = std::fs::read(&path).expect("read");
        bytes[4..8].copy_from_slice(&0u32.to_le_bytes());
        bytes[40..44].copy_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&[1, 2, 3]);
        std::fs::write(&path, &bytes).expect("write");
        assert!(crate::audio::wav_duration_ms(&path).is_none_or(|d| d == 0));

        let data = repair_wav_header(&path).expect("repair");
        assert_eq!(data, 16_002);
        assert_eq!(repair_wav_header(&path).expect("idempotent"), 16_002);
        let r = hound::WavReader::open(&path).expect("valid wav");
        assert_eq!(r.duration(), 8_001);
        assert!(repair_wav_header(&t.paths.tmp_dir.join("nope.wav")).is_err());
        std::fs::write(t.paths.tmp_dir.join("x.wav"), vec![0u8; 100]).expect("write");
        assert!(repair_wav_header(&t.paths.tmp_dir.join("x.wav")).is_err());
    }
}
