//! Meeting folder formats and the `MeetingStore` facade (BACKEND-SPEC 1.1.6–1.1.12, 5.1–5.8).

pub mod atomic;
pub mod edits;
pub mod frames;
pub mod journal;
pub mod layout;
pub mod markdown;
pub mod marks;
pub mod meeting_json;
pub mod ocr;
pub mod speakers;
pub mod transcript;

use camino::{Utf8Path, Utf8PathBuf};

use crate::ids::{MeetingId, SegmentId, SpeakerKey};
use crate::ipc::{self, SpeakerSource};
use crate::paths::AppPaths;
use crate::{Error, Result};
use atomic::{atomic_write, io_err};
use edits::{EditBy, EditOp, EditRecord, SegmentRef, append_edits};
use frames::FrameIndex;
use layout::{AUDIO_DIR, FRAMES_DIR, THUMBS_DIR, TRANSCRIPT_MD};
use markdown::{MarkdownOptions, render_transcript_md_in};
use marks::Mark;
use meeting_json::{MeetingJson, TitleSource};
use speakers::{SpeakerStats, SpeakerTable};
use transcript::{TranscriptLine, read_transcript, rewrite_transcript};

/// Facade over one meeting folder: reads everything the UI needs and applies the user edits of UI-SPEC 10.3.
/// Writes go through `atomic`; the SQLite index is updated by the caller (Tauri crate) after each mutation.
///
/// The store does no locking: the caller (the Tauri crate) serialises mutations of one meeting, including against
/// the live recording pipeline that also rewrites `meeting.json`.
// Revision R4: section 1.1 names the facade and 1.5.2 uses `open`, `set_title`, `rename_speaker`; the method list below
// is the minimal set those call sites need.
pub struct MeetingStore {
    paths: AppPaths,
}

/// Everything in a meeting folder, loaded once.
pub struct LoadedMeeting {
    pub id: MeetingId,
    pub dir: Utf8PathBuf,
    pub meeting: MeetingJson,
    pub speakers: SpeakerTable,
    pub lines: Vec<TranscriptLine>,
    /// `transcript.jsonl` ended with a torn line (crash); `lines` holds what parsed.
    pub torn_tail: bool,
    pub frames: FrameIndex,
    /// Flagged moments (`marks.jsonl`), ordered by time.
    pub marks: Vec<Mark>,
}

impl LoadedMeeting {
    /// Per-speaker segment counts and speech time of `lines`.
    pub fn stats(&self) -> SpeakerStats {
        SpeakerStats::from_lines(&self.lines)
    }
}

/// Result of a speaker rename: the updated table, the segments that moved key, and the rewritten lines.
pub type RenameOutcome = (SpeakerTable, Vec<ipc::Relabel>, Vec<TranscriptLine>);

impl MeetingStore {
    /// A store resolving meeting folders against `paths.meetings_dir`.
    pub fn new(paths: AppPaths) -> Self {
        Self { paths }
    }

    /// The paths this store resolves meeting folders against.
    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    /// `meetings_dir/<id>`.
    pub fn meeting_dir(&self, id: &MeetingId) -> Utf8PathBuf {
        self.paths.meeting_dir(id)
    }

    /// Creates the folder skeleton (`frames/thumbs/`, `audio/`) and writes the initial `meeting.json`.
    /// Refuses the onboarding test id and an existing folder that already holds a `meeting.json`.
    pub fn create(&self, meeting: &MeetingJson) -> Result<Utf8PathBuf> {
        if meeting.id.is_test() {
            return Err(Error::InvalidId(meeting.id.to_string()));
        }
        let dir = self.meeting_dir(&meeting.id);
        if dir.join(layout::MEETING_JSON).exists() {
            return Err(io_err(
                &dir,
                std::io::Error::new(std::io::ErrorKind::AlreadyExists, "meeting folder exists"),
            ));
        }
        for sub in [dir.join(FRAMES_DIR).join(THUMBS_DIR), dir.join(AUDIO_DIR)] {
            std::fs::create_dir_all(&sub).map_err(|e| io_err(&sub, e))?;
        }
        atomic::fsync_dir(&self.paths.meetings_dir)?;
        meeting.write(&dir)?;
        tracing::info!(meeting = %meeting.id, %dir, "meeting folder created");
        Ok(dir)
    }

    /// Reads meeting.json, transcript.jsonl and frames.json. Missing folder -> `Error::MeetingNotFound`;
    /// unparseable meeting.json -> `Error::Unreadable`.
    pub fn open(&self, id: &MeetingId) -> Result<LoadedMeeting> {
        let dir = self.meeting_dir(id);
        if id.is_test() || !dir.is_dir() {
            return Err(Error::MeetingNotFound(id.clone()));
        }
        let meeting = MeetingJson::read(&dir).map_err(|e| Error::Unreadable {
            id: id.clone(),
            reason: e.to_string(),
        })?;
        let (lines, torn_tail) = read_transcript(&dir)?;
        let frames = FrameIndex::load(&dir)?;
        let speakers = SpeakerTable::from_json(&meeting);
        let marks = marks::read_marks(&dir)?;
        Ok(LoadedMeeting {
            marks,
            id: id.clone(),
            dir,
            meeting,
            speakers,
            lines,
            torn_tail,
            frames,
        })
    }

    /// `MeetingDetail{folder_path, has_audio, speakers}` for `get_meeting`.
    pub fn detail(&self, loaded: &LoadedMeeting) -> ipc::MeetingDetail {
        let stats = loaded.stats();
        ipc::MeetingDetail {
            summary: loaded.meeting.to_summary(None),
            speakers: loaded.speakers.to_ipc(&stats),
            folder_path: loaded.dir.to_string(),
            has_audio: has_audio(&loaded.dir),
            health: loaded.meeting.health.report(),
            audio: crate::kept_audio::detail_block(&loaded.dir, loaded.meeting.audio.as_ref()),
            has_backup: crate::kept_audio::has_backup(&loaded.dir),
            calendar: loaded.meeting.calendar.clone(),
            series_meetings: 0,
        }
    }

    /// Sets `title` with `title_source = user` and rewrites meeting.json + transcript.md.
    ///
    /// The title is trimmed and line breaks are collapsed; an empty title clears it (still `user`, so the observer
    /// does not overwrite the user's choice).
    pub fn set_title(&self, id: &MeetingId, title: Option<String>) -> Result<MeetingJson> {
        let mut loaded = self.open(id)?;
        let title = title
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|t| !t.is_empty());
        loaded.meeting.title = title;
        loaded.meeting.title_source = TitleSource::User;
        loaded.meeting.write(&loaded.dir)?;
        self.render_markdown(&loaded)?;
        tracing::info!(meeting = %id, "title set by user");
        Ok(loaded.meeting)
    }

    /// Puts the meeting in `group_id` (or in no group) and rewrites meeting.json. Nothing else in the folder
    /// depends on the group. Returns the record and whether it changed.
    pub fn set_group(
        &self,
        id: &MeetingId,
        group_id: Option<String>,
        source: crate::groups::GroupSource,
    ) -> Result<(MeetingJson, bool)> {
        let dir = self.meeting_dir(id);
        if !dir.is_dir() {
            return Err(crate::Error::MeetingNotFound(id.clone()));
        }
        let mut meeting = MeetingJson::read(&dir)?;
        if meeting.group_id == group_id && meeting.group_source == source {
            return Ok((meeting, false));
        }
        meeting.group_id = group_id;
        meeting.group_source = source;
        meeting.write(&dir)?;
        Ok((meeting, true))
    }

    /// `segment_id = Some`: only that line gets a new/user key; else `SpeakerTable::rename` + rewrite lines.
    /// Re-renders transcript.md. Returns the updated table and the relabels for `meeting://speakers_updated`.
    pub fn rename_speaker(
        &self,
        id: &MeetingId,
        key: &SpeakerKey,
        name: &str,
        segment_id: Option<&SegmentId>,
    ) -> Result<RenameOutcome> {
        if let Some(seg) = segment_id {
            return self.rename_segments(id, std::slice::from_ref(seg), name);
        }
        let mut loaded = self.open(id)?;
        let (surviving, removed) = loaded.speakers.rename(key, name)?;
        // Everything that now carries the name: the renamed speaker's lines plus, on a merge, the other one's.
        let named: Vec<SegmentRef> = loaded
            .lines
            .iter()
            .filter(|l| l.speaker_key == surviving || Some(&l.speaker_key) == removed.as_ref())
            .map(SegmentRef::of)
            .collect();
        let mut relabels = Vec::new();
        if let Some(removed) = removed {
            for l in loaded.lines.iter_mut().filter(|l| l.speaker_key == removed) {
                l.speaker_key = surviving.clone();
                l.speaker_source = SpeakerSource::User;
                relabels.push(ipc::Relabel {
                    segment_id: l.id.clone(),
                    speaker_key: surviving.clone(),
                });
            }
        }
        self.persist_relabel(&mut loaded)?;
        self.log_edits(
            &loaded.dir,
            vec![EditOp::SetSpeaker {
                segments: named,
                name: loaded.speakers.display_name(&surviving),
                whole_speaker: true,
            }],
        );
        tracing::info!(meeting = %id, key = %key, surviving = %surviving, moved = relabels.len(), "speaker renamed");
        Ok((loaded.speakers, relabels, loaded.lines))
    }

    /// Moves exactly `segment_ids` to the speaker named `name` (an existing record with that name, else a new
    /// `user` record), as the frontend's multi-segment rename does. Records left without segments are removed
    /// (except "me"). Unknown segment ids are `Error::InvalidId`.
    pub fn rename_segments(
        &self,
        id: &MeetingId,
        segment_ids: &[SegmentId],
        name: &str,
    ) -> Result<RenameOutcome> {
        let mut loaded = self.open(id)?;
        if let Some(missing) = segment_ids
            .iter()
            .find(|s| !loaded.lines.iter().any(|l| &l.id == *s))
        {
            return Err(Error::InvalidId(missing.to_string()));
        }
        let target = loaded.speakers.key_for_user_name(name)?;
        let mut relabels = Vec::new();
        let mut vacated = Vec::new();
        let moved: Vec<SegmentRef> = loaded
            .lines
            .iter()
            .filter(|l| segment_ids.contains(&l.id))
            .map(SegmentRef::of)
            .collect();
        for l in loaded
            .lines
            .iter_mut()
            .filter(|l| segment_ids.contains(&l.id) && l.speaker_key != target)
        {
            vacated.push(l.speaker_key.clone());
            l.speaker_key = target.clone();
            l.speaker_source = SpeakerSource::User;
            relabels.push(ipc::Relabel {
                segment_id: l.id.clone(),
                speaker_key: target.clone(),
            });
        }
        let stats = loaded.stats();
        for k in vacated {
            loaded.speakers.remove_unused(&k, &stats);
        }
        self.persist_relabel(&mut loaded)?;
        self.log_edits(
            &loaded.dir,
            vec![EditOp::SetSpeaker {
                segments: moved,
                name: loaded.speakers.display_name(&target),
                whole_speaker: false,
            }],
        );
        tracing::info!(meeting = %id, target = %target, moved = relabels.len(), "segments relabelled");
        Ok((loaded.speakers, relabels, loaded.lines))
    }

    /// Appends to the edit log. The edit itself is already on disk, so a log failure is reported, not returned.
    fn log_edits(&self, dir: &Utf8Path, ops: Vec<EditOp>) {
        let records: Vec<EditRecord> = ops.into_iter().map(EditRecord::now).collect();
        if let Err(e) = append_edits(dir, &records) {
            tracing::warn!(%dir, error = %e, "edit log: append failed");
        }
    }

    /// Replaces the text of one line (`by` says whether the user typed it or the vocabulary pass made it). The
    /// recogniser's wording is kept in `asr_text`. Text is trimmed and collapsed to one line; an empty text is
    /// rejected (delete the line instead). Returns the meeting as it now stands and whether anything changed.
    pub fn edit_segment_text(
        &self,
        id: &MeetingId,
        segment_id: &SegmentId,
        text: &str,
        by: EditBy,
    ) -> Result<(LoadedMeeting, bool)> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return Err(Error::Settings("transcript text must not be empty".into()));
        }
        let mut loaded = self.open(id)?;
        let line = loaded
            .lines
            .iter_mut()
            .find(|l| &l.id == segment_id)
            .ok_or_else(|| Error::InvalidId(segment_id.to_string()))?;
        if !line.set_text(&text) {
            return Ok((loaded, false));
        }
        let segment = SegmentRef::of(line);
        self.persist_text(&mut loaded)?;
        self.log_edits(&loaded.dir, vec![EditOp::SetText { segment, text, by }]);
        tracing::info!(meeting = %id, segment = %segment_id, ?by, "segment text edited");
        Ok((loaded, true))
    }

    /// Puts the recogniser's wording back on one line. Returns the meeting and whether anything changed.
    pub fn revert_segment_text(
        &self,
        id: &MeetingId,
        segment_id: &SegmentId,
    ) -> Result<(LoadedMeeting, bool)> {
        let mut loaded = self.open(id)?;
        let line = loaded
            .lines
            .iter_mut()
            .find(|l| &l.id == segment_id)
            .ok_or_else(|| Error::InvalidId(segment_id.to_string()))?;
        if !line.revert_text() {
            return Ok((loaded, false));
        }
        let segment = SegmentRef::of(line);
        self.persist_text(&mut loaded)?;
        self.log_edits(&loaded.dir, vec![EditOp::RevertText { segment }]);
        tracing::info!(meeting = %id, segment = %segment_id, "segment text reverted");
        Ok((loaded, true))
    }

    /// Removes `segment_ids` from the transcript for good: the words leave transcript.jsonl and transcript.md, and
    /// the edit log records only ids and times. Speakers left without lines are dropped (except "me"). Unknown ids
    /// are `Error::InvalidId`.
    pub fn delete_segments(
        &self,
        id: &MeetingId,
        segment_ids: &[SegmentId],
    ) -> Result<LoadedMeeting> {
        let mut loaded = self.open(id)?;
        if let Some(missing) = segment_ids
            .iter()
            .find(|s| !loaded.lines.iter().any(|l| &l.id == *s))
        {
            return Err(Error::InvalidId(missing.to_string()));
        }
        let (gone, kept): (Vec<TranscriptLine>, Vec<TranscriptLine>) =
            std::mem::take(&mut loaded.lines)
                .into_iter()
                .partition(|l| segment_ids.contains(&l.id));
        loaded.lines = kept;
        let stats = loaded.stats();
        for l in &gone {
            loaded.speakers.remove_unused(&l.speaker_key, &stats);
        }
        self.persist_relabel(&mut loaded)?;
        self.log_edits(
            &loaded.dir,
            vec![EditOp::Delete {
                segments: gone.iter().map(SegmentRef::of).collect(),
            }],
        );
        tracing::info!(meeting = %id, removed = gone.len(), "segments deleted");
        Ok(loaded)
    }

    /// Rewrites transcript.jsonl and transcript.md after a text change (speakers and meeting.json are untouched).
    fn persist_text(&self, loaded: &mut LoadedMeeting) -> Result<()> {
        transcript::sort_lines(&mut loaded.lines);
        rewrite_transcript(&loaded.dir, &loaded.lines)?;
        self.render_markdown(loaded)
    }

    /// Runs `correct` over every line the user has not edited by hand and applies what it changes, as one rewrite.
    /// `correct` gets the recogniser's wording and returns the corrected text (or the same text). A line whose
    /// current text came from an earlier vocabulary pass is corrected again from the recogniser's wording, so
    /// removing a term undoes its corrections. Returns the meeting and how many lines changed.
    pub fn apply_text_corrections(
        &self,
        id: &MeetingId,
        correct: &dyn Fn(&str) -> String,
    ) -> Result<(LoadedMeeting, usize)> {
        let mut loaded = self.open(id)?;
        let by_hand: std::collections::HashSet<SegmentId> = edits::read_edits(&loaded.dir)?
            .into_iter()
            .fold(std::collections::HashSet::new(), |mut set, r| {
                match r.op {
                    EditOp::SetText {
                        segment,
                        by: EditBy::User,
                        ..
                    } => {
                        set.insert(segment.id);
                    }
                    EditOp::RevertText { segment } => {
                        set.remove(&segment.id);
                    }
                    _ => {}
                }
                set
            });
        let mut ops = Vec::new();
        for l in loaded.lines.iter_mut().filter(|l| !by_hand.contains(&l.id)) {
            let original = l.asr_text.clone().unwrap_or_else(|| l.text.clone());
            let corrected = correct(&original);
            if corrected.trim().is_empty() {
                continue;
            }
            if l.set_text(&corrected) {
                ops.push(EditOp::SetText {
                    segment: SegmentRef::of(l),
                    text: corrected,
                    by: EditBy::Vocabulary,
                });
            }
        }
        let changed = ops.len();
        if changed > 0 {
            self.persist_text(&mut loaded)?;
            self.log_edits(&loaded.dir, ops);
            tracing::info!(meeting = %id, changed, "vocabulary corrections applied");
        }
        Ok((loaded, changed))
    }

    /// Adds a mark at `offset_ms` and re-renders transcript.md.
    pub fn add_mark(&self, id: &MeetingId, offset_ms: u64, note: Option<&str>) -> Result<Mark> {
        let dir = self.meeting_dir(id);
        if id.is_test() || !dir.is_dir() {
            return Err(Error::MeetingNotFound(id.clone()));
        }
        let mark = marks::add_mark(&dir, offset_ms, note)?;
        self.rerender(id);
        Ok(mark)
    }

    /// Sets or clears a mark's note and re-renders transcript.md.
    pub fn set_mark_note(&self, id: &MeetingId, mark_id: &str, note: Option<&str>) -> Result<Mark> {
        let mark = marks::set_mark_note(&self.meeting_dir(id), mark_id, note)?;
        self.rerender(id);
        Ok(mark)
    }

    /// Removes a mark and re-renders transcript.md. Returns whether it existed.
    pub fn delete_mark(&self, id: &MeetingId, mark_id: &str) -> Result<bool> {
        let removed = marks::delete_mark(&self.meeting_dir(id), mark_id)?;
        if removed {
            self.rerender(id);
        }
        Ok(removed)
    }

    /// Best-effort transcript.md refresh after a change that is already safely on disk.
    fn rerender(&self, id: &MeetingId) {
        if let Err(e) = self.open(id).and_then(|l| self.render_markdown(&l)) {
            tracing::warn!(meeting = %id, error = %e, "transcript.md: re-render failed");
        }
    }

    /// Refreshes denormalised names, rewrites transcript.jsonl and meeting.json, re-renders transcript.md.
    fn persist_relabel(&self, loaded: &mut LoadedMeeting) -> Result<()> {
        for l in &mut loaded.lines {
            l.speaker = Some(loaded.speakers.display_name(&l.speaker_key));
        }
        transcript::sort_lines(&mut loaded.lines);
        rewrite_transcript(&loaded.dir, &loaded.lines)?;
        let stats = loaded.stats();
        let dir = loaded.dir.clone();
        self.save_meeting_json(&dir, &mut loaded.meeting, &loaded.speakers, &stats)?;
        self.render_markdown(loaded)
    }

    /// Writes meeting.json (atomic) after a mutation; `participants` are re-derived from `stats` and `roster`.
    pub fn save_meeting_json(
        &self,
        dir: &Utf8Path,
        meeting: &mut MeetingJson,
        speakers: &SpeakerTable,
        stats: &SpeakerStats,
    ) -> Result<()> {
        meeting.speakers = speakers.records().to_vec();
        meeting.participants = speakers.participants(stats, &meeting.roster);
        meeting.write(dir)
    }

    /// Re-renders `transcript.md` from the folder contents.
    pub fn render_markdown(&self, loaded: &LoadedMeeting) -> Result<()> {
        let md = render_transcript_md_in(
            &loaded.meeting,
            &loaded.speakers,
            &loaded.lines,
            &loaded.frames,
            &MarkdownOptions {
                marks: loaded.marks.clone(),
                ..MarkdownOptions::default()
            },
            Some(&loaded.dir),
        );
        atomic_write(&loaded.dir.join(TRANSCRIPT_MD), md.as_bytes())
    }

    /// Size of the folder in bytes (for `meetings.folder_bytes` and `get_storage`).
    pub fn folder_bytes(&self, id: &MeetingId) -> Result<u64> {
        let dir = self.meeting_dir(id);
        if !dir.is_dir() {
            return Err(Error::MeetingNotFound(id.clone()));
        }
        Ok(dir_size(&dir))
    }
}

/// True when `audio/` holds at least one non-empty file.
pub fn has_audio(meeting_dir: &Utf8Path) -> bool {
    meeting_dir
        .join(AUDIO_DIR)
        .read_dir_utf8()
        .map(|rd| {
            rd.flatten().any(|e| {
                e.metadata()
                    .map(|m| m.is_file() && m.len() > 0)
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

/// Recursive size of the regular files under `dir` (symlinks are not followed; unreadable entries count as 0).
pub fn dir_size(dir: &Utf8Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = d.read_dir_utf8() else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path().to_owned());
            } else if ft.is_file() {
                total = total.saturating_add(e.metadata().map(|m| m.len()).unwrap_or(0));
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_builder::{FIXTURE_TITLE, build_fixture_root, fixture_id};

    fn fixture() -> (tempfile::TempDir, MeetingStore, MeetingId) {
        let d = tempfile::tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        let id = build_fixture_root(&root).expect("fixture");
        (d, MeetingStore::new(AppPaths::for_root(&root)), id)
    }

    #[test]
    fn open_errors() {
        let (_d, store, _) = fixture();
        let missing = MeetingId::parse("2020-01-01T00-00-00Z-aaaaaa").expect("id");
        assert!(matches!(
            store.open(&missing),
            Err(Error::MeetingNotFound(_))
        ));
        assert!(matches!(
            store.open(&MeetingId::parse(MeetingId::TEST).expect("id")),
            Err(Error::MeetingNotFound(_))
        ));
        let id = fixture_id().expect("id");
        std::fs::write(store.meeting_dir(&id).join(layout::MEETING_JSON), "{").expect("corrupt");
        assert!(matches!(store.open(&id), Err(Error::Unreadable { .. })));
    }

    #[test]
    fn create_refuses_existing_and_test_ids() {
        let (_d, store, id) = fixture();
        let loaded = store.open(&id).expect("open");
        assert!(store.create(&loaded.meeting).is_err());
        let mut test = loaded.meeting.clone();
        test.id = MeetingId::parse(MeetingId::TEST).expect("id");
        assert!(store.create(&test).is_err());
    }

    #[test]
    fn set_title_locks_user_source_and_rerenders() {
        let (_d, store, id) = fixture();
        let m = store
            .set_title(&id, Some("  Launch \n review ".into()))
            .expect("set");
        assert_eq!(m.title.as_deref(), Some("Launch review"));
        assert_eq!(m.title_source, TitleSource::User);
        let md = std::fs::read_to_string(store.meeting_dir(&id).join(TRANSCRIPT_MD)).expect("md");
        assert!(md.starts_with("# Launch review\n"));
        assert!(md.contains("- **Folder:** `"));
        let cleared = store.set_title(&id, Some("   ".into())).expect("clear");
        assert_eq!(cleared.title, None);
        assert_eq!(cleared.title_source, TitleSource::User);
        assert_ne!(cleared.title.as_deref(), Some(FIXTURE_TITLE));
    }

    #[test]
    fn rename_cluster_and_merge() {
        let (_d, store, id) = fixture();
        let unnamed = SpeakerKey::numbered(2);
        // Plain rename: no relabels, names refreshed on disk.
        let (table, relabels, lines) = store
            .rename_speaker(&id, &unnamed, "Dana Infra", None)
            .expect("rename");
        assert!(relabels.is_empty());
        assert_eq!(table.display_name(&unnamed), "Dana Infra");
        assert!(
            lines
                .iter()
                .filter(|l| l.speaker_key == unnamed)
                .all(|l| l.speaker.as_deref() == Some("Dana Infra"))
        );
        let reread = store.open(&id).expect("open");
        assert_eq!(reread.meeting.participants[0], "Priya Natarajan");
        assert!(
            reread
                .meeting
                .participants
                .contains(&"Dana Infra".to_owned())
        );

        // Merge into an existing name: every line of s2 moves to s1.
        let moved = lines.iter().filter(|l| l.speaker_key == unnamed).count();
        let (table, relabels, lines) = store
            .rename_speaker(&id, &unnamed, "priya natarajan", None)
            .expect("merge");
        assert_eq!(relabels.len(), moved);
        assert!(
            relabels
                .iter()
                .all(|r| r.speaker_key == SpeakerKey::numbered(1))
        );
        assert!(table.get(&unnamed).is_none());
        assert!(lines.iter().all(|l| l.speaker_key != unnamed));
        let reread = store.open(&id).expect("open");
        assert_eq!(reread.lines, lines);
        assert!(reread.speakers.get(&unnamed).is_none());
    }

    #[test]
    fn rename_single_and_multiple_segments() {
        let (_d, store, id) = fixture();
        let loaded = store.open(&id).expect("open");
        let tom_lines: Vec<SegmentId> = loaded
            .lines
            .iter()
            .filter(|l| l.speaker_key == SpeakerKey::numbered(3))
            .map(|l| l.id.clone())
            .collect();
        // One segment to a brand new name.
        let (table, relabels, _) = store
            .rename_speaker(
                &id,
                &SpeakerKey::numbered(3),
                "Guest Two",
                Some(&tom_lines[0]),
            )
            .expect("one");
        assert_eq!(relabels.len(), 1);
        let new_key = relabels[0].speaker_key.clone();
        assert_eq!(
            table.get(&new_key).map(|r| r.source),
            Some(SpeakerSource::User)
        );
        assert_eq!(new_key.as_str(), "s4");
        // The rest of Tom's segments to the same name in one call; Tom's record becomes unused and is dropped.
        let (table, relabels, lines) = store
            .rename_segments(&id, &tom_lines[1..], "guest two")
            .expect("many");
        assert_eq!(relabels.len(), tom_lines.len() - 1);
        assert!(table.get(&SpeakerKey::numbered(3)).is_none());
        assert!(
            lines
                .iter()
                .all(|l| l.speaker_key != SpeakerKey::numbered(3))
        );
        let bogus = SegmentId::parse("s-999999").expect("seg");
        assert!(matches!(
            store.rename_segments(&id, &[bogus], "x"),
            Err(Error::InvalidId(_))
        ));
    }

    #[test]
    fn folder_bytes_and_audio() {
        let (_d, store, id) = fixture();
        let dir = store.meeting_dir(&id);
        assert!(store.folder_bytes(&id).expect("bytes") > 0);
        assert!(!has_audio(&dir));
        std::fs::write(dir.join(AUDIO_DIR).join("system.wav"), [0u8; 10]).expect("write");
        assert!(has_audio(&dir));
    }

    #[test]
    fn edit_revert_delete_and_log() {
        let (_tmp, store, id) = fixture();
        let loaded = store.open(&id).unwrap();
        let first = loaded.lines[0].clone();
        let second = loaded.lines[1].clone();
        let n = loaded.lines.len();

        let (after, changed) = store
            .edit_segment_text(&id, &first.id, "  Corrected\n text ", EditBy::User)
            .unwrap();
        assert!(changed);
        assert_eq!(after.lines[0].text, "Corrected text");
        assert_eq!(
            after.lines[0].asr_text.as_deref(),
            Some(first.text.as_str())
        );
        let md = std::fs::read_to_string(after.dir.join(TRANSCRIPT_MD)).unwrap();
        assert!(md.contains("Corrected text"));
        let (_, changed) = store
            .edit_segment_text(&id, &first.id, "Corrected text", EditBy::User)
            .unwrap();
        assert!(!changed);
        assert!(
            store
                .edit_segment_text(&id, &first.id, "  ", EditBy::User)
                .is_err()
        );

        let (after, changed) = store.revert_segment_text(&id, &first.id).unwrap();
        assert!(changed);
        assert_eq!(after.lines[0].text, first.text);
        assert!(!store.revert_segment_text(&id, &first.id).unwrap().1);

        let after = store
            .delete_segments(&id, std::slice::from_ref(&second.id))
            .unwrap();
        assert_eq!(after.lines.len(), n - 1);
        let reopened = store.open(&id).unwrap();
        assert!(reopened.lines.iter().all(|l| l.id != second.id));
        let md = std::fs::read_to_string(reopened.dir.join(TRANSCRIPT_MD)).unwrap();
        assert!(
            !md.contains(second.text.trim()),
            "deleted words stay in transcript.md"
        );
        let log =
            std::fs::read_to_string(reopened.dir.join(layout::TRANSCRIPT_EDITS_JSONL)).unwrap();
        assert!(
            !log.contains(second.text.trim()),
            "deleted words must not be logged"
        );
        let ops: Vec<_> = edits::read_edits(&reopened.dir).unwrap();
        assert_eq!(ops.len(), 3);
        assert!(matches!(ops[2].op, EditOp::Delete { .. }));
        assert!(matches!(
            store.delete_segments(&id, std::slice::from_ref(&second.id)),
            Err(Error::InvalidId(_))
        ));
    }

    #[test]
    fn corrections_skip_hand_edited_lines_and_can_be_undone() {
        let (_tmp, store, id) = fixture();
        let loaded = store.open(&id).unwrap();
        let hand = loaded.lines[0].id.clone();
        store
            .edit_segment_text(&id, &hand, "typed by hand", EditBy::User)
            .unwrap();
        let shout = |t: &str| t.to_uppercase();
        let (after, changed) = store.apply_text_corrections(&id, &shout).unwrap();
        assert_eq!(changed, after.lines.len() - 1);
        assert_eq!(after.lines[0].text, "typed by hand");
        assert!(
            after.lines[1..]
                .iter()
                .all(|l| l.text == l.text.to_uppercase())
        );
        // A pass that changes nothing restores the recogniser's wording everywhere it had been corrected.
        let same = |t: &str| t.to_owned();
        let (after, changed) = store.apply_text_corrections(&id, &same).unwrap();
        assert_eq!(changed, after.lines.len() - 1);
        assert!(after.lines[1..].iter().all(|l| l.asr_text.is_none()));
        assert_eq!(after.lines[0].text, "typed by hand");
    }

    #[test]
    fn renames_are_logged_and_marks_render() {
        let (_tmp, store, id) = fixture();
        let loaded = store.open(&id).unwrap();
        let seg = loaded.lines[0].id.clone();
        store
            .rename_segments(&id, std::slice::from_ref(&seg), "Priya")
            .unwrap();
        let ops = edits::read_edits(&loaded.dir).unwrap();
        assert!(matches!(
            &ops[0].op,
            EditOp::SetSpeaker { segments, name, whole_speaker: false } if segments.len() == 1 && name == "Priya"
        ));
        let mark = store.add_mark(&id, 1_000, Some("check this")).unwrap();
        let md = std::fs::read_to_string(loaded.dir.join(TRANSCRIPT_MD)).unwrap();
        assert!(md.contains("Marked** — check this"), "{md}");
        store.set_mark_note(&id, &mark.id, None).unwrap();
        assert!(store.delete_mark(&id, &mark.id).unwrap());
        let md = std::fs::read_to_string(loaded.dir.join(TRANSCRIPT_MD)).unwrap();
        assert!(!md.contains("Marked**"));
    }
}
