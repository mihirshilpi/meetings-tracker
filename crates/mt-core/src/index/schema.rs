//! SQL text per schema version (BACKEND-SPEC 5.6).

pub const SCHEMA_VERSION: u32 = 3;

/// Connection pragmas for the read-write connection (the read-only one skips `journal_mode`).
pub const PRAGMAS_RW: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
";

/// Full schema for version 1: `meetings`, `segments`, `frames`, the three FTS5 tables (`segments_fts`,
/// `meetings_fts`, `frames_fts`) and the triggers that keep them in sync.
///
/// `segments_fts` and `frames_fts` are external-content tables keyed by the implicit `rowid` of their content
/// table, so the index must never be `VACUUM`ed (that may renumber implicit rowids); `rebuild` repopulates instead.
pub const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL);

CREATE TABLE IF NOT EXISTS meetings (
  id              TEXT PRIMARY KEY,
  folder          TEXT NOT NULL,
  title           TEXT,
  title_source    TEXT NOT NULL DEFAULT 'none',
  app             TEXT NOT NULL,
  call_id         TEXT,
  started_at      TEXT NOT NULL,
  started_at_unix INTEGER NOT NULL,
  ended_at        TEXT,
  duration_ms     INTEGER NOT NULL DEFAULT 0,
  participants    TEXT NOT NULL DEFAULT '[]',
  frame_count     INTEGER NOT NULL DEFAULT 0,
  segment_count   INTEGER NOT NULL DEFAULT 0,
  recovered       INTEGER NOT NULL DEFAULT 0,
  truncated       INTEGER NOT NULL DEFAULT 0,
  unreadable      INTEGER NOT NULL DEFAULT 0,
  processing      TEXT,
  folder_bytes    INTEGER NOT NULL DEFAULT 0,
  indexed_mtime   INTEGER NOT NULL DEFAULT 0,
  speakers_json   TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS meetings_started ON meetings(started_at_unix DESC);

CREATE TABLE IF NOT EXISTS segments (
  meeting_id   TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  seg_id       TEXT NOT NULL,
  offset_ms    INTEGER NOT NULL,
  duration_ms  INTEGER NOT NULL,
  source       TEXT NOT NULL,
  speaker_key  TEXT NOT NULL,
  speaker_name TEXT NOT NULL,
  text         TEXT NOT NULL,
  PRIMARY KEY (meeting_id, seg_id)
);
CREATE INDEX IF NOT EXISTS segments_meeting_offset ON segments(meeting_id, offset_ms);

CREATE VIRTUAL TABLE IF NOT EXISTS segments_fts USING fts5(
  text, speaker_name UNINDEXED, meeting_id UNINDEXED,
  content='segments', content_rowid='rowid', tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS segments_ai AFTER INSERT ON segments BEGIN
  INSERT INTO segments_fts(rowid, text, speaker_name, meeting_id) VALUES (new.rowid, new.text, new.speaker_name, new.meeting_id);
END;
CREATE TRIGGER IF NOT EXISTS segments_ad AFTER DELETE ON segments BEGIN
  INSERT INTO segments_fts(segments_fts, rowid, text, speaker_name, meeting_id) VALUES ('delete', old.rowid, old.text, old.speaker_name, old.meeting_id);
END;
CREATE TRIGGER IF NOT EXISTS segments_au AFTER UPDATE ON segments BEGIN
  INSERT INTO segments_fts(segments_fts, rowid, text, speaker_name, meeting_id) VALUES ('delete', old.rowid, old.text, old.speaker_name, old.meeting_id);
  INSERT INTO segments_fts(rowid, text, speaker_name, meeting_id) VALUES (new.rowid, new.text, new.speaker_name, new.meeting_id);
END;

CREATE TABLE IF NOT EXISTS frames (
  meeting_id   TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  idx          INTEGER NOT NULL,
  offset_ms    INTEGER NOT NULL,
  file         TEXT NOT NULL,
  window_title TEXT,
  PRIMARY KEY (meeting_id, idx)
);
CREATE VIRTUAL TABLE IF NOT EXISTS frames_fts USING fts5(
  window_title, meeting_id UNINDEXED, content='frames', content_rowid='rowid', tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS frames_ai AFTER INSERT ON frames BEGIN
  INSERT INTO frames_fts(rowid, window_title, meeting_id) VALUES (new.rowid, new.window_title, new.meeting_id); END;
CREATE TRIGGER IF NOT EXISTS frames_ad AFTER DELETE ON frames BEGIN
  INSERT INTO frames_fts(frames_fts, rowid, window_title, meeting_id) VALUES ('delete', old.rowid, old.window_title, old.meeting_id); END;
CREATE TRIGGER IF NOT EXISTS frames_au AFTER UPDATE ON frames BEGIN
  INSERT INTO frames_fts(frames_fts, rowid, window_title, meeting_id) VALUES ('delete', old.rowid, old.window_title, old.meeting_id);
  INSERT INTO frames_fts(rowid, window_title, meeting_id) VALUES (new.rowid, new.window_title, new.meeting_id); END;

CREATE VIRTUAL TABLE IF NOT EXISTS meetings_fts USING fts5(
  title, participants, meeting_id UNINDEXED, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2'
);
"#;

/// Version 2: meeting groups. `meetings.group_id` / `group_source` mirror `meeting.json`; `groups` mirrors
/// `groups.json` (refreshed by the app at start and on every edit) so read-only clients can list and join by name.
/// `group_id` is deliberately not a foreign key: the folders are the truth and may name a group that is gone.
pub const SCHEMA_V2: &str = r#"
ALTER TABLE meetings ADD COLUMN group_id TEXT;
ALTER TABLE meetings ADD COLUMN group_source TEXT NOT NULL DEFAULT 'none';
CREATE INDEX IF NOT EXISTS meetings_group ON meetings(group_id, started_at_unix DESC);

CREATE TABLE IF NOT EXISTS groups (
  id           TEXT PRIMARY KEY,
  name         TEXT NOT NULL,
  colour_index INTEGER NOT NULL DEFAULT 0,
  icon         TEXT,
  position     INTEGER NOT NULL,
  rules_json   TEXT NOT NULL DEFAULT '{}'
);
"#;

/// Statement that reads the stored schema version (`PRAGMA user_version`).
pub const READ_VERSION: &str = "PRAGMA user_version";

/// Migration steps: `MIGRATIONS[i]` takes the database from version `i` to `i + 1`.
pub const MIGRATIONS: [&str; SCHEMA_VERSION as usize] = [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3];

/// Version 3: meetings carry the id of their recurring calendar series, so repeated meetings file together.
pub const SCHEMA_V3: &str = "
ALTER TABLE meetings ADD COLUMN series_id TEXT;
CREATE INDEX IF NOT EXISTS meetings_series ON meetings(series_id) WHERE series_id IS NOT NULL;
";
