//! Kept-audio housekeeping that needs the app's state: the retention sweep and what a meeting's menu can do with
//! its audio (pin, delete, run again, restore). The file handling itself is `mt_core::kept_audio`.

use std::sync::Arc;

use chrono::Utc;
use mt_core::ids::MeetingId;
use mt_core::index::Index;
use mt_core::ipc::{ProcessingStage, Settings};
use mt_core::kept_audio::{self, PurgeReason, SweepReport};
use mt_core::paths::AppPaths;
use mt_core::store::meeting_json::MeetingJson;
use parking_lot::{Mutex, RwLock};

use crate::events::{self, EventSink};
use crate::recording::processing::{ProcessingJob, ProcessingRunner};

/// What "run again" does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReprocessMode {
    /// Detect speakers again on the existing transcript.
    Speakers,
    /// Transcribe the audio again, then detect speakers.
    Transcript,
}

/// The pieces of app state these operations use.
#[derive(Clone)]
pub struct AudioKeep {
    pub paths: Arc<RwLock<AppPaths>>,
    pub settings: Arc<RwLock<Settings>>,
    pub index: Arc<Mutex<Index>>,
    pub events: Arc<dyn EventSink>,
    pub processing: Arc<ProcessingRunner>,
}

impl AudioKeep {
    /// After a meeting's audio or `meeting.json` changed outside processing: refresh its index row, tell the UI.
    fn refresh(&self, id: &MeetingId) {
        let dir = self.paths.read().meeting_dir(id);
        let Ok(meeting) = MeetingJson::read(&dir) else {
            return;
        };
        let summary = {
            let mut index = self.index.lock();
            if let Err(e) = index.set_folder_bytes(id, mt_core::store::dir_size(&dir)) {
                tracing::debug!(meeting_id = %id, error = %e, "index: folder size not updated");
            }
            index
                .get_summary(id)
                .unwrap_or_else(|_| meeting.to_summary(None))
        };
        events::emit_meeting_updated(self.events.as_ref(), &summary);
    }

    fn storage_changed(&self) {
        let paths = self.paths.read().clone();
        match crate::storage::compute(&paths) {
            Ok(s) => events::emit_storage_changed(self.events.as_ref(), &s),
            Err(e) => tracing::warn!(error = %e, "storage computation failed"),
        }
    }

    /// Removes audio older than the retention setting. Blocking (walks the meeting folders).
    pub fn sweep(&self) -> SweepReport {
        let paths = self.paths.read().clone();
        let retention = self.settings.read().audio_retention;
        let report = kept_audio::run_sweep(&paths.meetings_dir, retention, Utc::now(), &|id| {
            paths.meeting_dir(id)
        });
        for (id, why) in &report.errors {
            tracing::warn!(meeting_id = %id, error = %why, "audio sweep: meeting skipped");
        }
        if !report.purged.is_empty() {
            tracing::info!(
                meetings = report.purged.len(),
                bytes = report.bytes,
                ?retention,
                "audio sweep: removed audio past retention"
            );
            for id in &report.purged {
                self.refresh(id);
            }
            self.storage_changed();
        }
        report
    }

    fn ensure_idle(&self, id: &MeetingId, live: Option<&MeetingId>) -> crate::Result<()> {
        if live == Some(id) {
            return Err(crate::Error::Recording);
        }
        if self.processing.is_running(id) {
            return Err(crate::Error::Busy("the meeting is still processing".into()));
        }
        Ok(())
    }

    /// "Keep Audio Forever" on or off.
    pub fn set_pinned(&self, id: &MeetingId, pinned: bool) -> crate::Result<()> {
        let dir = self.paths.read().meeting_dir(id);
        kept_audio::set_audio_pinned(&dir, pinned)?;
        self.refresh(id);
        Ok(())
    }

    /// "Delete Audio": removes this meeting's audio now and clears its pin.
    pub fn delete_audio(&self, id: &MeetingId, live: Option<&MeetingId>) -> crate::Result<u64> {
        self.ensure_idle(id, live)?;
        let dir = self.paths.read().meeting_dir(id);
        let freed = kept_audio::purge_meeting_audio(&dir, PurgeReason::User, Utc::now())?;
        kept_audio::set_audio_pinned(&dir, false)?;
        self.refresh(id);
        self.storage_changed();
        Ok(freed)
    }

    /// Checks that the meeting can run again and backs up its transcript. Blocking.
    pub fn check_reprocess(
        &self,
        id: &MeetingId,
        mode: ReprocessMode,
        live: Option<&MeetingId>,
    ) -> crate::Result<()> {
        self.ensure_idle(id, live)?;
        let dir = self.paths.read().meeting_dir(id);
        if !dir.is_dir() {
            return Err(mt_core::Error::MeetingNotFound(id.clone()).into());
        }
        let playable = kept_audio::playable_files(&dir);
        let has_system = playable
            .iter()
            .any(|f| f.stream == kept_audio::AudioStream::System);
        if playable.is_empty() || (mode == ReprocessMode::Speakers && !has_system) {
            return Err(crate::Error::Internal(
                "this meeting has no audio to run again".into(),
            ));
        }
        let backup = kept_audio::backup_transcript(&dir, Utc::now())?;
        tracing::info!(meeting_id = %id, ?mode, %backup, "re-run: previous transcript backed up");
        Ok(())
    }

    /// Queues the re-run (call from the async runtime). Progress arrives as `meeting://processing`.
    pub fn queue_reprocess(&self, id: &MeetingId, mode: ReprocessMode) -> crate::Result<()> {
        self.processing.enqueue(ProcessingJob {
            meeting_id: id.clone(),
            from: match mode {
                ReprocessMode::Speakers => ProcessingStage::Diarizing,
                ReprocessMode::Transcript => ProcessingStage::Transcribing,
            },
            force: true,
            attempt: 1,
        })
    }

    /// "Restore Previous Transcript": puts the newest backup back. `false` when there is none. Blocking.
    pub fn restore_files(&self, id: &MeetingId, live: Option<&MeetingId>) -> crate::Result<bool> {
        self.ensure_idle(id, live)?;
        let dir = self.paths.read().meeting_dir(id);
        Ok(kept_audio::restore_latest_backup(&dir, Utc::now())?)
    }

    /// Re-renders the Markdown and rewrites the search rows from the files (call from the async runtime).
    pub fn queue_reindex(&self, id: &MeetingId) -> crate::Result<()> {
        self.processing.enqueue(ProcessingJob {
            meeting_id: id.clone(),
            from: ProcessingStage::Indexing,
            force: false,
            attempt: 1,
        })
    }
}
