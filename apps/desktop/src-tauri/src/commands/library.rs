//! Library commands (UI-SPEC 10.2/10.3; mapping in BACKEND-SPEC 1.5.2).
//!
//! Finished meetings are read through `MeetingStore` / the index; the live meeting is served from the recording
//! controller's in-memory state so there is never a race with the pipeline's writer.

use camino::{Utf8Path, Utf8PathBuf};
use mt_core::ids::{MeetingId, SegmentId, SpeakerKey};
use mt_core::ipc::*;
use mt_core::store::MeetingStore;
use mt_core::store::speakers::SpeakerStats;
use mt_core::store::transcript::{filter_range, read_transcript};
use tauri::{AppHandle, Manager, State};

use super::{CmdResult, blocking};
use crate::events;
use crate::state::AppState;

/// Meetings considered for `Suggestion{origin: recent}`.
const SUGGESTION_RECENT_MEETINGS: u32 = 30;

fn store(state: &AppState) -> MeetingStore {
    MeetingStore::new(state.paths.read().clone())
}

fn sidebar_scope(s: SearchScope) -> SidebarScope {
    match s {
        SearchScope::All => SidebarScope::All,
        SearchScope::Today => SidebarScope::Today,
        SearchScope::Week => SidebarScope::Week,
    }
}

/// Refuses an edit of a meeting that post-recording processing is rewriting right now.
fn ensure_not_processing(state: &AppState, id: &MeetingId) -> crate::Result<()> {
    if state.processing.is_running(id) {
        return Err(crate::Error::Busy("the meeting is still processing".into()));
    }
    Ok(())
}

#[tauri::command]
pub async fn list_meetings(
    state: State<'_, AppState>,
    scope: SidebarScope,
    group_id: Option<String>,
) -> CmdResult<MeetingList> {
    let index = state.index.clone();
    blocking(move || {
        let idx = index.lock();
        let mut rows = idx.list_meetings_in(scope, chrono::Utc::now(), &chrono::Local)?;
        // Groups revision: the sidebar's group rows list one group's meetings (`count`/`bytes` stay library-wide).
        if let Some(g) = group_id {
            rows.retain(|r| r.group_id.as_deref() == Some(g.as_str()));
        }
        let (count, bytes) = idx.count_and_bytes()?;
        Ok(MeetingList { rows, count, bytes })
    })
    .await
    .map_err(Into::into)
}

#[tauri::command]
pub async fn get_meeting(state: State<'_, AppState>, id: MeetingId) -> CmdResult<MeetingDetail> {
    if let Some(d) = state.recording.live_detail(&id) {
        return Ok(d);
    }
    let store = store(&state);
    let index = state.index.clone();
    blocking(move || match store.open(&id) {
        Ok(loaded) => {
            let mut d = store.detail(&loaded);
            // The sidebar's processing stage lives in the index, not in meeting.json.
            if let Ok(row) = index.lock().get_summary(&id) {
                d.summary.processing = row.processing;
            }
            Ok(d)
        }
        Err(mt_core::Error::Unreadable { reason, .. }) => {
            tracing::warn!(meeting = %id, reason, "get_meeting: unreadable folder");
            let summary = index.lock().get_summary(&id)?;
            let dir = store.meeting_dir(&id);
            Ok(MeetingDetail {
                summary: MeetingSummary {
                    unreadable: true,
                    ..summary
                },
                speakers: Vec::new(),
                folder_path: dir.to_string(),
                has_audio: mt_core::store::has_audio(&dir),
                health: Default::default(),
                audio: mt_core::kept_audio::detail_block(&dir, None),
                has_backup: false,
                calendar: None,
                series_meetings: 0,
            })
        }
        Err(e) => Err(e.into()),
    })
    .await
    .map_err(Into::into)
}

#[tauri::command]
pub async fn get_transcript(
    state: State<'_, AppState>,
    id: MeetingId,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
) -> CmdResult<Vec<Segment>> {
    if let Some(v) = state.recording.live_transcript(&id, from_ms, to_ms) {
        return Ok(v);
    }
    let dir = state.paths.read().meeting_dir(&id);
    blocking(move || {
        if !dir.is_dir() {
            return Err(mt_core::Error::MeetingNotFound(id).into());
        }
        let (lines, _torn) = read_transcript(&dir)?;
        Ok(filter_range(&lines, from_ms, to_ms)
            .into_iter()
            .map(|l| l.to_ipc())
            .collect())
    })
    .await
    .map_err(Into::into)
}

#[tauri::command]
pub async fn get_frames(state: State<'_, AppState>, id: MeetingId) -> CmdResult<Vec<Frame>> {
    let dir = state.paths.read().meeting_dir(&id);
    blocking(move || {
        if !dir.is_dir() {
            return Err(mt_core::Error::MeetingNotFound(id).into());
        }
        let frames = mt_core::store::frames::FrameIndex::load(&dir)?;
        Ok(frames.to_ipc(&dir))
    })
    .await
    .map_err(Into::into)
}

#[tauri::command]
pub async fn search(
    state: State<'_, AppState>,
    query: String,
    scope: SearchScope,
    limit: Option<u32>,
    filters: Option<SearchFilters>,
    semantic: Option<bool>,
) -> CmdResult<SearchResult> {
    let index = state.index.clone();
    let models_dir = state.paths.read().models_dir.clone();
    blocking(move || {
        // Loading the model can take a moment the first time; do it before taking the index lock.
        let embedder = semantic
            .unwrap_or(true)
            .then(|| crate::search::embedder(&models_dir))
            .flatten();
        let req = mt_core::index::advanced::SearchRequest {
            query: &query,
            scope: Some(sidebar_scope(scope)),
            filters: filters.unwrap_or_default(),
            limit: limit.unwrap_or(0),
            order: mt_core::index::advanced::SearchOrder::Relevance,
            embedder: embedder.as_deref(),
        };
        Ok(index
            .lock()
            .search_query(&req, chrono::Utc::now(), &chrono::Local)?)
    })
    .await
    .map_err(Into::into)
}

/// Values for search filter autocomplete, and whether search by meaning is ready.
#[tauri::command]
pub async fn search_facets(state: State<'_, AppState>) -> CmdResult<SearchFacets> {
    let index = state.index.clone();
    let models_dir = state.paths.read().models_dir.clone();
    blocking(move || {
        let embedder = crate::search::embedder(&models_dir);
        let idx = index.lock();
        let mut facets = idx.search_facets()?;
        if let Some(e) = &embedder {
            facets.semantic_ready = true;
            facets.semantic_pending = idx.embed_pending_count(e.id())?;
        }
        Ok(facets)
    })
    .await
    .map_err(Into::into)
}

#[tauri::command]
pub async fn get_recent_segments(
    state: State<'_, AppState>,
    id: MeetingId,
    limit: u32,
) -> CmdResult<Vec<Segment>> {
    let n = limit as usize;
    if state
        .recording
        .live_meeting()
        .is_some_and(|(live, _)| live == id)
    {
        return Ok(state.recording.recent_segments(n));
    }
    let dir = state.paths.read().meeting_dir(&id);
    blocking(move || {
        if !dir.is_dir() {
            return Err(mt_core::Error::MeetingNotFound(id).into());
        }
        let (lines, _) = read_transcript(&dir)?;
        let skip = lines.len().saturating_sub(n);
        Ok(lines[skip..].iter().map(|l| l.to_ipc()).collect())
    })
    .await
    .map_err(Into::into)
}

#[tauri::command]
pub async fn get_suggestions(
    state: State<'_, AppState>,
    meeting_id: MeetingId,
) -> CmdResult<Vec<Suggestion>> {
    let live = state.recording.live_meeting_json(&meeting_id);
    let store = store(&state);
    let index = state.index.clone();
    blocking(move || {
        let (meeting, speakers) = match live {
            Some(v) => v,
            None => {
                let l = store.open(&meeting_id)?;
                (l.meeting, l.speakers)
            }
        };
        let recent = index
            .lock()
            .recent_speaker_names(SUGGESTION_RECENT_MEETINGS)
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "recent speaker names unavailable");
                Vec::new()
            });
        Ok(mt_transcribe::merge::suggestions(
            &meeting, &speakers, &recent,
        ))
    })
    .await
    .map_err(Into::into)
}

#[tauri::command]
pub async fn set_title(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    title: Option<String>,
) -> CmdResult<()> {
    if let Some(r) = state.recording.set_live_title(&id, title.clone()) {
        let summary = r?;
        if let Err(e) = state.index.lock().upsert_meeting(
            &state
                .recording
                .live_meeting_json(&id)
                .map(|(m, _)| m)
                .ok_or_else(|| crate::Error::Busy("the recording just ended".into()))?,
            &state.paths.read().meeting_dir(&id),
            false,
        ) {
            tracing::warn!(error = %e, "set_title: live index upsert failed");
        }
        events::emit_meeting_updated(&app, &summary);
        state.invalidate_recent();
        return Ok(());
    }
    ensure_not_processing(&state, &id)?;
    let store = store(&state);
    let index = state.index.clone();
    let summary = blocking(move || {
        let meeting = store.set_title(&id, title)?;
        let dir = store.meeting_dir(&id);
        let mut idx = index.lock();
        idx.upsert_meeting(&meeting, &dir, false)?;
        Ok(idx.get_summary(&id)?)
    })
    .await?;
    events::emit_meeting_updated(&app, &summary);
    state.invalidate_recent();
    state.tray.refresh(&app);
    Ok(())
}

/// Renames a speaker. `segment_ids` (frontend-gaps, two or more segments) or `segment_id` (one) move exactly
/// those segments to the speaker named `name`; neither renames the whole `speaker_key`. Works on the live meeting.
#[tauri::command]
pub async fn rename_speaker(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    speaker_key: SpeakerKey,
    name: String,
    segment_id: Option<SegmentId>,
    segment_ids: Option<Vec<SegmentId>>,
) -> CmdResult<()> {
    let name = name.trim().to_owned();
    if name.is_empty() {
        return Err(crate::Error::Internal("a speaker name must not be empty".into()).into());
    }
    let mut segs: Vec<SegmentId> = segment_ids.unwrap_or_default();
    if let Some(s) = segment_id
        && !segs.contains(&s)
    {
        segs.push(s);
    }

    if let Some(r) = state
        .recording
        .rename_live(&id, &speaker_key, &name, &segs)
        .await
    {
        let (speakers, relabels) = r?;
        events::emit_meeting_speakers_updated(
            &app,
            &MeetingSpeakersUpdatedEvent {
                meeting_id: id.clone(),
                speakers,
                relabels,
            },
        );
        if let Some(d) = state.recording.live_detail(&id) {
            events::emit_meeting_updated(&app, &d.summary);
        }
        return Ok(());
    }

    ensure_not_processing(&state, &id)?;
    let store = store(&state);
    let index = state.index.clone();
    let (speakers, relabels, summary) = blocking(move || {
        let (table, relabels, lines) = if segs.is_empty() {
            store.rename_speaker(&id, &speaker_key, &name, None)?
        } else {
            store.rename_segments(&id, &segs, &name)?
        };
        let stats = SpeakerStats::from_lines(&lines);
        let dir = store.meeting_dir(&id);
        let meeting = mt_core::store::meeting_json::MeetingJson::read(&dir)?;
        let mut idx = index.lock();
        idx.replace_segments(&id, &lines, &table)?;
        idx.upsert_meeting(&meeting, &dir, false)?;
        let summary = idx.get_summary(&id)?;
        Ok((table.to_ipc(&stats), relabels, summary))
    })
    .await?;
    events::emit_meeting_speakers_updated(
        &app,
        &MeetingSpeakersUpdatedEvent {
            meeting_id: summary.id.clone(),
            speakers,
            relabels,
        },
    );
    events::emit_meeting_updated(&app, &summary);
    Ok(())
}

#[tauri::command]
pub async fn rerun_diarization(state: State<'_, AppState>, id: MeetingId) -> CmdResult<()> {
    if state
        .recording
        .live_meeting()
        .is_some_and(|(live, _)| live == id)
    {
        return Err(crate::Error::Recording.into());
    }
    if state.processing.is_running(&id) {
        return Err(crate::Error::Busy("the meeting is already processing".into()).into());
    }
    let processing = state.processing.clone();
    // Diarization takes minutes: it runs in the background and reports through `meeting://processing`.
    tauri::async_runtime::spawn(async move {
        if let Err(e) = processing
            .run(id.clone(), ProcessingStage::Diarizing, true)
            .await
        {
            tracing::error!(meeting = %id, error = %e, "re-run diarization failed");
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn delete_meeting(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
) -> CmdResult<DeleteResult> {
    if state
        .recording
        .live_meeting()
        .is_some_and(|(live, _)| live == id)
    {
        return Err(crate::Error::Recording.into());
    }
    let title = state
        .index
        .lock()
        .get_summary(&id)
        .ok()
        .and_then(|s| s.title)
        .unwrap_or_else(|| "this meeting".to_owned());
    if let Some(w) = app
        .get_webview_window(crate::windows::MAIN)
        .or_else(|| app.webview_windows().into_values().next())
    {
        let ok = crate::platform::alert::confirm_sheet(
            &w,
            &format!("Delete \u{201c}{title}\u{201d}?"),
            "The transcript, snapshots and audio are moved to the Trash.",
            "Delete",
            true,
        )
        .await;
        if !ok {
            return Ok(DeleteResult { deleted: false });
        }
    }
    // A processing run on this meeting is stopped before its folder goes away.
    state.processing.cancel_and_wait(&id).await;
    let paths = state.paths.read().clone();
    let index = state.index.clone();
    let id2 = id.clone();
    blocking(move || {
        let dir = paths.meeting_dir(&id2);
        match crate::platform::recycle::recycle(&dir, &paths.storage_root) {
            Ok(()) => {}
            Err(crate::Error::Core(mt_core::Error::Io { source, .. }))
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                tracing::info!(meeting = %id2, "delete: folder already gone; removing the row");
            }
            Err(e) => return Err(e),
        }
        index.lock().delete_meeting(&id2)?;
        Ok(())
    })
    .await?;
    tracing::info!(meeting = %id, "meeting deleted");
    if state.ui_state.read().selected_id.as_ref() == Some(&id) {
        state.ui_state.write().selected_id = None;
    }
    events::emit_meeting_deleted(&app, &MeetingDeletedEvent { meeting_id: id });
    state.invalidate_recent();
    let paths = state.paths.read().clone();
    if let Ok(s) = state.storage_cache.get(&paths, std::time::Instant::now()) {
        events::emit_storage_changed(&app, &s);
    }
    state.tray.refresh(&app);
    Ok(DeleteResult { deleted: true })
}

/// Opens a native folder panel; `None` when cancelled.
pub(crate) async fn pick_folder(
    app: &AppHandle,
    title: &str,
    start: Option<&Utf8Path>,
) -> Option<Utf8PathBuf> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut b = app.dialog().file().set_title(title);
    if let Some(s) = start {
        b = b.set_directory(s.as_std_path());
    }
    b.pick_folder(move |p| {
        let _ = tx.send(p);
    });
    let picked = rx.await.ok().flatten()?;
    let path = match picked.into_path() {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "folder panel returned a non-file path");
            return None;
        }
    };
    Utf8PathBuf::from_path_buf(path)
        .map_err(|p| tracing::warn!(path = %p.display(), "folder panel returned a non-UTF-8 path"))
        .ok()
}

/// Returns the written markdown path, or `None` when the panel was cancelled.
// Revision R6: 1.5.2 says "save panel", but `export_markdown_bundle` writes the markdown plus a frames folder into a
// destination directory, so a folder panel is shown.
#[tauri::command]
pub async fn export_markdown(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
) -> CmdResult<Option<String>> {
    let dir = state.paths.read().meeting_dir(&id);
    if !dir.is_dir() {
        return Err(crate::Error::from(mt_core::Error::MeetingNotFound(id)).into());
    }
    let start = home_subdir("Documents");
    let Some(dest) = pick_folder(&app, "Export Markdown", start.as_deref()).await else {
        return Ok(None);
    };
    let out = blocking(move || Ok(mt_core::export::export_markdown_bundle(&dir, &dest)?)).await?;
    tracing::info!(meeting = %id, path = %out, "markdown exported");
    Ok(Some(out.to_string()))
}

fn write_clipboard(app: &AppHandle, text: String) -> crate::Result<()> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard()
        .write_text(text)
        .map_err(|e| crate::Error::Internal(format!("clipboard: {e}")))
}

#[tauri::command]
pub async fn copy_transcript(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    for_claude: bool,
) -> CmdResult<()> {
    let dir = state.paths.read().meeting_dir(&id);
    let text = blocking(move || {
        if !dir.is_dir() {
            return Err(mt_core::Error::MeetingNotFound(id).into());
        }
        Ok(mt_core::export::copy_transcript_text(&dir, for_claude)?)
    })
    .await?;
    write_clipboard(&app, text)?;
    Ok(())
}

#[tauri::command]
pub async fn copy_text(app: AppHandle, text: String) -> CmdResult<()> {
    write_clipboard(&app, text)?;
    Ok(())
}

#[tauri::command]
pub async fn reveal_in_finder(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
) -> CmdResult<()> {
    let dir = state.paths.read().meeting_dir(&id);
    if !dir.is_dir() {
        return Err(crate::Error::from(mt_core::Error::MeetingNotFound(id)).into());
    }
    reveal(&app, &dir)?;
    Ok(())
}

/// Reveals `path` in Finder.
pub(crate) fn reveal(app: &AppHandle, path: &Utf8Path) -> crate::Result<()> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .reveal_item_in_dir(path.as_std_path())
        .map_err(|e| crate::Error::Internal(format!("reveal: {e}")))
}

/// `$HOME/<name>` when `$HOME` is set.
fn home_subdir(name: &str) -> Option<Utf8PathBuf> {
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| Utf8PathBuf::from(h).join(name))
}

/// `<stem> — mm-ss.jpg` for a frame at `offset_ms`.
pub fn frame_file_name(title: Option<&str>, offset_ms: u64) -> String {
    let stem = mt_core::export::sanitise_file_stem(title.unwrap_or("Meeting"));
    let s = offset_ms / 1000;
    format!("{stem} \u{2014} {:02}-{:02}.jpg", s / 60, s % 60)
}

/// Copies the JPEG to `~/Downloads/<title or "Meeting"> — mm-ss.jpg`; returns the path.
#[tauri::command]
pub async fn save_frame(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    index: u32,
) -> CmdResult<String> {
    let dir = state.paths.read().meeting_dir(&id);
    let downloads = app
        .path()
        .download_dir()
        .ok()
        .and_then(|p| Utf8PathBuf::from_path_buf(p).ok())
        .or_else(|| home_subdir("Downloads"))
        .ok_or_else(|| crate::Error::Internal("no Downloads folder".into()))?;
    let title = state
        .recording
        .live_detail(&id)
        .map(|d| d.summary.title)
        .unwrap_or_else(|| {
            state
                .index
                .lock()
                .get_summary(&id)
                .ok()
                .and_then(|s| s.title)
        });
    let out = blocking(move || {
        if !dir.is_dir() {
            return Err(mt_core::Error::MeetingNotFound(id).into());
        }
        let frames = mt_core::store::frames::FrameIndex::load(&dir)?;
        let entry = frames.frames.get(index as usize).ok_or_else(|| {
            crate::Error::Core(mt_core::Error::InvalidId(format!("frame {index}")))
        })?;
        let src = dir
            .join(mt_core::store::layout::FRAMES_DIR)
            .join(&entry.file);
        std::fs::create_dir_all(&downloads).map_err(|e| mt_core::Error::Io {
            path: downloads.clone(),
            source: e,
        })?;
        let dest = mt_core::export::dedupe_path(
            &downloads.join(frame_file_name(title.as_deref(), entry.offset_ms)),
        );
        std::fs::copy(&src, &dest).map_err(|e| mt_core::Error::Io {
            path: src.clone(),
            source: e,
        })?;
        Ok(dest)
    })
    .await?;
    tracing::info!(path = %out, "frame saved");
    Ok(out.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_names() {
        assert_eq!(
            frame_file_name(Some("Q4 / sync"), 125_400),
            "Q4 sync \u{2014} 02-05.jpg"
        );
        assert_eq!(frame_file_name(None, 0), "Meeting \u{2014} 00-00.jpg");
    }
}
