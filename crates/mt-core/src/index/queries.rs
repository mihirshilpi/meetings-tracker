//! Query layer of the index (BACKEND-SPEC 1.1.13, search semantics 1.1.14).

use std::collections::{BTreeSet, HashMap};

use camino::Utf8Path;
use chrono::{DateTime, Days, FixedOffset, NaiveTime, Offset, SecondsFormat, TimeZone, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::Index;
use crate::ids::MeetingId;
use crate::ipc::{self, ProcessingStage, SearchHitKind, SidebarScope};
use crate::store::frames::FrameIndex;
use crate::store::journal::folder_mtime_ns;
use crate::store::meeting_json::{MeetingJson, SpeakerRecord, TitleSource};
use crate::store::speakers::{SpeakerTable, normalise_name};
use crate::store::transcript::{TranscriptLine, read_transcript};
use crate::{Error, Result};

pub const DEFAULT_SEARCH_LIMIT: u32 = 50;
pub const RECENT_SPEAKER_MEETINGS: u32 = 30;
/// Upper bound on `limit` for one search call.
pub const MAX_SEARCH_LIMIT: u32 = 500;
/// Upper bound on the number of meeting groups one search returns.
pub const MAX_SEARCH_GROUPS: usize = 200;
/// Tokens of context around a snippet match (`snippet(..., 12)`).
pub const SNIPPET_TOKENS: i64 = 12;

/// Private-use sentinels that mark highlights inside `snippet()` output before HTML escaping; replaced by
/// `<b>`/`</b>` afterwards so the text itself can never inject markup.
pub(super) const HL_OPEN: &str = "\u{E000}";
pub(super) const HL_CLOSE: &str = "\u{E001}";
pub(super) const ELLIPSIS: &str = "…";

/// Columns of a `MeetingSummary`, in [`summary_from_row`] order.
pub(super) const SUMMARY_COLS: &str = "id, title, app, started_at, ended_at, duration_ms, participants, frame_count, \
                            recovered, unreadable, processing, started_at_unix, group_id";

/// What [`Index::rebuild`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RebuildStats {
    /// Folders indexed from a readable `meeting.json`.
    pub indexed: u32,
    /// Folders indexed as unreadable.
    pub unreadable: u32,
}

fn rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// serde's snake_case name of a unit enum value (`App::Teams` → `"teams"`).
fn enum_str<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn enum_parse<T: serde::de::DeserializeOwned>(s: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(s.to_owned())).ok()
}

fn conversion_err(col: usize, msg: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        col,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, msg)),
    )
}

pub(super) fn u64_col(row: &Row<'_>, i: usize) -> rusqlite::Result<u64> {
    Ok(u64::try_from(row.get::<_, i64>(i)?).unwrap_or(0))
}

pub(super) fn u32_col(row: &Row<'_>, i: usize) -> rusqlite::Result<u32> {
    Ok(u32::try_from(row.get::<_, i64>(i)?).unwrap_or(0))
}

pub(super) fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

/// Builds a `MeetingSummary` from a row selected with [`SUMMARY_COLS`]; also returns `started_at_unix`.
pub(super) fn summary_from_row(row: &Row<'_>) -> rusqlite::Result<(ipc::MeetingSummary, i64)> {
    let id_s: String = row.get(0)?;
    let id = MeetingId::parse(&id_s).map_err(|e| conversion_err(0, e.to_string()))?;
    let app_s: String = row.get(2)?;
    let app = enum_parse(&app_s).unwrap_or(ipc::App::Manual);
    let started_s: String = row.get(3)?;
    let started_unix: i64 = row.get(11)?;
    let started_at = parse_time(&started_s)
        .or_else(|| DateTime::from_timestamp(started_unix, 0))
        .unwrap_or_default();
    let ended_at = row
        .get::<_, Option<String>>(4)?
        .as_deref()
        .and_then(parse_time);
    let participants: Vec<String> =
        serde_json::from_str(&row.get::<_, String>(6)?).unwrap_or_default();
    let processing = row
        .get::<_, Option<String>>(10)?
        .as_deref()
        .and_then(enum_parse::<ProcessingStage>);
    Ok((
        ipc::MeetingSummary {
            id,
            title: row.get(1)?,
            app,
            started_at,
            ended_at,
            duration_ms: u64_col(row, 5)?,
            participants,
            frame_count: u32_col(row, 7)?,
            recovered: row.get::<_, i64>(8)? != 0,
            unreadable: row.get::<_, i64>(9)? != 0,
            processing,
            group_id: row.get(12)?,
        },
        started_unix,
    ))
}

/// The fixed zone for `tz_offset_minutes` (minutes east of UTC); absurd offsets fall back to UTC.
fn fixed_zone(tz_offset_minutes: i32) -> FixedOffset {
    FixedOffset::east_opt(tz_offset_minutes.saturating_mul(60)).unwrap_or(Utc.fix())
}

/// Unix seconds of local midnight of `now`'s day, with the local zone given as minutes east of UTC.
pub fn local_midnight_unix(now: DateTime<Utc>, tz_offset_minutes: i32) -> i64 {
    local_midnight_days_ago(now, &fixed_zone(tz_offset_minutes), 0)
}

/// Unix seconds of the start of the local calendar day `days` days before `now`'s, in zone `tz`.
///
/// Calendar arithmetic in the zone, not `midnight - days * 86 400`: across a DST change in between, days are 23 or
/// 25 hours long. A midnight that does not exist (a zone that springs forward at 00:00) is the first local time of
/// that day that does; a repeated one is its first occurrence.
pub fn local_midnight_days_ago<Tz: TimeZone>(now: DateTime<Utc>, tz: &Tz, days: u32) -> i64 {
    let Some(day) = now
        .with_timezone(tz)
        .date_naive()
        .checked_sub_days(Days::new(u64::from(days)))
    else {
        return now.timestamp();
    };
    // Gaps are at most a few hours; probe every 15 minutes from 00:00.
    (0..=4 * 4)
        .filter_map(|q| NaiveTime::from_num_seconds_from_midnight_opt(q * 15 * 60, 0))
        .find_map(|t| tz.from_local_datetime(&day.and_time(t)).earliest())
        .map_or_else(|| now.timestamp(), |t| t.timestamp())
}

/// Lower bound on `started_at_unix` for a scope (`None` = everything), with the local zone as a fixed offset.
pub fn scope_cutoff(
    scope: SidebarScope,
    now: DateTime<Utc>,
    tz_offset_minutes: i32,
) -> Option<i64> {
    scope_cutoff_in(scope, now, &fixed_zone(tz_offset_minutes))
}

/// Lower bound on `started_at_unix` for a scope in zone `tz` (`chrono::Local` in the app): Today starts at local
/// midnight, Week at local midnight six calendar days earlier (correct across a DST change).
pub fn scope_cutoff_in<Tz: TimeZone>(
    scope: SidebarScope,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Option<i64> {
    match scope {
        SidebarScope::All => None,
        SidebarScope::Today => Some(local_midnight_days_ago(now, tz, 0)),
        SidebarScope::Week => Some(local_midnight_days_ago(now, tz, 6)),
    }
}

// ───────────────────────── write paths (shared by the public API and `rebuild`) ─────────────────────────

fn upsert_meeting_conn(
    conn: &Connection,
    m: &MeetingJson,
    folder: &Utf8Path,
    unreadable: bool,
    indexed_mtime: i64,
) -> Result<()> {
    if m.id.is_test() {
        // The onboarding test recording is never persisted (BACKEND-SPEC 1.1.2).
        return Err(Error::InvalidId(m.id.to_string()));
    }
    let participants = serde_json::to_string(&m.participants).unwrap_or_else(|_| "[]".into());
    let speakers = serde_json::to_string(&m.speakers).unwrap_or_else(|_| "[]".into());
    conn.execute(
        "INSERT INTO meetings (id, folder, title, title_source, app, call_id, started_at, started_at_unix, ended_at,
                               duration_ms, participants, frame_count, recovered, truncated, unreadable, indexed_mtime,
                               speakers_json, group_id, group_source, series_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
         ON CONFLICT(id) DO UPDATE SET
           folder = excluded.folder, title = excluded.title, title_source = excluded.title_source,
           app = excluded.app, call_id = excluded.call_id, started_at = excluded.started_at,
           started_at_unix = excluded.started_at_unix, ended_at = excluded.ended_at,
           duration_ms = excluded.duration_ms, participants = excluded.participants,
           frame_count = excluded.frame_count, recovered = excluded.recovered, truncated = excluded.truncated,
           unreadable = excluded.unreadable, indexed_mtime = excluded.indexed_mtime,
           speakers_json = excluded.speakers_json, group_id = excluded.group_id,
           group_source = excluded.group_source, series_id = excluded.series_id",
        params![
            m.id.as_str(),
            folder.as_str(),
            m.title,
            enum_str(&m.title_source),
            enum_str(&m.app),
            m.call_id.as_ref().map(|c| c.as_str()),
            rfc3339(m.started_at),
            m.started_at.timestamp(),
            m.ended_at.map(rfc3339),
            to_i64(m.duration_ms),
            participants,
            i64::from(m.frame_count),
            m.recovered,
            m.truncated,
            unreadable,
            indexed_mtime,
            speakers,
            m.group_id,
            enum_str(&m.group_source),
            m.calendar.as_ref().and_then(|c| c.series_id.as_deref()),
        ],
    )?;
    let rowid: i64 = conn.query_row(
        "SELECT rowid FROM meetings WHERE id = ?1",
        [m.id.as_str()],
        |r| r.get(0),
    )?;
    conn.execute("DELETE FROM meetings_fts WHERE rowid = ?1", [rowid])?;
    conn.execute(
        "INSERT INTO meetings_fts (rowid, title, participants, meeting_id) VALUES (?1, ?2, ?3, ?4)",
        params![
            rowid,
            m.title.as_deref().unwrap_or(""),
            m.participants.join(", "),
            m.id.as_str()
        ],
    )?;
    Ok(())
}

fn meeting_exists(conn: &Connection, id: &MeetingId) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM meetings WHERE id = ?1",
            [id.as_str()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn replace_segments_conn(
    conn: &Connection,
    id: &MeetingId,
    lines: &[TranscriptLine],
    speakers: &SpeakerTable,
) -> Result<()> {
    if !meeting_exists(conn, id)? {
        return Err(Error::MeetingNotFound(id.clone()));
    }
    conn.execute("DELETE FROM segments WHERE meeting_id = ?1", [id.as_str()])?;
    let mut insert = conn.prepare_cached(
        "INSERT INTO segments (meeting_id, seg_id, offset_ms, duration_ms, source, speaker_key, speaker_name, text)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(meeting_id, seg_id) DO UPDATE SET
           offset_ms = excluded.offset_ms, duration_ms = excluded.duration_ms, source = excluded.source,
           speaker_key = excluded.speaker_key, speaker_name = excluded.speaker_name, text = excluded.text",
    )?;
    for l in lines {
        insert.execute(params![
            id.as_str(),
            l.id.as_str(),
            to_i64(l.offset_ms),
            to_i64(l.duration_ms),
            enum_str(&l.source),
            l.speaker_key.as_str(),
            speakers.display_name(&l.speaker_key),
            l.text,
        ])?;
    }
    refresh_segment_count(conn, id)
}

fn refresh_segment_count(conn: &Connection, id: &MeetingId) -> Result<()> {
    conn.execute(
        "UPDATE meetings SET segment_count = (SELECT COUNT(*) FROM segments WHERE meeting_id = ?1) WHERE id = ?1",
        [id.as_str()],
    )?;
    Ok(())
}

fn replace_frames_conn(conn: &Connection, id: &MeetingId, frames: &FrameIndex) -> Result<()> {
    if !meeting_exists(conn, id)? {
        return Err(Error::MeetingNotFound(id.clone()));
    }
    conn.execute("DELETE FROM frames WHERE meeting_id = ?1", [id.as_str()])?;
    let mut insert = conn.prepare_cached(
        "INSERT INTO frames (meeting_id, idx, offset_ms, file, window_title) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (i, f) in frames.frames.iter().enumerate() {
        insert.execute(params![
            id.as_str(),
            to_i64(i as u64),
            to_i64(f.offset_ms),
            f.file,
            f.window_title,
        ])?;
    }
    conn.execute(
        "UPDATE meetings SET frame_count = ?2 WHERE id = ?1",
        params![id.as_str(), to_i64(frames.len() as u64)],
    )?;
    Ok(())
}

fn delete_meeting_conn(conn: &Connection, id: &MeetingId) -> Result<()> {
    let rowid: Option<i64> = conn
        .query_row(
            "SELECT rowid FROM meetings WHERE id = ?1",
            [id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(rowid) = rowid {
        conn.execute("DELETE FROM meetings_fts WHERE rowid = ?1", [rowid])?;
        conn.execute("DELETE FROM meetings WHERE id = ?1", [id.as_str()])?;
    }
    Ok(())
}

/// A stand-in record for a folder whose `meeting.json` cannot be read: id from the folder name, start time from the
/// id's timestamp prefix, title `None`, and the reason in `notes`.
pub fn unreadable_placeholder(id: &MeetingId, reason: &str) -> MeetingJson {
    let started = id.started_at_hint().unwrap_or_default();
    let mut m = MeetingJson::new(
        id.clone(),
        ipc::App::Manual,
        started,
        None,
        ipc::EngineKind::Orukeet,
    );
    m.title_source = TitleSource::None;
    m.notes.push(format!("unreadable: {reason}"));
    m
}

/// Indexes one folder inside an open transaction. Returns `true` when `meeting.json` was readable.
fn index_folder_conn(conn: &Connection, id: &MeetingId, dir: &Utf8Path) -> Result<bool> {
    let mtime = folder_mtime_ns(dir);
    let bytes = crate::store::dir_size(dir);
    let meeting = match MeetingJson::read(dir) {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!(meeting = %id, error = %e, "index: meeting.json unreadable");
            let placeholder = unreadable_placeholder(id, &e.to_string());
            upsert_meeting_conn(conn, &placeholder, dir, true, mtime)?;
            set_folder_bytes_conn(conn, id, bytes)?;
            return Ok(false);
        }
    };
    if &meeting.id != id {
        tracing::warn!(folder = %id, json = %meeting.id, "index: meeting.json id differs from folder; using folder");
    }
    let mut meeting = meeting;
    meeting.id = id.clone();
    let (lines, torn) = read_transcript(dir)?;
    if torn {
        tracing::warn!(meeting = %id, "index: transcript has a torn tail");
    }
    let frames = FrameIndex::load(dir)?;
    let speakers = SpeakerTable::from_json(&meeting);
    upsert_meeting_conn(conn, &meeting, dir, false, mtime)?;
    replace_segments_conn(conn, id, &lines, &speakers)?;
    replace_frames_conn(conn, id, &frames)?;
    set_folder_bytes_conn(conn, id, bytes)?;
    Ok(true)
}

fn set_folder_bytes_conn(conn: &Connection, id: &MeetingId, bytes: u64) -> Result<()> {
    let n = conn.execute(
        "UPDATE meetings SET folder_bytes = ?2 WHERE id = ?1",
        params![id.as_str(), to_i64(bytes)],
    )?;
    if n == 0 {
        return Err(Error::MeetingNotFound(id.clone()));
    }
    Ok(())
}

impl Index {
    /// Inserts or updates the meeting row and its `meetings_fts` entry in one transaction. `segment_count`,
    /// `processing` and `folder_bytes` are left as they are; `indexed_mtime` is taken from the files in `folder`.
    pub fn upsert_meeting(
        &mut self,
        m: &MeetingJson,
        folder: &Utf8Path,
        unreadable: bool,
    ) -> Result<()> {
        let mtime = folder_mtime_ns(folder);
        let tx = self.conn.transaction()?;
        upsert_meeting_conn(&tx, m, folder, unreadable, mtime)?;
        tx.commit()?;
        Ok(())
    }

    /// Marks a folder unreadable (row built by [`unreadable_placeholder`]; title from nothing, time from the id).
    pub fn upsert_unreadable(
        &mut self,
        id: &MeetingId,
        folder: &Utf8Path,
        reason: &str,
    ) -> Result<()> {
        self.upsert_meeting(&unreadable_placeholder(id, reason), folder, true)
    }

    /// One transaction; triggers keep FTS in sync.
    pub fn replace_segments(
        &mut self,
        id: &MeetingId,
        lines: &[TranscriptLine],
        speakers: &SpeakerTable,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        replace_segments_conn(&tx, id, lines, speakers)?;
        tx.commit()?;
        Ok(())
    }

    /// Live path. Re-appending an existing `seg_id` updates it in place.
    pub fn append_segment(
        &mut self,
        id: &MeetingId,
        line: &TranscriptLine,
        speaker_name: &str,
    ) -> Result<()> {
        self.append_segments(id, std::slice::from_ref(line), &|_| speaker_name.to_owned())
    }

    /// Batched live path (the controller flushes once per second): one transaction for all `lines`.
    pub fn append_segments(
        &mut self,
        id: &MeetingId,
        lines: &[TranscriptLine],
        speaker_name: &dyn Fn(&TranscriptLine) -> String,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        if !meeting_exists(&tx, id)? {
            return Err(Error::MeetingNotFound(id.clone()));
        }
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO segments (meeting_id, seg_id, offset_ms, duration_ms, source, speaker_key, speaker_name, text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(meeting_id, seg_id) DO UPDATE SET
                   offset_ms = excluded.offset_ms, duration_ms = excluded.duration_ms, source = excluded.source,
                   speaker_key = excluded.speaker_key, speaker_name = excluded.speaker_name, text = excluded.text",
            )?;
            for line in lines {
                insert.execute(params![
                    id.as_str(),
                    line.id.as_str(),
                    to_i64(line.offset_ms),
                    to_i64(line.duration_ms),
                    enum_str(&line.source),
                    line.speaker_key.as_str(),
                    speaker_name(line),
                    line.text,
                ])?;
            }
        }
        refresh_segment_count(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Replaces the meeting's frame rows (one transaction) and sets `frame_count`.
    pub fn replace_frames(&mut self, id: &MeetingId, frames: &FrameIndex) -> Result<()> {
        let tx = self.conn.transaction()?;
        replace_frames_conn(&tx, id, frames)?;
        tx.commit()?;
        Ok(())
    }

    /// Removes the row (segments and frames cascade, FTS follows). Idempotent.
    pub fn delete_meeting(&mut self, id: &MeetingId) -> Result<()> {
        let tx = self.conn.transaction()?;
        delete_meeting_conn(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Re-indexes one meeting folder from disk (meeting.json, transcript.jsonl, frames.json, folder size) in one
    /// transaction. An unreadable `meeting.json` is indexed as unreadable. Returns whether it was readable.
    pub fn index_folder(&mut self, meeting_dir: &Utf8Path) -> Result<bool> {
        let name = meeting_dir.file_name().unwrap_or_default();
        let id = MeetingId::parse(name)?;
        let tx = self.conn.transaction()?;
        let readable = index_folder_conn(&tx, &id, meeting_dir)?;
        tx.commit()?;
        Ok(readable)
    }

    /// Drops every row and re-walks `meetings_dir` (BACKEND-SPEC 5.6). One transaction: readers see either the old
    /// or the new index. Hidden entries and names that are not meeting ids are skipped.
    pub fn rebuild(&mut self, meetings_dir: &Utf8Path) -> Result<RebuildStats> {
        let dirs = crate::store::journal::list_meeting_dirs(meetings_dir)?;
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM meetings", [])?;
        tx.execute(
            "INSERT INTO meetings_fts (meetings_fts) VALUES ('delete-all')",
            [],
        )?;
        let mut stats = RebuildStats::default();
        for (id, dir) in dirs {
            if index_folder_conn(&tx, &id, &dir)? {
                stats.indexed += 1;
            } else {
                stats.unreadable += 1;
            }
        }
        tx.commit()?;
        tracing::info!(
            indexed = stats.indexed,
            unreadable = stats.unreadable,
            "index rebuilt"
        );
        Ok(stats)
    }

    /// Newest first; today/week computed in local time from `tz_offset_minutes` (minutes east of UTC, e.g. +60 for
    /// CET). Rows with `processing` set are always included.
    pub fn list_meetings(
        &self,
        scope: SidebarScope,
        now: DateTime<Utc>,
        tz_offset_minutes: i32,
    ) -> Result<Vec<ipc::MeetingSummary>> {
        self.list_meetings_in(scope, now, &fixed_zone(tz_offset_minutes))
    }

    /// [`Index::list_meetings`] with the scope computed in zone `tz` (DST-correct; the app passes `chrono::Local`).
    pub fn list_meetings_in<Tz: TimeZone>(
        &self,
        scope: SidebarScope,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> Result<Vec<ipc::MeetingSummary>> {
        let cutoff = scope_cutoff_in(scope, now, tz);
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {SUMMARY_COLS} FROM meetings
             WHERE ?1 IS NULL OR started_at_unix >= ?1 OR processing IS NOT NULL
             ORDER BY started_at_unix DESC, id DESC"
        ))?;
        let rows = stmt.query_map([cutoff], summary_from_row)?;
        let mut out = Vec::new();
        for r in rows {
            match r {
                Ok((s, _)) => out.push(s),
                Err(e) => tracing::warn!(error = %e, "index: skipping malformed meeting row"),
            }
        }
        Ok(out)
    }

    /// `(count, bytes)`; bytes from `meetings.folder_bytes` (updated at finish/reindex).
    pub fn count_and_bytes(&self) -> Result<(u64, u64)> {
        let (n, b): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(folder_bytes), 0) FROM meetings",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((u64::try_from(n).unwrap_or(0), u64::try_from(b).unwrap_or(0)))
    }

    /// One meeting's summary; `Error::MeetingNotFound` when there is no row.
    pub fn get_summary(&self, id: &MeetingId) -> Result<ipc::MeetingSummary> {
        self.conn
            .query_row(
                &format!("SELECT {SUMMARY_COLS} FROM meetings WHERE id = ?1"),
                [id.as_str()],
                summary_from_row,
            )
            .optional()?
            .map(|(s, _)| s)
            .ok_or_else(|| Error::MeetingNotFound(id.clone()))
    }

    /// The stored meetings of one recurring calendar series, newest first (auto-filing of repeated meetings).
    pub fn meetings_in_series(&self, series_id: &str) -> Result<Vec<ipc::MeetingSummary>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {SUMMARY_COLS} FROM meetings WHERE series_id = ?1 ORDER BY started_at_unix DESC, id DESC"
        ))?;
        let rows = stmt.query_map([series_id], summary_from_row)?;
        let mut out = Vec::new();
        for r in rows {
            match r {
                Ok((s, _)) => out.push(s),
                Err(e) => tracing::warn!(error = %e, "index: skipping malformed meeting row"),
            }
        }
        Ok(out)
    }

    /// The `SpeakerRecord`s stored with the row (for `get_meeting` without touching the folder).
    pub fn get_speakers(&self, id: &MeetingId) -> Result<Vec<SpeakerRecord>> {
        let json: String = self
            .conn
            .query_row(
                "SELECT speakers_json FROM meetings WHERE id = ?1",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::MeetingNotFound(id.clone()))?;
        Ok(serde_json::from_str(&json).unwrap_or_default())
    }

    /// FTS5 search per BACKEND-SPEC 1.1.14.
    ///
    /// Groups are meetings with at least one hit, newest first (at most 200). Within a group the title hit comes
    /// first, then segment and frame hits by bm25 then offset; frame hits are deduplicated by window title. At most
    /// `limit` hits are returned in total (0 means the default of 50, capped at 500); `total` per group and the
    /// result's `hits` count every match. Snippets are HTML-escaped except the `<b>` markers.
    pub fn search(
        &self,
        query: &str,
        scope: SidebarScope,
        limit: u32,
        now: DateTime<Utc>,
        tz_offset_minutes: i32,
    ) -> Result<ipc::SearchResult> {
        self.search_in(query, scope, limit, now, &fixed_zone(tz_offset_minutes))
    }

    /// [`Index::search`] with the scope computed in zone `tz` (DST-correct; the app passes `chrono::Local`).
    pub fn search_in<Tz: TimeZone>(
        &self,
        query: &str,
        scope: SidebarScope,
        limit: u32,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> Result<ipc::SearchResult> {
        let empty = ipc::SearchResult {
            groups: vec![],
            meetings: 0,
            hits: 0,
            info: None,
        };
        let expr = fts_match_expression(query);
        if expr.is_empty() {
            return Ok(empty);
        }
        let limit = match limit {
            0 => DEFAULT_SEARCH_LIMIT,
            n => n.min(MAX_SEARCH_LIMIT),
        } as usize;
        let cutoff = scope_cutoff_in(scope, now, tz);
        let tokens = query_tokens(query);

        let seg_counts = self.count_by_meeting(
            "SELECT s.meeting_id, COUNT(*) FROM segments_fts JOIN segments s ON s.rowid = segments_fts.rowid
             WHERE segments_fts MATCH ?1 GROUP BY s.meeting_id",
            &expr,
        )?;
        let frame_counts = self.count_by_meeting(
            "SELECT f.meeting_id, COUNT(DISTINCT COALESCE(f.window_title, '')) FROM frames_fts
             JOIN frames f ON f.rowid = frames_fts.rowid
             WHERE frames_fts MATCH ?1 GROUP BY f.meeting_id",
            &expr,
        )?;
        let title_hits: BTreeSet<String> = {
            let mut stmt = self.conn.prepare_cached(
                "SELECT m.id FROM meetings_fts JOIN meetings m ON m.rowid = meetings_fts.rowid
                 WHERE meetings_fts MATCH ?1",
            )?;
            let rows = stmt.query_map([&expr], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };

        let mut candidates: BTreeSet<&str> = BTreeSet::new();
        candidates.extend(seg_counts.keys().map(String::as_str));
        candidates.extend(frame_counts.keys().map(String::as_str));
        candidates.extend(title_hits.iter().map(String::as_str));

        let mut metas: Vec<(ipc::MeetingSummary, i64)> = Vec::new();
        {
            let mut stmt = self.conn.prepare_cached(&format!(
                "SELECT {SUMMARY_COLS} FROM meetings
                 WHERE id = ?1 AND (?2 IS NULL OR started_at_unix >= ?2 OR processing IS NOT NULL)"
            ))?;
            for id in candidates {
                if let Some(row) = stmt
                    .query_row(params![id, cutoff], summary_from_row)
                    .optional()?
                {
                    metas.push(row);
                }
            }
        }
        metas.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.id.cmp(&a.0.id)));
        metas.truncate(MAX_SEARCH_GROUPS);

        let mut remaining = limit;
        let mut total_hits = 0u32;
        let mut groups = Vec::with_capacity(metas.len());
        for (summary, _) in metas {
            let id = summary.id.as_str().to_owned();
            let title_hit = title_hits.contains(&id);
            let total = seg_counts.get(&id).copied().unwrap_or(0)
                + frame_counts.get(&id).copied().unwrap_or(0)
                + u32::from(title_hit);
            total_hits = total_hits.saturating_add(total);
            let mut hits = Vec::new();
            if remaining > 0 {
                if title_hit {
                    hits.push(ipc::SearchHit {
                        meeting_id: summary.id.clone(),
                        offset_ms: 0,
                        speaker: String::new(),
                        snippet_html: title_snippet(&summary, &tokens),
                        kind: SearchHitKind::Title,
                        matched: Default::default(),
                        frame_file: None,
                    });
                }
                let budget = remaining.saturating_sub(hits.len());
                let mut ranked = self.segment_hits(&expr, &summary.id, budget)?;
                ranked.extend(self.frame_hits(&expr, &summary.id, budget)?);
                ranked.sort_by(|a, b| {
                    a.0.partial_cmp(&b.0)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.1.offset_ms.cmp(&b.1.offset_ms))
                });
                hits.extend(ranked.into_iter().map(|(_, h)| h).take(budget));
                hits.truncate(remaining);
                remaining -= hits.len();
            }
            groups.push(ipc::SearchGroup {
                meeting: summary,
                hits,
                total,
            });
        }
        Ok(ipc::SearchResult {
            meetings: u32::try_from(groups.len()).unwrap_or(u32::MAX),
            groups,
            hits: total_hits,
            info: None,
        })
    }

    fn count_by_meeting(&self, sql: &str, expr: &str) -> Result<HashMap<String, u32>> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map([expr], |r| Ok((r.get::<_, String>(0)?, u32_col(r, 1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn segment_hits(
        &self,
        expr: &str,
        id: &MeetingId,
        limit: usize,
    ) -> Result<Vec<(f64, ipc::SearchHit)>> {
        if limit == 0 {
            return Ok(vec![]);
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT s.offset_ms, s.speaker_name, snippet(segments_fts, 0, ?3, ?4, ?5, ?6), bm25(segments_fts)
             FROM segments_fts JOIN segments s ON s.rowid = segments_fts.rowid
             WHERE segments_fts MATCH ?1 AND s.meeting_id = ?2
             ORDER BY bm25(segments_fts), s.offset_ms
             LIMIT ?7",
        )?;
        let rows = stmt.query_map(
            params![
                expr,
                id.as_str(),
                HL_OPEN,
                HL_CLOSE,
                ELLIPSIS,
                SNIPPET_TOKENS,
                to_i64(limit as u64)
            ],
            |r| {
                Ok((
                    r.get::<_, f64>(3)?,
                    ipc::SearchHit {
                        meeting_id: id.clone(),
                        offset_ms: u64_col(r, 0)?,
                        speaker: r.get(1)?,
                        snippet_html: sentinel_to_html(&r.get::<_, String>(2)?),
                        kind: SearchHitKind::Segment,
                        matched: Default::default(),
                        frame_file: None,
                    },
                ))
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn frame_hits(
        &self,
        expr: &str,
        id: &MeetingId,
        limit: usize,
    ) -> Result<Vec<(f64, ipc::SearchHit)>> {
        if limit == 0 {
            return Ok(vec![]);
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT f.offset_ms, COALESCE(f.window_title, ''), snippet(frames_fts, 0, ?3, ?4, ?5, ?6),
                    bm25(frames_fts)
             FROM frames_fts JOIN frames f ON f.rowid = frames_fts.rowid
             WHERE frames_fts MATCH ?1 AND f.meeting_id = ?2
             ORDER BY f.offset_ms",
        )?;
        let rows = stmt.query_map(
            params![
                expr,
                id.as_str(),
                HL_OPEN,
                HL_CLOSE,
                ELLIPSIS,
                SNIPPET_TOKENS
            ],
            |r| {
                Ok((
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(3)?,
                    ipc::SearchHit {
                        meeting_id: id.clone(),
                        offset_ms: u64_col(r, 0)?,
                        speaker: String::new(),
                        snippet_html: sentinel_to_html(&r.get::<_, String>(2)?),
                        kind: SearchHitKind::Frame,
                        matched: Default::default(),
                        frame_file: None,
                    },
                ))
            },
        )?;
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for row in rows {
            let (title, rank, hit) = row?;
            if seen.insert(title) {
                out.push((rank, hit));
                if out.len() >= limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// `(name, meetings)` over the last `limit_meetings` meetings, for `Suggestion{origin: recent}`.
    ///
    /// Names come from named non-"me" speaker records; names are matched case/space-insensitively and the spelling
    /// from the most recent meeting wins. Sorted by meeting count desc, then name.
    pub fn recent_speaker_names(&self, limit_meetings: u32) -> Result<Vec<(String, u32)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT speakers_json FROM meetings WHERE unreadable = 0
             ORDER BY started_at_unix DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([i64::from(limit_meetings)], |r| r.get::<_, String>(0))?;
        let mut counts: HashMap<String, (String, u32)> = HashMap::new();
        for json in rows {
            let json = json?;
            let records: Vec<SpeakerRecord> = match serde_json::from_str(&json) {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(error = %e, "index: unreadable speakers_json");
                    continue;
                }
            };
            let mut in_meeting = BTreeSet::new();
            for r in records.iter().filter(|r| !r.key.is_me()) {
                let Some(name) = r.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) else {
                    continue;
                };
                let norm = normalise_name(name);
                if in_meeting.insert(norm.clone()) {
                    let e = counts.entry(norm).or_insert_with(|| (name.to_owned(), 0));
                    e.1 += 1;
                }
            }
        }
        let mut out: Vec<(String, u32)> = counts.into_values().collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(out)
    }

    /// Sets or clears the processing stage shown in the sidebar's "Processing" section.
    pub fn mark_processing(
        &mut self,
        id: &MeetingId,
        stage: Option<ProcessingStage>,
    ) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE meetings SET processing = ?2 WHERE id = ?1",
            params![id.as_str(), stage.map(|s| enum_str(&s))],
        )?;
        if n == 0 {
            return Err(Error::MeetingNotFound(id.clone()));
        }
        Ok(())
    }

    /// Records the folder size used by `count_and_bytes` and the Storage pane.
    pub fn set_folder_bytes(&mut self, id: &MeetingId, bytes: u64) -> Result<()> {
        set_folder_bytes_conn(&self.conn, id, bytes)
    }

    /// `(id, indexed_mtime)` for every row.
    pub fn all_ids(&self) -> Result<Vec<(MeetingId, i64)>> {
        Ok(self
            .index_state()?
            .into_iter()
            .map(|(id, mtime, _)| (id, mtime))
            .collect())
    }

    /// `(id, indexed_mtime, unreadable)` for every row, sorted by id; rows whose id does not parse are skipped.
    pub fn index_state(&self) -> Result<Vec<(MeetingId, i64, bool)>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, indexed_mtime, unreadable FROM meetings ORDER BY id")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)? != 0,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, mtime, unreadable) = row?;
            match MeetingId::parse(&id) {
                Ok(id) => out.push((id, mtime, unreadable)),
                Err(e) => tracing::warn!(error = %e, "index: skipping row with invalid id"),
            }
        }
        Ok(out)
    }
}

/// Lowercased query tokens that contain at least one alphanumeric character.
fn query_tokens(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .map(str::to_lowercase)
        .collect()
}

/// Sanitises a user query into an FTS5 MATCH expression: whitespace-split tokens, each `"quoted"*` (inner quotes
/// doubled), implicit AND.
///
/// Tokens without any letter or digit are dropped (they tokenize to nothing and would make FTS5 reject the
/// expression); an empty result means "no search".
pub fn fts_match_expression(query: &str) -> String {
    query
        .split_whitespace()
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// HTML-escapes `s` (`& < > " '`).
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Escapes `snippet()` output and turns the sentinels into `<b>`/`</b>`, keeping the tags balanced.
pub(super) fn sentinel_to_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut open = false;
    let mut chunk = String::new();
    for c in s.chars() {
        let marker = match c {
            '\u{E000}' if !open => Some("<b>"),
            '\u{E001}' if open => Some("</b>"),
            '\u{E000}' | '\u{E001}' => Some(""),
            _ => None,
        };
        match marker {
            Some(tag) => {
                out.push_str(&html_escape(&chunk));
                chunk.clear();
                out.push_str(tag);
                if !tag.is_empty() {
                    open = !open;
                }
            }
            None => chunk.push(c),
        }
    }
    out.push_str(&html_escape(&chunk));
    if open {
        out.push_str("</b>");
    }
    out
}

/// Highlights words of `text` that start with any query token (case-insensitive); HTML-escaped otherwise.
pub(super) fn highlight(text: &str, tokens: &[String]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.is_empty() {
            return;
        }
        let lower = word.to_lowercase();
        let hit = tokens.iter().any(|t| {
            let t: String = t.chars().filter(|c| c.is_alphanumeric()).collect();
            !t.is_empty() && lower.starts_with(&t)
        });
        if hit {
            out.push_str("<b>");
            out.push_str(&html_escape(word));
            out.push_str("</b>");
        } else {
            out.push_str(&html_escape(word));
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_alphanumeric() {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push_str(&html_escape(&c.to_string()));
        }
    }
    flush(&mut word, &mut out);
    out
}

/// Snippet for a title-kind hit: the highlighted title when it contains a match, else the highlighted participants.
fn title_snippet(summary: &ipc::MeetingSummary, tokens: &[String]) -> String {
    let title = summary.title.as_deref().unwrap_or("");
    let t = highlight(title, tokens);
    if t.contains("<b>") || summary.participants.is_empty() {
        return t;
    }
    highlight(&summary.participants.join(", "), tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{SegmentId, SpeakerKey};
    use crate::ipc::{App, EngineKind, Source, SpeakerSource};
    use crate::store::frames::{FrameEntry, FrameReason, FrameSource};
    use chrono::TimeZone;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0)
            .single()
            .expect("date")
    }

    fn meeting(id: &str, started: DateTime<Utc>, title: Option<&str>) -> MeetingJson {
        let mut m = MeetingJson::new(
            MeetingId::parse(id).expect("id"),
            App::Teams,
            started,
            None,
            EngineKind::Orukeet,
        );
        m.title = title.map(str::to_owned);
        m.participants = vec!["Priya Natarajan".into(), "Me".into()];
        m
    }

    fn seg(seq: u32, offset: u64, text: &str) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(Source::System, seq),
            offset_ms: offset,
            duration_ms: 1_000,
            source: Source::System,
            speaker_key: SpeakerKey::numbered(1),
            speaker: None,
            speaker_source: SpeakerSource::Ax,
            text: text.into(),
            words: vec![],
            engine: "orukeet/online_ws".into(),
            truncated: false,
            asr_text: None,
        }
    }

    fn table() -> SpeakerTable {
        let mut t = SpeakerTable::new();
        t.key_for_ax_name("Priya Natarajan");
        t
    }

    fn folder() -> &'static Utf8Path {
        Utf8Path::new("/nonexistent/meetings/x")
    }

    /// Version 3 (the calendar series column) is reached from a version 1 file and from a version 2 file (meeting
    /// groups already applied), rows survive, and migrating again changes nothing.
    #[test]
    fn version_1_and_version_2_files_upgrade_to_version_3() {
        use super::super::schema::{SCHEMA_V1, SCHEMA_V2, SCHEMA_VERSION};
        assert_eq!(SCHEMA_VERSION, 3);
        for from in [1u32, 2] {
            let d = tempfile::tempdir().expect("tempdir");
            let path = Utf8Path::from_path(d.path())
                .expect("utf8")
                .join("index.sqlite");
            {
                let conn = rusqlite::Connection::open(&path).expect("open");
                conn.execute_batch(SCHEMA_V1).expect("v1");
                if from == 2 {
                    conn.execute_batch(SCHEMA_V2).expect("v2");
                }
                conn.execute_batch(&format!(
                    "INSERT INTO schema_version (version) VALUES ({from}); PRAGMA user_version = {from};
                     INSERT INTO meetings (id, folder, app, started_at, started_at_unix)
                     VALUES ('2026-10-31T14-02-11Z-aaaaaa', '/x', 'teams', '2026-10-31T14:02:11Z', 1793455331);"
                ))
                .expect("seed");
            }
            assert!(
                Index::open_ro(&path).is_err(),
                "from {from}: old file refused read-only"
            );
            let mut idx = Index::open_rw(&path).expect("migrates");
            let version: u32 = idx
                .connection()
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .expect("version");
            assert_eq!(version, 3, "from {from}");
            assert_eq!(idx.migrate().expect("again"), 3, "from {from}");
            assert_eq!(
                idx.all_ids().expect("ids").len(),
                1,
                "from {from}: row kept"
            );
            let (series, group_source): (Option<String>, String) = idx
                .connection()
                .query_row("SELECT series_id, group_source FROM meetings", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .expect("both sets of columns");
            assert_eq!(
                (series, group_source.as_str()),
                (None, "none"),
                "from {from}"
            );
            drop(idx);
            assert!(Index::open_ro(&path).is_ok(), "from {from}");
        }
    }

    /// A version 2 database gains the series column, and meetings of one recurring calendar series are found
    /// together.
    #[test]
    fn version_2_database_migrates_and_series_meetings_file_together() {
        use crate::calendar::{CalendarLink, Confidence};
        let mut idx = Index::open_memory().expect("open");
        // Opening migrates to the current version; take the database back to what version 2 left behind.
        idx.connection()
            .execute_batch(
                "DROP INDEX meetings_series; ALTER TABLE meetings DROP COLUMN series_id;
                 UPDATE schema_version SET version = 2; PRAGMA user_version = 2;",
            )
            .expect("v2 database");
        assert_eq!(idx.migrate().expect("migrate"), 3);
        let now = Utc::now();
        let link = |series: Option<&str>| CalendarLink {
            event_id: "E".into(),
            series_id: series.map(str::to_owned),
            event_title: "AI Sync".into(),
            start: now,
            end: now,
            organizer: None,
            expected_attendees: Vec::new(),
            join_kind: None,
            confidence: Confidence::Confident,
            matched_by: Vec::new(),
        };
        let mut ids = Vec::new();
        for (days_ago, series) in [
            (14, Some("S1")),
            (7, Some("S1")),
            (0, Some("S2")),
            (1, None),
        ] {
            let started = now - chrono::Duration::days(days_ago);
            let mut m = MeetingJson::new(
                MeetingId::new(started),
                ipc::App::Teams,
                started,
                None,
                ipc::EngineKind::Orukeet,
            );
            m.calendar = Some(link(series));
            idx.upsert_meeting(&m, folder(), false).expect("upsert");
            ids.push(m.id);
        }
        let s1 = idx.meetings_in_series("S1").expect("series");
        assert_eq!(
            s1.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
            vec![ids[1].clone(), ids[0].clone()],
            "newest first"
        );
        assert_eq!(idx.meetings_in_series("S2").expect("series").len(), 1);
        assert!(idx.meetings_in_series("none").expect("series").is_empty());
    }

    #[test]
    fn schema_creates_and_migrate_is_idempotent() {
        let mut idx = Index::open_memory().expect("open");
        assert_eq!(
            idx.migrate().expect("migrate"),
            super::super::schema::SCHEMA_VERSION
        );
        assert_eq!(
            idx.migrate().expect("migrate again"),
            super::super::schema::SCHEMA_VERSION
        );
        let n: i64 = idx
            .connection()
            .query_row("SELECT COUNT(*) FROM schema_version", [], |r| r.get(0))
            .expect("count");
        assert_eq!(n, 1);
        for t in [
            "meetings",
            "segments",
            "frames",
            "segments_fts",
            "frames_fts",
            "meetings_fts",
        ] {
            let found: i64 = idx
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                    [t],
                    |r| r.get(0),
                )
                .expect("q");
            assert_eq!(found, 1, "{t}");
        }
    }

    #[test]
    fn open_files_rw_then_ro() {
        let d = tempfile::tempdir().expect("tempdir");
        let path = Utf8Path::from_path(d.path())
            .expect("utf8")
            .join("sub/meetings.sqlite");
        {
            let mut rw = Index::open_rw(&path).expect("rw");
            rw.upsert_meeting(
                &meeting("m1", at(2026, 10, 31, 9, 0), Some("Q4")),
                folder(),
                false,
            )
            .expect("upsert");
        }
        let ro = Index::open_ro(&path).expect("ro");
        assert!(ro.is_read_only());
        assert_eq!(
            ro.list_meetings(SidebarScope::All, Utc::now(), 0)
                .expect("list")
                .len(),
            1
        );
        drop(ro);
        // A newer schema is refused with a clear message.
        {
            let rw = Index::open_rw(&path).expect("rw");
            rw.connection()
                .execute_batch("PRAGMA user_version = 99;")
                .expect("bump");
        }
        let err = Index::open_ro(&path).err().expect("refused");
        assert!(err.to_string().contains("newer"), "{err}");
        assert!(Index::open_rw(&path).is_err());
    }

    #[test]
    fn fts_triggers_insert_update_delete() {
        let mut idx = Index::open_memory().expect("open");
        let now = at(2026, 10, 31, 12, 0);
        let m = meeting("m1", at(2026, 10, 31, 9, 0), Some("Planning"));
        idx.upsert_meeting(&m, folder(), false).expect("upsert");
        idx.replace_segments(
            &m.id,
            &[
                seg(0, 0, "launch date moved"),
                seg(1, 5_000, "budget review"),
            ],
            &table(),
        )
        .expect("segments");
        let r = idx
            .search("launch", SidebarScope::All, 50, now, 0)
            .expect("search");
        assert_eq!(r.hits, 1);
        assert_eq!(r.groups[0].hits[0].speaker, "Priya Natarajan");

        // Update through the live path (same seg id) re-indexes the text.
        idx.append_segment(&m.id, &seg(0, 0, "kickoff date moved"), "Priya Natarajan")
            .expect("append");
        assert_eq!(
            idx.search("launch", SidebarScope::All, 50, now, 0)
                .expect("s")
                .hits,
            0
        );
        assert_eq!(
            idx.search("kickoff", SidebarScope::All, 50, now, 0)
                .expect("s")
                .hits,
            1
        );
        let count: i64 = idx
            .connection()
            .query_row("SELECT segment_count FROM meetings", [], |r| r.get(0))
            .expect("count");
        assert_eq!(count, 2);

        // Delete cascades to segments, frames and every FTS table.
        idx.delete_meeting(&m.id).expect("delete");
        idx.delete_meeting(&m.id).expect("delete is idempotent");
        for q in ["kickoff", "budget", "planning"] {
            assert_eq!(
                idx.search(q, SidebarScope::All, 50, now, 0)
                    .expect("s")
                    .hits,
                0,
                "{q}"
            );
        }
        let fts_rows: i64 = idx
            .connection()
            .query_row("SELECT COUNT(*) FROM segments_fts", [], |r| r.get(0))
            .expect("fts");
        assert_eq!(fts_rows, 0);
    }

    #[test]
    fn search_groups_titles_frames_and_limits() {
        let mut idx = Index::open_memory().expect("open");
        let now = at(2026, 10, 31, 18, 0);
        let older = meeting("m-old", at(2026, 10, 20, 9, 0), Some("Launch retro"));
        let newer = meeting("m-new", at(2026, 10, 31, 9, 0), Some("Q4 planning sync"));
        for m in [&older, &newer] {
            idx.upsert_meeting(m, folder(), false).expect("upsert");
        }
        let lines: Vec<_> = (0..5)
            .map(|i| seg(i, u64::from(i) * 1_000, "the launch slipped"))
            .collect();
        idx.replace_segments(&newer.id, &lines, &table())
            .expect("segs");
        idx.replace_segments(&older.id, &[seg(0, 0, "launching soon")], &table())
            .expect("segs");
        let mut frames = FrameIndex::new(newer.id.clone(), 0);
        for o in [1_000, 2_000, 3_000] {
            frames.upsert(FrameEntry {
                offset_ms: o,
                file: format!("frame-{o:09}.jpg"),
                thumb: format!("thumbs/frame-{o:09}.jpg"),
                source: FrameSource::TeamsWindow,
                reason: FrameReason::Change,
                change_score: None,
                width: 10,
                height: 10,
                window_title: Some("Launch plan | Microsoft Teams".into()),
                app: None,
                phash: None,
                ocr_text: None,
                ocr_words: None,
            });
        }
        idx.replace_frames(&newer.id, &frames).expect("frames");

        let r = idx
            .search("launch", SidebarScope::All, 50, now, 0)
            .expect("search");
        assert_eq!(r.meetings, 2);
        assert_eq!(r.groups[0].meeting.id, newer.id, "newest first");
        // 5 segments + 1 deduplicated frame title.
        assert_eq!(r.groups[0].total, 6);
        assert!(
            r.groups[0]
                .hits
                .iter()
                .any(|h| h.kind == SearchHitKind::Frame)
        );
        // Older meeting: title hit first, then the segment (prefix match "launching").
        assert_eq!(r.groups[1].hits[0].kind, SearchHitKind::Title);
        assert_eq!(r.groups[1].hits[0].snippet_html, "<b>Launch</b> retro");
        assert_eq!(r.groups[1].total, 2);
        assert_eq!(r.hits, 8);

        let limited = idx
            .search("launch", SidebarScope::All, 3, now, 0)
            .expect("search");
        let shown: usize = limited.groups.iter().map(|g| g.hits.len()).sum();
        assert_eq!(shown, 3);
        assert_eq!(limited.groups[0].total, 6);
        assert!(limited.groups[1].hits.is_empty());

        // Scope: only today's meeting.
        let today = idx
            .search("launch", SidebarScope::Today, 50, now, 0)
            .expect("search");
        assert_eq!(today.meetings, 1);
        // Junk queries are not errors.
        for q in ["", "   ", "\"", "-", "*", "\"launch", "OR AND NOT", "a\"b"] {
            idx.search(q, SidebarScope::All, 50, now, 0).expect(q);
        }
    }

    #[test]
    fn snippet_escaping_keeps_markers() {
        let mut idx = Index::open_memory().expect("open");
        let m = meeting("m1", at(2026, 10, 31, 9, 0), None);
        idx.upsert_meeting(&m, folder(), false).expect("upsert");
        idx.replace_segments(
            &m.id,
            &[seg(0, 0, "<script>alert('x')</script> launch & go")],
            &table(),
        )
        .expect("segs");
        let r = idx
            .search("launch", SidebarScope::All, 50, at(2026, 10, 31, 12, 0), 0)
            .expect("search");
        let html = &r.groups[0].hits[0].snippet_html;
        assert!(html.contains("&lt;script&gt;"), "{html}");
        assert!(!html.contains("<script>"), "{html}");
        assert!(html.contains("<b>launch</b>"), "{html}");
        assert!(html.contains("&amp;"), "{html}");
        assert_eq!(sentinel_to_html("\u{E000}a\u{E000}b"), "<b>ab</b>");
        assert_eq!(
            highlight("<Launch>", &["launch".into()]),
            "&lt;<b>Launch</b>&gt;"
        );
    }

    #[test]
    fn prefix_tokens_and_match_expression() {
        assert_eq!(fts_match_expression("launch date"), "\"launch\"* \"date\"*");
        assert_eq!(
            fts_match_expression("say \"hi\""),
            "\"say\"* \"\"\"hi\"\"\"*"
        );
        assert_eq!(fts_match_expression(" - * "), "");
        let mut idx = Index::open_memory().expect("open");
        let m = meeting("m1", at(2026, 10, 31, 9, 0), None);
        idx.upsert_meeting(&m, folder(), false).expect("upsert");
        idx.replace_segments(
            &m.id,
            &[seg(0, 0, "Résumé of the launched product")],
            &table(),
        )
        .expect("segs");
        let now = at(2026, 10, 31, 12, 0);
        assert_eq!(
            idx.search("laun", SidebarScope::All, 0, now, 0)
                .expect("s")
                .hits,
            1
        );
        assert_eq!(
            idx.search("resume launch", SidebarScope::All, 0, now, 0)
                .expect("s")
                .hits,
            1
        );
        assert_eq!(
            idx.search("resume budget", SidebarScope::All, 0, now, 0)
                .expect("s")
                .hits,
            0
        );
    }

    #[test]
    fn scope_filters_across_local_midnight() {
        let mut idx = Index::open_memory().expect("open");
        // 23:30 UTC on the 30th is 00:30 on the 31st in UTC+1 but 18:30 on the 30th in UTC-5.
        let late = meeting("m-late", at(2026, 10, 30, 23, 30), Some("late"));
        let week_old = meeting("m-week", at(2026, 10, 25, 12, 0), Some("week"));
        let ancient = meeting("m-ancient", at(2026, 9, 1, 12, 0), Some("ancient"));
        let mut processing = meeting("m-proc", at(2026, 8, 1, 12, 0), Some("proc"));
        processing.ended_at = None;
        for m in [&late, &week_old, &ancient, &processing] {
            idx.upsert_meeting(m, folder(), false).expect("upsert");
        }
        idx.mark_processing(&processing.id, Some(ProcessingStage::Diarizing))
            .expect("mark");
        let now = at(2026, 10, 31, 10, 0);
        let ids = |scope, tz| -> Vec<String> {
            idx.list_meetings(scope, now, tz)
                .expect("list")
                .into_iter()
                .map(|s| s.id.as_str().to_owned())
                .collect()
        };
        assert_eq!(ids(SidebarScope::Today, 60), vec!["m-late", "m-proc"]);
        assert_eq!(ids(SidebarScope::Today, -300), vec!["m-proc"]);
        assert_eq!(ids(SidebarScope::Today, 0), vec!["m-proc"]);
        assert_eq!(
            ids(SidebarScope::Week, 0),
            vec!["m-late", "m-week", "m-proc"]
        );
        assert_eq!(ids(SidebarScope::All, 0).len(), 4);
        let s = idx.get_summary(&processing.id).expect("summary");
        assert_eq!(s.processing, Some(ProcessingStage::Diarizing));
        idx.mark_processing(&processing.id, None).expect("clear");
        assert_eq!(idx.get_summary(&processing.id).expect("s").processing, None);
        assert!(matches!(
            idx.mark_processing(&MeetingId::parse("nope").expect("id"), None),
            Err(Error::MeetingNotFound(_))
        ));
    }

    #[test]
    fn counts_bytes_and_recent_names() {
        let mut idx = Index::open_memory().expect("open");
        let a = meeting("m-a", at(2026, 10, 30, 9, 0), None);
        let mut b = meeting("m-b", at(2026, 10, 31, 9, 0), None);
        let mut t = table();
        t.allocate(SpeakerSource::User, Some("Tom Reilly".into()));
        b.speakers = t.records().to_vec();
        let mut ta = SpeakerTable::new();
        ta.key_for_ax_name("priya  natarajan");
        let mut a = a;
        a.speakers = ta.records().to_vec();
        idx.upsert_meeting(&a, folder(), false).expect("a");
        idx.upsert_meeting(&b, folder(), false).expect("b");
        idx.set_folder_bytes(&a.id, 100).expect("bytes");
        idx.set_folder_bytes(&b.id, 50).expect("bytes");
        assert_eq!(idx.count_and_bytes().expect("cb"), (2, 150));
        let names = idx.recent_speaker_names(30).expect("names");
        assert_eq!(
            names,
            vec![
                ("Priya Natarajan".to_owned(), 2),
                ("Tom Reilly".to_owned(), 1)
            ]
        );
        assert_eq!(idx.recent_speaker_names(1).expect("names").len(), 2);
        assert_eq!(idx.all_ids().expect("ids").len(), 2);
        assert_eq!(idx.get_speakers(&b.id).expect("speakers").len(), 3);
    }

    #[test]
    fn rebuild_equals_incremental() {
        let d = tempfile::tempdir().expect("tempdir");
        let root = Utf8Path::from_path(d.path()).expect("utf8");
        crate::fixture_builder::build_fixture_root(root).expect("fixture");
        let paths = crate::paths::AppPaths::for_root(root);
        // An unreadable second folder rebuilds as unreadable.
        let broken = paths.meetings_dir.join("2026-10-01T09-00-00Z-zzzzzz");
        std::fs::create_dir_all(&broken).expect("mkdir");
        std::fs::write(broken.join("meeting.json"), "{").expect("write");

        let mut idx = Index::open_rw(&paths.db_path).expect("open");
        idx.index_folder(&broken).expect("index broken");
        let now = crate::fixture_builder::fixture_started_at();
        let snapshot = |idx: &Index| {
            (
                idx.list_meetings(SidebarScope::All, now, 0).expect("list"),
                idx.search("launch blocker", SidebarScope::All, 50, now, 0)
                    .expect("search"),
                idx.search("Teams", SidebarScope::All, 50, now, 0)
                    .expect("search"),
                idx.count_and_bytes().expect("cb"),
                idx.recent_speaker_names(30).expect("names"),
            )
        };
        let incremental = snapshot(&idx);
        let stats = idx.rebuild(&paths.meetings_dir).expect("rebuild");
        assert_eq!(
            stats,
            RebuildStats {
                indexed: 1,
                unreadable: 1
            }
        );
        let rebuilt = snapshot(&idx);
        pretty_assertions::assert_eq!(incremental, rebuilt);
        assert_eq!(incremental.0.len(), 2);
        assert!(
            incremental
                .0
                .iter()
                .any(|s| s.unreadable && s.started_at == at(2026, 10, 1, 9, 0))
        );
        assert!(incremental.1.hits > 0);
        assert!(
            incremental.2.groups[0]
                .hits
                .iter()
                .any(|h| h.kind == SearchHitKind::Frame)
        );
    }

    /// A zone with European DST rules for 2026 (CET +1, CEST +2 between 29 March 01:00 UTC and 25 October 01:00
    /// UTC), so the tests do not need a tz database.
    #[derive(Clone, Copy, Debug)]
    struct Berlin2026;

    impl Berlin2026 {
        const SUMMER_START: i64 = 1_774_746_000; // 2026-03-29T01:00:00Z
        const SUMMER_END: i64 = 1_792_890_000; // 2026-10-25T01:00:00Z

        fn offset_at_utc(t: i64) -> FixedOffset {
            let hours = if (Self::SUMMER_START..Self::SUMMER_END).contains(&t) {
                2
            } else {
                1
            };
            FixedOffset::east_opt(hours * 3600).expect("offset")
        }
    }

    impl TimeZone for Berlin2026 {
        type Offset = FixedOffset;
        fn from_offset(_: &FixedOffset) -> Self {
            Berlin2026
        }
        fn offset_from_local_date(
            &self,
            local: &chrono::NaiveDate,
        ) -> chrono::LocalResult<FixedOffset> {
            self.offset_from_local_datetime(&local.and_time(NaiveTime::MIN))
        }
        fn offset_from_local_datetime(
            &self,
            local: &chrono::NaiveDateTime,
        ) -> chrono::LocalResult<FixedOffset> {
            let candidates: Vec<FixedOffset> = [1, 2]
                .into_iter()
                .filter_map(|h| FixedOffset::east_opt(h * 3600))
                .filter(|o| {
                    let utc = local.and_utc().timestamp() - i64::from(o.local_minus_utc());
                    Self::offset_at_utc(utc) == *o
                })
                .collect();
            match candidates.as_slice() {
                [] => chrono::LocalResult::None,
                [o] => chrono::LocalResult::Single(*o),
                [a, b, ..] => {
                    // Earliest instant first: the larger offset is the earlier UTC time.
                    let (early, late) = if a.local_minus_utc() > b.local_minus_utc() {
                        (*a, *b)
                    } else {
                        (*b, *a)
                    };
                    chrono::LocalResult::Ambiguous(early, late)
                }
            }
        }
        fn offset_from_utc_date(&self, utc: &chrono::NaiveDate) -> FixedOffset {
            self.offset_from_utc_datetime(&utc.and_time(NaiveTime::MIN))
        }
        fn offset_from_utc_datetime(&self, utc: &chrono::NaiveDateTime) -> FixedOffset {
            Self::offset_at_utc(utc.and_utc().timestamp())
        }
    }

    #[test]
    fn week_scope_is_six_calendar_days_across_a_dst_change() {
        // Saturday 31 October 2026, 10:00 CET; DST ended on Sunday 25 October.
        let now = at(2026, 10, 31, 9, 0);
        // Local midnight 25 October was still CEST (+2): 24 October 22:00 UTC, not 23:00 (the fixed-offset sum).
        assert_eq!(
            scope_cutoff_in(SidebarScope::Week, now, &Berlin2026),
            Some(at(2026, 10, 24, 22, 0).timestamp())
        );
        assert_eq!(
            scope_cutoff_in(SidebarScope::Today, now, &Berlin2026),
            Some(at(2026, 10, 30, 23, 0).timestamp())
        );
        // The same at the spring change (29 March): a week later, midnight of the 29th was still CET (+1).
        let now = at(2026, 4, 4, 10, 0);
        assert_eq!(
            scope_cutoff_in(SidebarScope::Week, now, &Berlin2026),
            Some(at(2026, 3, 28, 23, 0).timestamp())
        );
        // On the change day itself, "today" starts at midnight in the offset of midnight, not of now.
        let now = at(2026, 10, 25, 12, 0);
        assert_eq!(
            scope_cutoff_in(SidebarScope::Today, now, &Berlin2026),
            Some(at(2026, 10, 24, 22, 0).timestamp())
        );
    }

    #[test]
    fn week_list_keeps_a_meeting_from_the_morning_six_days_ago_across_dst() {
        let mut idx = Index::open_memory().expect("index");
        idx.migrate().expect("migrate");
        // 25 October 2026 at 00:30 CEST (= 24 October 22:30 UTC), the first day of the week window.
        let early = meeting("m-early", at(2026, 10, 24, 22, 30), Some("early"));
        let dir = Utf8Path::new("/tmp/none");
        idx.upsert_meeting(&early, dir, false).expect("upsert");
        let now = at(2026, 10, 31, 9, 0);
        let ids: Vec<String> = idx
            .list_meetings_in(SidebarScope::Week, now, &Berlin2026)
            .expect("list")
            .into_iter()
            .map(|m| m.id.to_string())
            .collect();
        assert_eq!(ids, vec!["m-early"]);
    }

    #[test]
    fn local_midnight() {
        let now = at(2026, 10, 31, 0, 30);
        assert_eq!(
            local_midnight_unix(now, 0),
            at(2026, 10, 31, 0, 0).timestamp()
        );
        assert_eq!(
            local_midnight_unix(now, -60),
            at(2026, 10, 30, 1, 0).timestamp()
        );
        assert_eq!(
            local_midnight_unix(now, 120),
            at(2026, 10, 30, 22, 0).timestamp()
        );
        // Absurd offsets fall back to UTC instead of panicking.
        assert_eq!(
            local_midnight_unix(now, 100_000),
            at(2026, 10, 31, 0, 0).timestamp()
        );
    }
}
