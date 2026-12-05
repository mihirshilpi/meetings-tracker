//! Read-only view of one storage root: the SQLite index when it is present and fresh, the meeting folders otherwise
//! (BACKEND-SPEC 1.4 startup).
//!
//! The index is never the source of truth. A meeting is read from the index only while its row is *fresh*: the row
//! exists, is readable, and its `indexed_mtime` is not older than the newest of the folder's `meeting.json`,
//! `transcript.jsonl` and `frames/frames.json`. Everything else — a missing or unopenable database, a meeting that is
//! being recorded right now, a folder the app has not indexed yet — is read from the folder. Transcript, frame and
//! markdown content always comes from the folder. Nothing here ever writes to the storage root.
//!
//! Every method is blocking (SQLite and file I/O); the server calls them through `spawn_blocking`.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Utc};
use mt_core::groups::{GROUPS_FILE, GroupsFile};
use mt_core::ids::MeetingId;
use mt_core::index::Index;
use mt_core::index::advanced::{SearchOrder, SearchRequest};
use mt_core::index::queries::{MAX_SEARCH_LIMIT, fts_match_expression};
use mt_core::index::query_lang;
use mt_core::index::semantic::{SharedEmbedder, load_search_model};
use mt_core::ipc::{self, SearchHitKind, SidebarScope};
use mt_core::paths::AppPaths;
use mt_core::store::frames::{FrameEntry, FrameIndex};
use mt_core::store::journal::folder_mtime_ns;
use mt_core::store::layout::{DB_FILE, FRAMES_DIR, MEETING_JSON, MEETINGS_DIR, TRANSCRIPT_MD};
use mt_core::store::markdown::{MarkdownOptions, render_transcript_md_in};
use mt_core::store::meeting_json::MeetingJson;
use mt_core::store::{LoadedMeeting, MeetingStore};
use rmcp::ErrorData;

use crate::text;
use crate::tools::{McpGroup, McpMeetingSummary, McpSearchHit};

/// How long a failed attempt to open the index suppresses the next one.
const REOPEN_INTERVAL: Duration = Duration::from_secs(5);
/// A frame JPEG larger than this is refused (the helper writes <= 1920 px, typically 150–400 KB).
pub(crate) const MAX_FRAME_BYTES: u64 = 20 * 1024 * 1024;

/// Tool-level "no such meeting" error (turned into `CallToolResult::error` by the tool wiring).
pub(crate) fn no_such_meeting(id: &str) -> ErrorData {
    ErrorData::resource_not_found(format!("no such meeting: {id}"), None)
}

/// Internal error for an I/O or database failure.
pub(crate) fn internal(context: &str, err: impl std::fmt::Display) -> ErrorData {
    tracing::error!(context, error = %err, "internal error");
    ErrorData::internal_error(format!("{context}: {err}"), None)
}

/// Maps an `mt_core::Error` from reading one meeting to the error the tools return.
fn meeting_error(id: &str, err: mt_core::Error) -> ErrorData {
    match err {
        mt_core::Error::MeetingNotFound(_) | mt_core::Error::InvalidId(_) => no_such_meeting(id),
        mt_core::Error::Unreadable { reason, .. } => {
            tracing::warn!(meeting = id, %reason, "meeting folder unreadable");
            ErrorData::resource_not_found(format!("meeting {id} cannot be read: {reason}"), None)
        }
        other => internal(&format!("reading meeting {id}"), other),
    }
}

/// Filters of `list_meetings` after parameter validation.
#[derive(Debug, Clone, Default)]
pub(crate) struct ListFilter {
    /// Started at or after.
    pub from: Option<DateTime<Utc>>,
    /// Started before.
    pub to: Option<DateTime<Utc>>,
    /// Title/participants words (prefix, all must match).
    pub query: Option<String>,
    pub limit: usize,
    /// Only meetings in this group.
    pub group: Option<GroupFilter>,
}

/// The `group` filter of `list_meetings` after it has been resolved against `groups.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GroupFilter {
    /// Meetings in the group with this id.
    Id(String),
    /// Meetings in no group (or in one that no longer exists).
    Ungrouped,
}

impl ListFilter {
    fn admits(&self, started_at: DateTime<Utc>) -> bool {
        self.from.is_none_or(|f| started_at >= f) && self.to.is_none_or(|t| started_at < t)
    }

    /// Cheap pre-check on the timestamp encoded in the folder name (second precision, so one second of slack).
    fn may_admit_id(&self, id: &MeetingId) -> bool {
        let Some(hint) = id.started_at_hint() else {
            return true;
        };
        let latest = hint + chrono::Duration::seconds(1);
        self.from.is_none_or(|f| latest > f) && self.to.is_none_or(|t| hint < t)
    }
}

/// Search request after parameter validation.
#[derive(Debug, Clone)]
pub(crate) struct SearchFilter {
    pub query: String,
    pub limit: usize,
    pub range: ListFilter,
    /// Structured filters (speaker, app, group, kind); the query may carry more in the query language.
    pub filters: ipc::SearchFilters,
    /// Best match first (true) or newest meeting first.
    pub by_relevance: bool,
    /// Let search by meaning join the ranking when the on-device model is installed.
    pub semantic: bool,
}

/// Hits of one meeting with the meeting's start (for newest-first ordering) and id.
type HitGroup = (DateTime<Utc>, MeetingId, Vec<McpSearchHit>);

/// One row of the index, as far as freshness is concerned.
struct IndexedRow {
    summary: ipc::MeetingSummary,
    indexed_mtime: i64,
}

#[derive(Default)]
struct IndexSlot {
    index: Option<Index>,
    last_attempt: Option<Instant>,
}

/// The storage root plus a lazily (re)opened read-only index.
pub(crate) struct Catalog {
    root: Utf8PathBuf,
    meetings_dir: Utf8PathBuf,
    db_path: Utf8PathBuf,
    store: MeetingStore,
    index: Mutex<IndexSlot>,
    /// Per-meeting speaker statistics, valid while the folder's mtime is unchanged.
    people: Mutex<HashMap<MeetingId, CachedPeople>>,
    /// The on-device embedding model, loaded on the first search that wants it (`None`: not installed).
    embedder: std::sync::OnceLock<Option<SharedEmbedder>>,
}

/// Folder mtime the statistics were computed at, and the statistics.
type CachedPeople = (i64, std::sync::Arc<Vec<PersonStat>>);

/// How long after the last write an unfinished meeting still counts as being recorded.
pub(crate) const RECORDING_FRESH: Duration = Duration::from_secs(10 * 60);

/// One speaker of one meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PersonStat {
    pub name: String,
    /// False for an unidentified voice ("Speaker N").
    pub named: bool,
    pub segments: u32,
    pub speech_ms: u64,
}

/// What `get_status` reports about the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IndexState {
    Ok,
    Missing,
    Unusable,
}

impl Catalog {
    /// Opens `root/meetings.sqlite` read-only when it exists. A missing or unusable database is not an error: the
    /// catalog then reads folders, and retries the database on later calls.
    pub(crate) fn open(root: Utf8PathBuf) -> Self {
        let catalog = Self {
            meetings_dir: root.join(MEETINGS_DIR),
            db_path: root.join(DB_FILE),
            store: MeetingStore::new(AppPaths::for_root(&root)),
            root,
            index: Mutex::new(IndexSlot::default()),
            people: Mutex::new(HashMap::new()),
            embedder: std::sync::OnceLock::new(),
        };
        let has_index = catalog.slot().index.is_some();
        tracing::info!(root = %catalog.root, has_index, "catalog opened");
        catalog
    }

    /// `root/meetings`.
    pub(crate) fn meetings_dir(&self) -> &Utf8Path {
        &self.meetings_dir
    }

    /// Locks the index slot, (re)opening the database when it is closed and the last attempt is old enough.
    fn slot(&self) -> MutexGuard<'_, IndexSlot> {
        let mut slot = self
            .index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let due = slot
            .last_attempt
            .is_none_or(|t| t.elapsed() >= REOPEN_INTERVAL);
        if slot.index.is_none() && due {
            slot.last_attempt = Some(Instant::now());
            if self.db_path.is_file() {
                match Index::open_ro(&self.db_path) {
                    Ok(index) => {
                        tracing::info!(db = %self.db_path, "index opened read-only");
                        slot.index = Some(index);
                    }
                    Err(e) => {
                        tracing::warn!(db = %self.db_path, error = %e, "index unavailable; reading folders")
                    }
                }
            } else {
                tracing::debug!(db = %self.db_path, "no index; reading folders");
            }
        }
        slot
    }

    /// Drops the connection after a query failure so the next call reopens it.
    fn reset_index(&self, err: &dyn std::fmt::Display) {
        tracing::warn!(error = %err, "index query failed; falling back to folders");
        let mut slot = self
            .index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        slot.index = None;
        slot.last_attempt = Some(Instant::now());
    }

    /// Meeting folders under `meetings/`, newest id first: directories named like a meeting id that hold a
    /// `meeting.json`. Hidden entries and anything else are skipped; a missing `meetings/` is empty.
    pub(crate) fn meeting_dirs(&self) -> Result<Vec<(MeetingId, Utf8PathBuf)>, ErrorData> {
        let rd = match self.meetings_dir.read_dir_utf8() {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(internal(&format!("listing {}", self.meetings_dir), e)),
        };
        let mut out = Vec::new();
        for entry in rd {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!(dir = %self.meetings_dir, error = %e, "skipping unreadable directory entry");
                    continue;
                }
            };
            let name = entry.file_name();
            if name.starts_with('.') || !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            match MeetingId::parse(name) {
                Ok(id) if !id.is_test() && entry.path().join(MEETING_JSON).is_file() => {
                    out.push((id, entry.path().to_owned()))
                }
                _ => tracing::debug!(name, "ignoring entry that is not a meeting folder"),
            }
        }
        out.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(out)
    }

    /// Index rows by id (with `indexed_mtime`), or `None` when there is no usable index.
    fn indexed_rows(&self) -> Option<HashMap<MeetingId, IndexedRow>> {
        let result = {
            let slot = self.slot();
            let index = slot.index.as_ref()?;
            load_indexed_rows(index)
        };
        match result {
            Ok(rows) => Some(rows),
            Err(e) => {
                self.reset_index(&e);
                None
            }
        }
    }

    /// Ids whose title/participants match `query` in `meetings_fts`; `None` when the index cannot answer.
    fn fts_title_matches(&self, query: &str) -> Option<HashSet<String>> {
        let expr = fts_match_expression(query);
        if expr.is_empty() {
            return Some(HashSet::new());
        }
        let result = {
            let slot = self.slot();
            let index = slot.index.as_ref()?;
            query_title_matches(index, &expr)
        };
        match result {
            Ok(ids) => Some(ids),
            Err(e) => {
                self.reset_index(&e);
                None
            }
        }
    }

    /// `list_meetings`: newest first, at most `filter.limit`.
    /// The group definitions (`<root>/groups.json`, the source of truth). Missing or unreadable: no groups.
    pub(crate) fn groups(&self) -> GroupsFile {
        GroupsFile::load_from(&self.root.join(GROUPS_FILE)).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "groups.json unreadable; answering without groups");
            GroupsFile::default()
        })
    }

    /// Resolves the `group` parameter: a group name (case-insensitive) or id, or "none" for ungrouped meetings.
    pub(crate) fn resolve_group(&self, group: &str) -> Result<GroupFilter, ErrorData> {
        let wanted = group.trim();
        let groups = self.groups();
        if let Some(g) = groups.find_by_name(wanted).or_else(|| groups.get(wanted)) {
            return Ok(GroupFilter::Id(g.id.clone()));
        }
        if ["none", "ungrouped", "no group"].contains(&wanted.to_lowercase().as_str()) {
            return Ok(GroupFilter::Ungrouped);
        }
        let names: Vec<&str> = groups.groups.iter().map(|g| g.name.as_str()).collect();
        Err(ErrorData::invalid_params(
            if names.is_empty() {
                format!(
                    "no group \"{wanted}\": no groups have been created in Meetings Tracker yet"
                )
            } else {
                format!(
                    "no group \"{wanted}\"; groups are: {} (or \"none\" for meetings in no group)",
                    names.join(", ")
                )
            },
            None,
        ))
    }

    /// `list_groups`: every group in sidebar order with its meeting count, then how many meetings are in none.
    pub(crate) fn list_groups(&self) -> Result<(Vec<McpGroup>, u64), ErrorData> {
        let groups = self.groups();
        let all = self.list(&ListFilter {
            limit: usize::MAX,
            ..ListFilter::default()
        })?;
        let mut out: Vec<McpGroup> = groups
            .groups
            .iter()
            .map(|g| McpGroup {
                id: g.id.clone(),
                name: g.name.clone(),
                meeting_count: 0,
                rules: g.rules.describe(),
            })
            .collect();
        let mut ungrouped = 0u64;
        for m in &all {
            match m
                .group
                .as_deref()
                .and_then(|name| out.iter_mut().find(|g| g.name == name))
            {
                Some(g) => g.meeting_count += 1,
                None => ungrouped += 1,
            }
        }
        Ok((out, ungrouped))
    }

    pub(crate) fn list(&self, filter: &ListFilter) -> Result<Vec<McpMeetingSummary>, ErrorData> {
        let groups = self.groups();
        let dirs = self.meeting_dirs()?;
        let indexed = self.indexed_rows().unwrap_or_default();
        let query = filter
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty());
        let words = query.map(text::query_words).unwrap_or_default();
        let fts = match query {
            Some(q) if !indexed.is_empty() => self.fts_title_matches(q),
            _ => None,
        };
        if query.is_some() && words.is_empty() {
            // A query with no letters or digits matches nothing (same rule as the index).
            return Ok(Vec::new());
        }

        let mut out: Vec<McpMeetingSummary> = Vec::new();
        for (id, dir) in &dirs {
            if !filter.may_admit_id(id) {
                continue;
            }
            let summary = match indexed.get(id) {
                Some(row) if row.indexed_mtime >= folder_mtime_ns(dir) => {
                    if row.summary.unreadable {
                        continue;
                    }
                    if query.is_some() {
                        let hit = match &fts {
                            Some(ids) => ids.contains(id.as_str()),
                            None => summary_matches(&row.summary, &words),
                        };
                        if !hit {
                            continue;
                        }
                    }
                    summary_from_ipc(&row.summary, &groups)
                }
                _ => {
                    let Some(m) = read_meeting_json(dir) else {
                        continue;
                    };
                    let s = m.to_summary(None);
                    if query.is_some() && !summary_matches(&s, &words) {
                        continue;
                    }
                    summary_from_ipc(&s, &groups)
                }
            };
            let in_group = match &filter.group {
                None => true,
                Some(GroupFilter::Ungrouped) => summary.group.is_none(),
                Some(GroupFilter::Id(id)) => {
                    summary.group.as_deref() == groups.get(id).map(|g| g.name.as_str())
                }
            };
            if in_group && filter.admits(summary.started_at) {
                out.push(summary);
            }
        }
        sort_newest_first(&mut out);
        out.truncate(filter.limit);
        Ok(out)
    }

    /// The storage root.
    pub(crate) fn root(&self) -> &Utf8Path {
        &self.root
    }

    /// Whether the search index can be used right now.
    pub(crate) fn index_state(&self) -> IndexState {
        if !self.db_path.is_file() {
            return IndexState::Missing;
        }
        if self.indexed_rows().is_some() {
            IndexState::Ok
        } else {
            IndexState::Unusable
        }
    }

    /// True when the meeting has no end time and its folder was written to in the last ten minutes.
    pub(crate) fn is_recording(&self, m: &McpMeetingSummary) -> bool {
        if m.ended_at.is_some() {
            return false;
        }
        let dir = self.meetings_dir.join(m.id.as_str());
        let mtime_ns = folder_mtime_ns(&dir);
        let now_ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        let fresh_ns = i64::try_from(RECORDING_FRESH.as_nanos()).unwrap_or(i64::MAX);
        now_ns.saturating_sub(mtime_ns) <= fresh_ns
    }

    /// The speakers of one meeting with their talk time, then the silent attendees of its roster. Cached until the
    /// folder changes. `None` when the meeting cannot be read.
    pub(crate) fn people(&self, id: &MeetingId) -> Option<std::sync::Arc<Vec<PersonStat>>> {
        let dir = self.meetings_dir.join(id.as_str());
        let mtime = folder_mtime_ns(&dir);
        if let Some((cached_at, people)) = self
            .people
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            && *cached_at == mtime
        {
            return Some(std::sync::Arc::clone(people));
        }
        let loaded = self.store.open(id).ok()?;
        let stats = loaded.stats();
        let mut out: Vec<PersonStat> = loaded
            .speakers
            .to_ipc(&stats)
            .into_iter()
            .map(|s| PersonStat {
                name: loaded.speakers.display_name(&s.key),
                named: s.name.is_some() || s.key.as_str() == "me",
                segments: s.segment_count,
                speech_ms: s.speech_ms,
            })
            .collect();
        for name in &loaded.meeting.participants {
            if !out.iter().any(|p| &p.name == name) {
                out.push(PersonStat {
                    name: name.clone(),
                    named: true,
                    segments: 0,
                    speech_ms: 0,
                });
            }
        }
        let out = std::sync::Arc::new(out);
        self.people
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), (mtime, std::sync::Arc::clone(&out)));
        Some(out)
    }

    /// Absolute folder of an existing meeting, or "no such meeting".
    pub(crate) fn meeting_dir(&self, id: &str) -> Result<(MeetingId, Utf8PathBuf), ErrorData> {
        let parsed = MeetingId::parse(id.trim()).map_err(|_| no_such_meeting(id))?;
        if parsed.is_test() {
            return Err(no_such_meeting(id));
        }
        let dir = self.store.meeting_dir(&parsed);
        if !dir.join(MEETING_JSON).is_file() {
            return Err(no_such_meeting(id));
        }
        Ok((parsed, dir))
    }

    /// Everything in one meeting folder.
    pub(crate) fn load(&self, id: &str) -> Result<LoadedMeeting, ErrorData> {
        let (parsed, _) = self.meeting_dir(id)?;
        let loaded = self.store.open(&parsed).map_err(|e| meeting_error(id, e))?;
        if loaded.torn_tail {
            tracing::debug!(
                meeting = id,
                "transcript.jsonl has a torn tail (recording or crash)"
            );
        }
        Ok(loaded)
    }

    /// `frames/frames.json` of one meeting (entries whose JPEG is missing are dropped).
    pub(crate) fn frames(
        &self,
        id: &str,
    ) -> Result<(MeetingId, Utf8PathBuf, FrameIndex), ErrorData> {
        let (parsed, dir) = self.meeting_dir(id)?;
        let frames = FrameIndex::load(&dir).map_err(|e| meeting_error(id, e))?;
        Ok((parsed, dir, frames))
    }

    /// One frame's entry, its JPEG bytes and the meeting's frame count. An out-of-range index is an
    /// `invalid_params` error naming the valid range.
    pub(crate) fn frame_jpeg(
        &self,
        id: &str,
        n: u32,
    ) -> Result<(MeetingId, FrameEntry, Vec<u8>, usize), ErrorData> {
        let (parsed, dir, frames) = self.frames(id)?;
        let total = frames.len();
        let Some(entry) = usize::try_from(n).ok().and_then(|i| frames.frames.get(i)) else {
            let msg = if total == 0 {
                format!("meeting {id} has no screen snapshots")
            } else {
                format!(
                    "frame {n} out of range: meeting {id} has {total} frames (0..={})",
                    total - 1
                )
            };
            return Err(ErrorData::invalid_params(msg, None));
        };
        let path = dir.join(FRAMES_DIR).join(&entry.file);
        let len = std::fs::metadata(&path)
            .map_err(|e| internal(&format!("reading {path}"), e))?
            .len();
        if len > MAX_FRAME_BYTES {
            return Err(internal(
                &format!("reading {path}"),
                format!("frame is {len} bytes, over the {MAX_FRAME_BYTES}-byte limit"),
            ));
        }
        let bytes = std::fs::read(&path).map_err(|e| internal(&format!("reading {path}"), e))?;
        Ok((parsed, entry.clone(), bytes, total))
    }

    /// Mono 16 kHz samples of `[from_ms, to_ms)` of a meeting's audio. Missing audio is a `resource_not_found`
    /// error that says why (never kept, or removed and when).
    pub(crate) fn audio_clip(
        &self,
        id: &str,
        from_ms: u64,
        to_ms: u64,
        stream: crate::tools::ClipStream,
    ) -> Result<(MeetingId, Vec<i16>), ErrorData> {
        use crate::tools::ClipStream;
        use mt_core::kept_audio::{self, AudioStream, PurgeReason};
        use mt_core::store::layout::AUDIO_DIR;

        let (parsed, dir) = self.meeting_dir(id)?;
        let files = kept_audio::playable_files(&dir);
        let wanted: Vec<_> = files
            .iter()
            .filter(|f| match stream {
                ClipStream::Both => true,
                ClipStream::System => f.stream == AudioStream::System,
                ClipStream::Mic => f.stream == AudioStream::Mic,
            })
            .collect();
        if wanted.is_empty() {
            let msg = if !files.is_empty() {
                format!("meeting {id} has no audio for that stream; try stream \"both\"")
            } else {
                let block = MeetingJson::read(&dir).ok().and_then(|m| m.audio);
                match block.and_then(|b| b.purged_at.map(|at| (at, b.purge_reason))) {
                    Some((at, reason)) => format!(
                        "the audio of meeting {id} was removed on {} ({}); the transcript is still available from get_meeting",
                        at.format("%Y-%m-%d"),
                        match reason {
                            Some(PurgeReason::User) => "deleted in the app",
                            _ => "older than the keep period set in the app",
                        }
                    ),
                    None => format!(
                        "meeting {id} has no audio (it was recorded with audio keeping off, or is still being recorded); the transcript is available from get_meeting"
                    ),
                }
            };
            return Err(ErrorData::resource_not_found(msg, None));
        }
        let mut mixed: Vec<i16> = Vec::new();
        for f in wanted {
            let path = dir.join(AUDIO_DIR).join(&f.file);
            let samples = mt_core::audio_codec::decode_samples(&path, from_ms, Some(to_ms))
                .map_err(|e| internal(&format!("reading {path}"), e))?;
            mixed = if mixed.is_empty() {
                samples
            } else {
                mt_core::audio_codec::mix(&mixed, &samples)
            };
        }
        if mixed.is_empty() {
            let end = MeetingJson::read(&dir).map(|m| m.duration_ms).unwrap_or(0);
            return Err(ErrorData::invalid_params(
                format!(
                    "from_ms {from_ms} is past the end of the audio; meeting {id} ends at {}",
                    mt_core::time::format_mm_ss(end)
                ),
                None,
            ));
        }
        Ok((parsed, mixed))
    }

    /// `transcript.md` of one meeting: the file on disk when it is at least as new as the folder's data files,
    /// otherwise a fresh rendering identical to what the app writes at finish (a meeting being recorded has none).
    pub(crate) fn transcript_md(&self, id: &str) -> Result<String, ErrorData> {
        let (_, dir) = self.meeting_dir(id)?;
        let md_path = dir.join(TRANSCRIPT_MD);
        if file_mtime_ns(&md_path).is_some_and(|t| t >= folder_mtime_ns(&dir)) {
            match std::fs::read_to_string(&md_path) {
                Ok(s) => return Ok(s),
                Err(e) => {
                    tracing::warn!(path = %md_path, error = %e, "transcript.md unreadable; rendering")
                }
            }
        }
        let loaded = self.load(id)?;
        Ok(render_transcript_md_in(
            &loaded.meeting,
            &loaded.speakers,
            &loaded.lines,
            &loaded.frames,
            &MarkdownOptions::default(),
            Some(&loaded.dir),
        ))
    }

    /// Size in bytes of the on-disk `transcript.md`, when present.
    pub(crate) fn transcript_md_size(&self, dir: &Utf8Path) -> Option<u64> {
        std::fs::metadata(dir.join(TRANSCRIPT_MD))
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len())
    }

    /// `search_transcripts`: index hits for fresh meetings, a folder scan for the rest; newest meeting first, at
    /// most `filter.limit` hits.
    pub(crate) fn search(&self, filter: &SearchFilter) -> Result<Vec<McpSearchHit>, ErrorData> {
        let parsed = query_lang::parse(&filter.query, &filter.filters, Utc::now(), &Utc);
        // The folder scan (meetings the index has not caught up with) matches plain words only.
        let words = text::query_words(&parsed.free_text());
        if words.is_empty() && !parsed.has_filters() {
            return Ok(Vec::new());
        }
        let dirs = self.meeting_dirs()?;
        let indexed = self.indexed_rows();
        let fresh: HashSet<MeetingId> = match &indexed {
            Some(rows) => dirs
                .iter()
                .filter(|(id, dir)| {
                    rows.get(id).is_some_and(|r| {
                        !r.summary.unreadable && r.indexed_mtime >= folder_mtime_ns(dir)
                    })
                })
                .map(|(id, _)| id.clone())
                .collect(),
            None => HashSet::new(),
        };

        let mut groups: Vec<HitGroup> = Vec::new();
        if !fresh.is_empty() {
            match self.index_search(filter, &fresh) {
                Some(g) => groups.extend(g),
                None => {
                    // The index failed mid-call: scan those folders too.
                    return self.search_folders_only(filter, &dirs, &words);
                }
            }
        }
        // Meetings the index does not cover yet: plain word scan. Filters other than the date range need the
        // index, so with such filters these meetings are left out rather than matched wrongly.
        let scannable = !words.is_empty() && !parsed.has_filters();
        let mut scanned_groups: Vec<HitGroup> = Vec::new();
        let mut scanned = 0usize;
        for (id, dir) in &dirs {
            if !scannable || fresh.contains(id) || !filter.range.may_admit_id(id) {
                continue;
            }
            if scanned >= filter.limit {
                break;
            }
            if let Some(group) = scan_folder(&self.store, id, dir, &words, &filter.range) {
                scanned += group.2.len();
                scanned_groups.push(group);
            }
        }
        if filter.by_relevance {
            // The index returns its groups best first; scanned meetings (rare, and unranked) follow, newest first.
            scanned_groups.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            groups.extend(scanned_groups);
            return Ok(groups
                .into_iter()
                .flat_map(|(_, _, hits)| hits)
                .take(filter.limit)
                .collect());
        }
        groups.extend(scanned_groups);
        Ok(flatten_groups(groups, filter.limit))
    }

    /// The embedding model, when installed (looked up once per process).
    fn embedder(&self) -> Option<SharedEmbedder> {
        self.embedder
            .get_or_init(|| {
                let models_dir = match std::env::var("MT_MODELS_DIR") {
                    Ok(dir) if !dir.is_empty() => Utf8PathBuf::from(dir),
                    _ => AppPaths::discover().ok()?.models_dir,
                };
                load_search_model(&models_dir)
            })
            .clone()
    }

    fn search_folders_only(
        &self,
        filter: &SearchFilter,
        dirs: &[(MeetingId, Utf8PathBuf)],
        words: &[String],
    ) -> Result<Vec<McpSearchHit>, ErrorData> {
        let mut groups = Vec::new();
        let mut found = 0usize;
        for (id, dir) in dirs {
            if found >= filter.limit {
                break;
            }
            if !filter.range.may_admit_id(id) {
                continue;
            }
            if let Some(group) = scan_folder(&self.store, id, dir, words, &filter.range) {
                found += group.2.len();
                groups.push(group);
            }
        }
        Ok(flatten_groups(groups, filter.limit))
    }

    /// Index search restricted to `fresh` meetings; `None` when the index failed.
    fn index_search(
        &self,
        filter: &SearchFilter,
        fresh: &HashSet<MeetingId>,
    ) -> Option<Vec<HitGroup>> {
        let range = &filter.range;
        let embedder = filter.semantic.then(|| self.embedder()).flatten();
        let result = {
            let slot = self.slot();
            let index = slot.index.as_ref()?;
            let req = SearchRequest {
                query: &filter.query,
                scope: None,
                filters: filter.filters.clone(),
                limit: MAX_SEARCH_LIMIT,
                order: if filter.by_relevance {
                    SearchOrder::Relevance
                } else {
                    SearchOrder::Newest
                },
                embedder: embedder.as_deref(),
            };
            index.search_query(&req, Utc::now(), &Utc)
        };
        let result = match result {
            Ok(r) => r,
            Err(e) => {
                self.reset_index(&e);
                return None;
            }
        };
        let mut out = Vec::new();
        for group in result.groups {
            let m = group.meeting;
            if !fresh.contains(&m.id) || !range.admits(m.started_at) {
                continue;
            }
            let hits: Vec<McpSearchHit> = group
                .hits
                .into_iter()
                .map(|h| McpSearchHit {
                    meeting_id: h.meeting_id,
                    title: m.title.clone(),
                    started_at: m.started_at,
                    offset_ms: h.offset_ms,
                    speaker: h.speaker,
                    snippet: text::html_snippet_to_plain(&h.snippet_html),
                    kind: h.kind,
                    mm_ss: String::new(),
                    context_before: Vec::new(),
                    context_after: Vec::new(),
                    matched: h.matched,
                })
                .collect();
            if !hits.is_empty() {
                out.push((m.started_at, m.id, hits));
            }
        }
        Some(out)
    }
}

/// Reads `meeting.json`, logging and skipping folders that cannot be read.
fn read_meeting_json(dir: &Utf8Path) -> Option<MeetingJson> {
    match MeetingJson::read(dir) {
        Ok(m) => Some(m),
        Err(e) => {
            tracing::warn!(%dir, error = %e, "skipping meeting folder with unreadable meeting.json");
            None
        }
    }
}

fn file_mtime_ns(path: &Utf8Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let d = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

fn load_indexed_rows(index: &Index) -> mt_core::Result<HashMap<MeetingId, IndexedRow>> {
    let mtimes: HashMap<MeetingId, i64> = index
        .index_state()?
        .into_iter()
        .map(|(id, mtime, _)| (id, mtime))
        .collect();
    let rows = index
        .list_meetings(SidebarScope::All, Utc::now(), 0)?
        .into_iter()
        .filter_map(|summary| {
            let indexed_mtime = *mtimes.get(&summary.id)?;
            Some((
                summary.id.clone(),
                IndexedRow {
                    summary,
                    indexed_mtime,
                },
            ))
        })
        .collect();
    Ok(rows)
}

fn query_title_matches(index: &Index, expr: &str) -> Result<HashSet<String>, String> {
    let conn = index.connection();
    let mut stmt = conn
        .prepare_cached(
            "SELECT m.id FROM meetings_fts JOIN meetings m ON m.rowid = meetings_fts.rowid
             WHERE meetings_fts MATCH ?1",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([expr], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<HashSet<String>, _>>()
        .map_err(|e| e.to_string())
}

/// Title/participants matcher used when `meetings_fts` cannot answer (folder-read meetings, no index).
fn summary_matches(s: &ipc::MeetingSummary, words: &[String]) -> bool {
    let haystack = format!(
        "{} {}",
        s.title.as_deref().unwrap_or(""),
        s.participants.join(", ")
    );
    text::matches_all(&haystack, words)
}

/// The MCP view of an index or folder summary.
pub(crate) fn summary_from_ipc(s: &ipc::MeetingSummary, groups: &GroupsFile) -> McpMeetingSummary {
    McpMeetingSummary {
        group: s
            .group_id
            .as_deref()
            .and_then(|id| groups.get(id))
            .map(|g| g.name.clone()),
        id: s.id.clone(),
        title: s.title.clone(),
        started_at: s.started_at,
        ended_at: s.ended_at,
        duration_ms: s.duration_ms,
        participants: s.participants.clone(),
        started_at_local: crate::tools::to_local_string(s.started_at),
        frame_count: s.frame_count,
        app: s.app,
        recovered: s.recovered,
    }
}

fn sort_newest_first(v: &mut [McpMeetingSummary]) {
    v.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| b.id.cmp(&a.id))
    });
}

/// Folder-scan search of one meeting: title/participants, then segments and frames in offset order.
fn scan_folder(
    store: &MeetingStore,
    id: &MeetingId,
    dir: &Utf8Path,
    words: &[String],
    range: &ListFilter,
) -> Option<HitGroup> {
    if !dir.join(MEETING_JSON).is_file() {
        return None;
    }
    let loaded = match store.open(id) {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(meeting = %id, error = %e, "search: skipping unreadable meeting");
            return None;
        }
    };
    let m = &loaded.meeting;
    if !range.admits(m.started_at) {
        return None;
    }
    let hit =
        |offset_ms: u64, speaker: String, snippet: String, kind: SearchHitKind| McpSearchHit {
            matched: ipc::SearchMatch::Keyword,
            meeting_id: id.clone(),
            title: m.title.clone(),
            started_at: m.started_at,
            offset_ms,
            speaker,
            snippet,
            kind,
            mm_ss: String::new(),
            context_before: Vec::new(),
            context_after: Vec::new(),
        };
    let mut hits = Vec::new();
    let title = m.title.clone().unwrap_or_default();
    let participants = m.participants.join(", ");
    if text::matches_all(&format!("{title} {participants}"), words) {
        let snippet = text::snippet(&title, words)
            .or_else(|| text::snippet(&participants, words))
            .unwrap_or_else(|| format!("{title} — {participants}"));
        hits.push(hit(0, String::new(), snippet, SearchHitKind::Title));
    }
    let mut timed: Vec<McpSearchHit> = loaded
        .lines
        .iter()
        .filter_map(|l| {
            let snippet = text::snippet(&l.text, words)?;
            Some(hit(
                l.offset_ms,
                loaded.speakers.display_name(&l.speaker_key),
                snippet,
                SearchHitKind::Segment,
            ))
        })
        .collect();
    let mut seen_titles = HashSet::new();
    for f in &loaded.frames.frames {
        let Some(t) = f.window_title.as_deref() else {
            continue;
        };
        if let Some(snippet) = text::snippet(t, words)
            && seen_titles.insert(t.to_owned())
        {
            timed.push(hit(
                f.offset_ms,
                String::new(),
                snippet,
                SearchHitKind::Frame,
            ));
        }
    }
    timed.sort_by_key(|h| h.offset_ms);
    hits.extend(timed);
    (!hits.is_empty()).then(|| (m.started_at, id.clone(), hits))
}

/// Orders groups newest meeting first (stable within a group) and keeps the first `limit` hits.
fn flatten_groups(mut groups: Vec<HitGroup>, limit: usize) -> Vec<McpSearchHit> {
    groups.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    groups
        .into_iter()
        .flat_map(|(_, _, hits)| hits)
        .take(limit)
        .collect()
}
