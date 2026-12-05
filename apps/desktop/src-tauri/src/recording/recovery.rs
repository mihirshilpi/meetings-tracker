//! Launch-time recovery (BACKEND-SPEC 3.4, table 5.8): acts on `mt_core::store::journal::scan_for_recovery`.
//!
//! [`recover`] does the file and index work of the decision table and reports one [`RecoveryAction`] per item; the
//! caller (bootstrap) emits `meeting://recovered` for [`RecoveryAction::FinishedRecording`] and queues processing
//! for it and for [`RecoveryAction::ResumedProcessing`] (see [`processing_job`]).

use chrono::{Duration as ChronoDuration, Utc};
use mt_core::index::Index;
use mt_core::paths::AppPaths;
use mt_core::store::journal::{
    ActivePointer, ProcessingJournal, RecordingJournal, RecoveryItem, repair_wav_header,
};
use mt_core::store::layout::AUDIO_DIR;
use mt_core::store::meeting_json::MeetingJson;
use mt_core::store::transcript::{read_transcript, rewrite_transcript, sort_lines};

use super::processing::ProcessingJob;

/// What recovery did for one item (for logging and tests).
#[derive(Clone, Debug, PartialEq)]
pub enum RecoveryAction {
    FinishedRecording {
        id: mt_core::ids::MeetingId,
    },
    ResumedProcessing {
        id: mt_core::ids::MeetingId,
        stage: mt_core::ipc::ProcessingStage,
        attempt: u32,
    },
    Reindexed {
        id: mt_core::ids::MeetingId,
    },
    MarkedUnreadable {
        id: mt_core::ids::MeetingId,
    },
    DeletedRow {
        id: mt_core::ids::MeetingId,
    },
    SkippedOtherInstance {
        id: mt_core::ids::MeetingId,
        pid: u32,
    },
}

/// The processing job a recovery action asks for, if any.
pub fn processing_job(action: &RecoveryAction) -> Option<ProcessingJob> {
    match action {
        RecoveryAction::FinishedRecording { id } => Some(ProcessingJob {
            meeting_id: id.clone(),
            from: mt_core::ipc::ProcessingStage::Finalising,
            force: false,
            attempt: 1,
        }),
        RecoveryAction::ResumedProcessing { id, stage, attempt } => Some(ProcessingJob {
            meeting_id: id.clone(),
            from: *stage,
            force: false,
            attempt: *attempt,
        }),
        _ => None,
    }
}

/// Runs the decision table; emits `meeting://recovered` per recovered meeting and queues processing.
///
/// This function does the file and index side; emitting and queuing are the caller's (it owns the event sink and
/// the runner). One failing item is logged and does not stop the others.
pub async fn recover(
    paths: &AppPaths,
    index: &mut Index,
    items: Vec<RecoveryItem>,
) -> crate::Result<Vec<RecoveryAction>> {
    let mut actions = Vec::with_capacity(items.len());
    for item in items {
        let id = item.id().clone();
        let result = match item {
            RecoveryItem::UnfinishedRecording { id, journal } => {
                if journal
                    .is_live_elsewhere(Utc::now(), &mt_capture::supervisor::signals::pid_alive)
                {
                    tracing::warn!(meeting_id = %id, pid = journal.pid, "another instance is recording; skipped");
                    Ok(RecoveryAction::SkippedOtherInstance {
                        id,
                        pid: journal.pid,
                    })
                } else {
                    finish_recording(paths, index, &id, &journal)
                }
            }
            RecoveryItem::UnfinishedProcessing { id, stage, attempt } => {
                if let Err(e) = index.mark_processing(&id, Some(stage)) {
                    tracing::debug!(meeting_id = %id, error = %e, "mark_processing during recovery");
                }
                Ok(RecoveryAction::ResumedProcessing {
                    id,
                    stage,
                    attempt: attempt.saturating_add(1),
                })
            }
            RecoveryItem::Unindexed { id } => index
                .index_folder(&paths.meeting_dir(&id))
                .map(|_| RecoveryAction::Reindexed { id })
                .map_err(Into::into),
            RecoveryItem::Unreadable { id, reason } => index
                .upsert_unreadable(&id, &paths.meeting_dir(&id), &reason)
                .map(|()| RecoveryAction::MarkedUnreadable { id })
                .map_err(Into::into),
            RecoveryItem::Orphan { id } => index
                .delete_meeting(&id)
                .map(|()| RecoveryAction::DeletedRow { id })
                .map_err(Into::into),
        };
        match result {
            Ok(action) => {
                tracing::info!(?action, "recovery");
                actions.push(action);
            }
            Err(e) => tracing::error!(meeting_id = %id, error = %e, "recovery item failed"),
        }
    }
    Ok(actions)
}

/// `.recording.json` with a dead pid: close the meeting as it was at the last heartbeat (table 5.8 row 2).
fn finish_recording(
    paths: &AppPaths,
    index: &mut Index,
    id: &mt_core::ids::MeetingId,
    journal: &RecordingJournal,
) -> crate::Result<RecoveryAction> {
    let dir = paths.meeting_dir(id);
    let mut meeting = match MeetingJson::read(&dir) {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!(meeting_id = %id, error = %e, "unfinished recording has no readable meeting.json");
            index.upsert_unreadable(id, &dir, &e.to_string())?;
            RecordingJournal::remove(&dir)?;
            clear_active_pointer(paths, id);
            return Ok(RecoveryAction::MarkedUnreadable { id: id.clone() });
        }
    };
    let (mut lines, torn) = read_transcript(&dir)?;
    if torn {
        // The torn tail was never fsynced; drop it so the file parses cleanly.
        sort_lines(&mut lines);
        rewrite_transcript(&dir, &lines)?;
    }
    for wav in ["system.wav", "mic.wav"] {
        let path = dir.join(AUDIO_DIR).join(wav);
        if path.exists() {
            match repair_wav_header(&path) {
                Ok(bytes) => tracing::info!(%path, bytes, "wav header repaired"),
                Err(e) => tracing::warn!(%path, error = %e, "wav header repair failed"),
            }
        }
    }
    let last_end = lines.iter().map(|l| l.end_ms()).max().unwrap_or(0);
    let by_segments = meeting.started_at
        + ChronoDuration::milliseconds(i64::try_from(last_end).unwrap_or(i64::MAX / 2));
    let ended_at = journal.last_heartbeat.max(by_segments);
    meeting.ended_at = Some(ended_at);
    meeting.duration_ms =
        u64::try_from((ended_at - meeting.started_at).num_milliseconds()).unwrap_or(0);
    meeting.recovered = true;
    meeting.truncated = true;
    meeting.streams.mic |= journal.streams.mic;
    meeting.streams.system |= journal.streams.system;
    meeting.streams.snapshots |= journal.streams.snapshots;
    meeting.streams.names |= journal.streams.names;
    meeting.health.finalise_recovered(
        meeting.duration_ms,
        mt_core::health::FinishFacts {
            segments: u32::try_from(lines.len()).unwrap_or(u32::MAX),
            frames: meeting.frame_count,
        },
    );
    meeting.notes.push(format!(
        "recovered at launch; last segment at {}",
        mt_core::time::format_mm_ss(last_end)
    ));
    meeting.write(&dir)?;
    ProcessingJournal {
        stage: mt_core::ipc::ProcessingStage::Finalising,
        started_at: Utc::now(),
        attempt: 1,
    }
    .write(&dir)?;
    RecordingJournal::remove(&dir)?;
    clear_active_pointer(paths, id);
    index.upsert_meeting(&meeting, &dir, false)?;
    index.mark_processing(id, Some(mt_core::ipc::ProcessingStage::Finalising))?;
    Ok(RecoveryAction::FinishedRecording { id: id.clone() })
}

fn clear_active_pointer(paths: &AppPaths, id: &mt_core::ids::MeetingId) {
    match ActivePointer::read(paths) {
        Ok(Some(p)) if &p.meeting_id == id => {
            if let Err(e) = ActivePointer::clear(paths) {
                tracing::warn!(error = %e, "active pointer clear failed");
            }
        }
        Ok(_) => {}
        Err(e) => tracing::debug!(error = %e, "active pointer unreadable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mt_core::ids::{MeetingId, SegmentId, SpeakerKey};
    use mt_core::ipc::{App, EngineKind, ProcessingStage, Source, SpeakerSource};
    use mt_core::store::journal::scan_for_recovery;
    use mt_core::store::transcript::{TranscriptLine, TranscriptWriter};

    fn setup() -> (tempfile::TempDir, AppPaths, Index) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8PathBuf::from_path_buf(tmp.path().to_path_buf()).expect("utf8");
        let paths = AppPaths::for_root(&root);
        paths.ensure_dirs().expect("dirs");
        let mut index = Index::open_memory().expect("index");
        index.migrate().expect("migrate");
        (tmp, paths, index)
    }

    fn meeting(
        paths: &AppPaths,
        minutes_ago: i64,
    ) -> (MeetingId, camino::Utf8PathBuf, MeetingJson) {
        let started = Utc::now() - ChronoDuration::minutes(minutes_ago);
        let id = MeetingId::new(started);
        let m = MeetingJson::new(id.clone(), App::Teams, started, None, EngineKind::Orukeet);
        let dir = mt_core::store::MeetingStore::new(paths.clone())
            .create(&m)
            .expect("create");
        (id, dir, m)
    }

    #[tokio::test]
    async fn unfinished_recording_is_closed() {
        let (_tmp, paths, mut index) = setup();
        let (id, dir, m) = meeting(&paths, 10);
        let mut w = TranscriptWriter::open(&dir).expect("writer");
        w.append(&TranscriptLine {
            id: SegmentId::new(Source::Mic, 0),
            offset_ms: 60_000,
            duration_ms: 2_000,
            source: Source::Mic,
            speaker_key: SpeakerKey::me(),
            speaker: Some("Me".into()),
            speaker_source: SpeakerSource::Mic,
            text: "hello".into(),
            words: vec![],
            engine: "t".into(),
            truncated: false,
            asr_text: None,
        })
        .expect("append");
        // A torn tail.
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join("transcript.jsonl"))
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"{\"id\":\"m-0000"))
            .expect("torn");
        let mut j = RecordingJournal::start(id.clone(), 0, m.started_at, App::Teams, None);
        j.last_heartbeat = m.started_at + ChronoDuration::seconds(30);
        j.write(&dir).expect("journal");
        ActivePointer {
            meeting_id: id.clone(),
            pid: 0,
            started_at: m.started_at,
        }
        .write(&paths)
        .expect("active");

        let items = scan_for_recovery(&paths, &index, &|_| false).expect("scan");
        let actions = recover(&paths, &mut index, items).await.expect("recover");
        assert_eq!(
            actions,
            vec![RecoveryAction::FinishedRecording { id: id.clone() }]
        );
        let job = processing_job(&actions[0]).expect("job");
        assert_eq!(job.from, ProcessingStage::Finalising);

        let m = MeetingJson::read(&dir).expect("read");
        assert!(m.recovered && m.truncated);
        // ended_at = max(heartbeat, started + last segment end = 62 s).
        assert_eq!(
            m.ended_at,
            Some(m.started_at + ChronoDuration::milliseconds(62_000))
        );
        assert_eq!(m.duration_ms, 62_000);
        assert!(m.notes.iter().any(|n| n.contains("recovered at launch")));
        assert!(RecordingJournal::read(&dir).expect("read").is_none());
        assert!(ProcessingJournal::read(&dir).expect("read").is_some());
        assert!(ActivePointer::read(&paths).expect("read").is_none());
        let (lines, torn) = read_transcript(&dir).expect("transcript");
        assert_eq!(lines.len(), 1);
        assert!(!torn);
        assert_eq!(
            index.get_summary(&id).expect("row").processing,
            Some(ProcessingStage::Finalising)
        );
    }

    #[tokio::test]
    async fn processing_unindexed_and_orphans() {
        let (_tmp, paths, mut index) = setup();
        let (pid_id, pdir, _) = meeting(&paths, 30);
        ProcessingJournal {
            stage: ProcessingStage::Diarizing,
            started_at: Utc::now(),
            attempt: 2,
        }
        .write(&pdir)
        .expect("pj");
        let (un_id, _, _) = meeting(&paths, 20);
        let (orphan_id, odir, om) = meeting(&paths, 40);
        index.upsert_meeting(&om, &odir, false).expect("row");
        std::fs::remove_dir_all(&odir).expect("rm");
        let bad_started = Utc::now() - ChronoDuration::minutes(50);
        let bad_id = MeetingId::new(bad_started);
        let bad_dir = paths.meeting_dir(&bad_id);
        std::fs::create_dir_all(&bad_dir).expect("mkdir");
        std::fs::write(bad_dir.join("meeting.json"), b"{not json").expect("w");

        let items = scan_for_recovery(&paths, &index, &|_| false).expect("scan");
        let actions = recover(&paths, &mut index, items).await.expect("recover");
        assert!(actions.contains(&RecoveryAction::ResumedProcessing {
            id: pid_id.clone(),
            stage: ProcessingStage::Diarizing,
            attempt: 3
        }));
        assert!(actions.contains(&RecoveryAction::Reindexed { id: un_id.clone() }));
        assert!(actions.contains(&RecoveryAction::DeletedRow {
            id: orphan_id.clone()
        }));
        assert!(actions.contains(&RecoveryAction::MarkedUnreadable { id: bad_id.clone() }));
        assert!(index.get_summary(&un_id).is_ok());
        assert!(index.get_summary(&orphan_id).is_err());
        assert!(index.get_summary(&bad_id).expect("row").unreadable);
        let job = processing_job(&RecoveryAction::ResumedProcessing {
            id: pid_id,
            stage: ProcessingStage::Diarizing,
            attempt: 3,
        })
        .expect("job");
        assert_eq!(job.attempt, 3);
        assert!(processing_job(&RecoveryAction::Reindexed { id: un_id }).is_none());
    }
}
