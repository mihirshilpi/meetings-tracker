//! `marks.jsonl`: moments the user flagged during or after a meeting, each with an optional one-line note.
//!
//! A mark is appended while recording (the global shortcut) or later from the transcript. Notes are edited and marks
//! removed by rewriting the small file atomically.

use camino::Utf8Path;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::atomic::{AppendLog, atomic_write, io_err, json_err, parse_jsonl_tolerant};
use super::layout::MARKS_JSONL;
use crate::{Error, Result};

/// Longest note kept (characters); longer notes are cut.
pub const MAX_NOTE_CHARS: usize = 280;

/// One flagged moment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Mark {
    /// Short id, unique within the meeting.
    pub id: String,
    /// Meeting-relative time of the moment.
    pub offset_ms: u64,
    /// One line, or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// A note made safe to store: one line, trimmed, at most [`MAX_NOTE_CHARS`]; empty becomes `None`.
pub fn clean_note(note: Option<&str>) -> Option<String> {
    let joined = note?.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        return None;
    }
    Some(joined.chars().take(MAX_NOTE_CHARS).collect())
}

/// Every mark of the meeting, ordered by time. A missing file is no marks.
pub fn read_marks(meeting_dir: &Utf8Path) -> Result<Vec<Mark>> {
    let path = meeting_dir.join(MARKS_JSONL);
    let mut marks: Vec<Mark> = match std::fs::read(&path) {
        Ok(bytes) => parse_jsonl_tolerant(&path, &bytes).0,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(io_err(&path, e)),
    };
    marks.sort_by_key(|m| m.offset_ms);
    Ok(marks)
}

/// Appends a mark at `offset_ms` and returns it.
pub fn add_mark(meeting_dir: &Utf8Path, offset_ms: u64, note: Option<&str>) -> Result<Mark> {
    let mark = Mark {
        id: crate::ids::shortid(),
        offset_ms,
        note: clean_note(note),
        created_at: Utc::now(),
    };
    let path = meeting_dir.join(MARKS_JSONL);
    let json = serde_json::to_string(&mark).map_err(|e| json_err(&path, e))?;
    AppendLog::open(&path)?.append_line(&json)?;
    Ok(mark)
}

fn write_marks(meeting_dir: &Utf8Path, marks: &[Mark]) -> Result<()> {
    let path = meeting_dir.join(MARKS_JSONL);
    let mut buf = Vec::new();
    for m in marks {
        serde_json::to_writer(&mut buf, m).map_err(|e| json_err(&path, e))?;
        buf.push(b'\n');
    }
    atomic_write(&path, &buf)
}

/// Sets or clears the note of mark `id`. Unknown id -> `Error::InvalidId`.
pub fn set_mark_note(meeting_dir: &Utf8Path, id: &str, note: Option<&str>) -> Result<Mark> {
    let mut marks = read_marks(meeting_dir)?;
    let m = marks
        .iter_mut()
        .find(|m| m.id == id)
        .ok_or_else(|| Error::InvalidId(id.to_owned()))?;
    m.note = clean_note(note);
    let out = m.clone();
    write_marks(meeting_dir, &marks)?;
    Ok(out)
}

/// Removes mark `id`. Returns whether it existed.
pub fn delete_mark(meeting_dir: &Utf8Path, id: &str) -> Result<bool> {
    let mut marks = read_marks(meeting_dir)?;
    let before = marks.len();
    marks.retain(|m| m.id != id);
    if marks.len() == before {
        return Ok(false);
    }
    write_marks(meeting_dir, &marks)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_edit_delete_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = Utf8Path::from_path(tmp.path()).unwrap();
        assert!(read_marks(dir).unwrap().is_empty());
        let late = add_mark(dir, 90_000, Some("  follow up\nwith Priya  ")).unwrap();
        let early = add_mark(dir, 5_000, None).unwrap();
        assert_eq!(late.note.as_deref(), Some("follow up with Priya"));
        let marks = read_marks(dir).unwrap();
        assert_eq!(
            marks.iter().map(|m| m.offset_ms).collect::<Vec<_>>(),
            [5_000, 90_000]
        );
        let edited = set_mark_note(dir, &early.id, Some("decision")).unwrap();
        assert_eq!(edited.note.as_deref(), Some("decision"));
        assert_eq!(set_mark_note(dir, &late.id, Some("  ")).unwrap().note, None);
        assert!(matches!(
            set_mark_note(dir, "nope", None),
            Err(Error::InvalidId(_))
        ));
        assert!(delete_mark(dir, &late.id).unwrap());
        assert!(!delete_mark(dir, &late.id).unwrap());
        assert_eq!(read_marks(dir).unwrap(), vec![edited]);
    }

    #[test]
    fn long_notes_are_cut_on_a_character_boundary() {
        let note = "é".repeat(MAX_NOTE_CHARS + 50);
        assert_eq!(
            clean_note(Some(&note)).unwrap().chars().count(),
            MAX_NOTE_CHARS
        );
    }
}
