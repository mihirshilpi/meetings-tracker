//! Meeting folder formats and the `MeetingStore` facade (BACKEND-SPEC 1.1.6–1.1.12, 5.1–5.8).

pub mod atomic;
pub mod frames;
pub mod journal;
pub mod layout;
pub mod markdown;
pub mod meeting_json;
pub mod speakers;
pub mod transcript;

use camino::{Utf8Path, Utf8PathBuf};

use crate::ids::{MeetingId, SegmentId, SpeakerKey};
use crate::ipc::{self, SpeakerSource};
use crate::paths::AppPaths;
use crate::{Error, Result};
use atomic::{atomic_write, io_err};
use frames::FrameIndex;
use layout::{AUDIO_DIR, FRAMES_DIR, THUMBS_DIR, TRANSCRIPT_MD};
use markdown::{MarkdownOptions, render_transcript_md_in};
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
        Ok(LoadedMeeting {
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
        tracing::info!(meeting = %id, target = %target, moved = relabels.len(), "segments relabelled");
        Ok((loaded.speakers, relabels, loaded.lines))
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
            &MarkdownOptions::default(),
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
}
