//! Kept-audio commands: pin, delete, preview a cleanup, run a meeting again, restore the previous transcript.

use mt_core::ids::MeetingId;
use mt_core::ipc::{AudioCleanupPreview, MeetingDetail};
use mt_core::kept_audio::{self, AudioRetention};
use mt_core::store::MeetingStore;
use tauri::State;

use super::{CmdResult, blocking};
use crate::audio_keep::ReprocessMode;
use crate::state::AppState;

fn live_id(state: &AppState) -> Option<MeetingId> {
    state.recording.live_meeting().map(|(id, _)| id)
}

async fn detail(state: &AppState, id: MeetingId) -> crate::Result<MeetingDetail> {
    let store = MeetingStore::new(state.paths.read().clone());
    let index = state.index.clone();
    blocking(move || {
        let loaded = store.open(&id)?;
        let mut d = store.detail(&loaded);
        if let Ok(row) = index.lock().get_summary(&id) {
            d.summary.processing = row.processing;
        }
        Ok(d)
    })
    .await
}

/// "Keep Audio Forever" on a meeting: its audio is skipped by the retention sweep.
#[tauri::command]
pub async fn set_audio_pinned(
    state: State<'_, AppState>,
    id: MeetingId,
    pinned: bool,
) -> CmdResult<MeetingDetail> {
    let audio = state.audio.clone();
    let id2 = id.clone();
    blocking(move || audio.set_pinned(&id2, pinned)).await?;
    Ok(detail(&state, id).await?)
}

/// "Delete Audio" on a meeting. The transcript and snapshots stay.
#[tauri::command]
pub async fn delete_meeting_audio(
    state: State<'_, AppState>,
    id: MeetingId,
) -> CmdResult<MeetingDetail> {
    let audio = state.audio.clone();
    let live = live_id(&state);
    let id2 = id.clone();
    blocking(move || audio.delete_audio(&id2, live.as_ref()).map(|_| ())).await?;
    Ok(detail(&state, id).await?)
}

/// What a sweep with `retention` would remove now, for the question the UI asks before a shorter setting is saved.
#[tauri::command]
pub async fn preview_audio_cleanup(
    state: State<'_, AppState>,
    retention: AudioRetention,
) -> CmdResult<AudioCleanupPreview> {
    let meetings_dir = state.paths.read().meetings_dir.clone();
    let plan = blocking(move || {
        Ok(kept_audio::preview_sweep(
            &meetings_dir,
            retention,
            chrono::Utc::now(),
        ))
    })
    .await?;
    Ok(AudioCleanupPreview {
        meetings: u32::try_from(plan.meetings.len()).unwrap_or(u32::MAX),
        bytes: plan.bytes,
    })
}

/// "Detect Speakers Again" (`speakers`) or "Transcribe Again" (`transcript`). Returns once the work is queued.
#[tauri::command]
pub async fn reprocess_meeting(
    state: State<'_, AppState>,
    id: MeetingId,
    mode: ReprocessMode,
) -> CmdResult<()> {
    let audio = state.audio.clone();
    let live = live_id(&state);
    // Queued from the async runtime: the runner spawns its worker on it.
    let backup = audio.clone();
    let id2 = id.clone();
    blocking(move || backup.check_reprocess(&id2, mode, live.as_ref())).await?;
    audio.queue_reprocess(&id, mode)?;
    Ok(())
}

/// "Restore Previous Transcript". `false` when the meeting has no backup.
#[tauri::command]
pub async fn restore_previous_transcript(
    state: State<'_, AppState>,
    id: MeetingId,
) -> CmdResult<bool> {
    let audio = state.audio.clone();
    let live = live_id(&state);
    let id2 = id.clone();
    let restored = blocking(move || audio.restore_files(&id2, live.as_ref())).await?;
    if restored {
        state.audio.queue_reindex(&id)?;
    }
    Ok(restored)
}
