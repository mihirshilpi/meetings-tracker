//! Commands for transcript editing, marks, vocabulary, people and automation (`mt_core::ipc_ext`).

use mt_core::automation::Automation;
use mt_core::ids::{MeetingId, SegmentId};
use mt_core::ipc::*;
use mt_core::ipc_ext::*;
use mt_core::people::{Person, PersonLines, PersonSummary};
use mt_core::store::MeetingStore;
use mt_core::store::edits::EditBy;
use mt_core::store::marks::Mark;
use mt_core::store::speakers::SpeakerStats;
use mt_core::vocabulary::Term;
use tauri::{AppHandle, State};

use super::{CmdResult, blocking};
use crate::events;
use crate::state::AppState;

fn store(state: &AppState) -> MeetingStore {
    MeetingStore::new(state.paths.read().clone())
}

/// Edits change files the recorder or the processing runner is writing: refused until the meeting is finished.
fn ensure_editable(state: &AppState, id: &MeetingId) -> crate::Result<()> {
    if state
        .recording
        .live_meeting()
        .is_some_and(|(live, _)| &live == id)
    {
        return Err(crate::Error::Busy(
            "the transcript can be edited once the recording has ended".into(),
        ));
    }
    if state.processing.is_running(id) {
        return Err(crate::Error::Busy("the meeting is still processing".into()));
    }
    Ok(())
}

/// Meetings whose files must not be rewritten right now.
fn busy_meetings(state: &AppState) -> Vec<MeetingId> {
    let mut busy: Vec<MeetingId> = state
        .recording
        .live_meeting()
        .map(|(id, _)| id)
        .into_iter()
        .collect();
    if let Ok(ids) = state.index.lock().all_ids() {
        busy.extend(
            ids.into_iter()
                .map(|(id, _)| id)
                .filter(|id| state.processing.is_running(id)),
        );
    }
    busy
}

// ───────────────────────── transcript editing ─────────────────────────

/// Replaces the text of one line of a finished meeting; returns the line as it now stands.
#[tauri::command]
pub async fn edit_segment_text(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    segment_id: SegmentId,
    text: String,
) -> CmdResult<Segment> {
    ensure_editable(&state, &id)?;
    let store = store(&state);
    let extras = state.extras.clone();
    let (segment, id) = blocking(move || {
        let before = store
            .open(&id)?
            .lines
            .into_iter()
            .find(|l| l.id == segment_id)
            .map(|l| l.text)
            .unwrap_or_default();
        let (loaded, changed) = store.edit_segment_text(&id, &segment_id, &text, EditBy::User)?;
        let line = loaded
            .lines
            .iter()
            .find(|l| l.id == segment_id)
            .ok_or_else(|| mt_core::Error::InvalidId(segment_id.to_string()))?;
        if changed {
            extras.reindex(&loaded)?;
            extras.record_correction(&before, &line.text);
            extras.after_edit(&id);
        }
        Ok((line.to_ipc(), id))
    })
    .await?;
    events::emit_ext(
        &app,
        EVENT_MEETING_TRANSCRIPT_EDITED,
        &TranscriptEditedEvent {
            meeting_id: id,
            segments: vec![segment.clone()],
            deleted: Vec::new(),
        },
    );
    Ok(segment)
}

/// Puts the recogniser's wording back on one line.
#[tauri::command]
pub async fn revert_segment_text(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    segment_id: SegmentId,
) -> CmdResult<Segment> {
    ensure_editable(&state, &id)?;
    let store = store(&state);
    let extras = state.extras.clone();
    let (segment, id) = blocking(move || {
        let (loaded, changed) = store.revert_segment_text(&id, &segment_id)?;
        let line = loaded
            .lines
            .iter()
            .find(|l| l.id == segment_id)
            .ok_or_else(|| mt_core::Error::InvalidId(segment_id.to_string()))?;
        if changed {
            extras.reindex(&loaded)?;
            extras.after_edit(&id);
        }
        Ok((line.to_ipc(), id))
    })
    .await?;
    events::emit_ext(
        &app,
        EVENT_MEETING_TRANSCRIPT_EDITED,
        &TranscriptEditedEvent {
            meeting_id: id,
            segments: vec![segment.clone()],
            deleted: Vec::new(),
        },
    );
    Ok(segment)
}

/// Removes lines from a finished meeting for good.
#[tauri::command]
pub async fn delete_segments(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    segment_ids: Vec<SegmentId>,
) -> CmdResult<()> {
    if segment_ids.is_empty() {
        return Ok(());
    }
    ensure_editable(&state, &id)?;
    let store = store(&state);
    let extras = state.extras.clone();
    let index = state.index.clone();
    let deleted = segment_ids.clone();
    let (speakers, summary) = blocking(move || {
        let loaded = store.delete_segments(&id, &segment_ids)?;
        extras.reindex(&loaded)?;
        extras.after_edit(&id);
        let stats = SpeakerStats::from_lines(&loaded.lines);
        let summary = index.lock().get_summary(&id)?;
        Ok((loaded.speakers.to_ipc(&stats), summary))
    })
    .await?;
    events::emit_ext(
        &app,
        EVENT_MEETING_TRANSCRIPT_EDITED,
        &TranscriptEditedEvent {
            meeting_id: summary.id.clone(),
            segments: Vec::new(),
            deleted,
        },
    );
    events::emit_meeting_speakers_updated(
        &app,
        &MeetingSpeakersUpdatedEvent {
            meeting_id: summary.id.clone(),
            speakers,
            relabels: Vec::new(),
        },
    );
    events::emit_meeting_updated(&app, &summary);
    Ok(())
}

// ───────────────────────── marks ─────────────────────────

fn marks_changed(app: &AppHandle, store: &MeetingStore, id: &MeetingId) {
    match mt_core::store::marks::read_marks(&store.meeting_dir(id)) {
        Ok(marks) => events::emit_ext(
            app,
            EVENT_MEETING_MARKS_CHANGED,
            &MarksChangedEvent {
                meeting_id: id.clone(),
                marks,
            },
        ),
        Err(e) => tracing::warn!(meeting = %id, error = %e, "marks unreadable after a change"),
    }
}

/// Marks the current moment of the live recording (the global shortcut and the pill button). `None` when nothing
/// is being recorded.
pub async fn mark_now(app: &AppHandle, state: &AppState) -> crate::Result<Option<Mark>> {
    let Some((id, offset_ms)) = state.recording.live_position() else {
        return Ok(None);
    };
    let store = store(state);
    let (mark, store, id) = blocking(move || {
        // During a recording transcript.md is not kept current, so only the mark itself is written.
        let mark = mt_core::store::marks::add_mark(&store.meeting_dir(&id), offset_ms, None)?;
        Ok((mark, store, id))
    })
    .await?;
    tracing::info!(meeting = %id, offset_ms, "moment marked");
    events::emit_ext(
        app,
        EVENT_MEETING_MARK_ADDED,
        &MarkAddedEvent {
            meeting_id: id.clone(),
            mark: mark.clone(),
        },
    );
    marks_changed(app, &store, &id);
    Ok(Some(mark))
}

#[tauri::command]
pub async fn list_marks(state: State<'_, AppState>, id: MeetingId) -> CmdResult<Vec<Mark>> {
    let dir = state.paths.read().meeting_dir(&id);
    Ok(blocking(move || Ok(mt_core::store::marks::read_marks(&dir)?)).await?)
}

/// Adds a mark. Without `offset_ms` it marks the current moment of the live recording.
#[tauri::command]
pub async fn add_mark(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    offset_ms: Option<u64>,
    note: Option<String>,
) -> CmdResult<Option<Mark>> {
    let live = state.recording.live_position().filter(|(l, _)| l == &id);
    let offset_ms = match (offset_ms, &live) {
        (Some(o), _) => o,
        (None, Some((_, now))) => *now,
        (None, None) => return Ok(None),
    };
    let store = store(&state);
    let is_live = live.is_some();
    let (mark, store, id) = blocking(move || {
        let dir = store.meeting_dir(&id);
        let mark = if is_live {
            mt_core::store::marks::add_mark(&dir, offset_ms, note.as_deref())?
        } else {
            store.add_mark(&id, offset_ms, note.as_deref())?
        };
        Ok((mark, store, id))
    })
    .await?;
    if is_live {
        events::emit_ext(
            &app,
            EVENT_MEETING_MARK_ADDED,
            &MarkAddedEvent {
                meeting_id: id.clone(),
                mark: mark.clone(),
            },
        );
    } else {
        state.extras.after_edit(&id);
    }
    marks_changed(&app, &store, &id);
    Ok(Some(mark))
}

#[tauri::command]
pub async fn set_mark_note(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    mark_id: String,
    note: Option<String>,
) -> CmdResult<Mark> {
    let store = store(&state);
    let live = state.recording.live_meeting().is_some_and(|(l, _)| l == id);
    let extras = state.extras.clone();
    let (mark, store, id) = blocking(move || {
        let mark = if live {
            mt_core::store::marks::set_mark_note(
                &store.meeting_dir(&id),
                &mark_id,
                note.as_deref(),
            )?
        } else {
            let m = store.set_mark_note(&id, &mark_id, note.as_deref())?;
            extras.after_edit(&id);
            m
        };
        Ok((mark, store, id))
    })
    .await?;
    marks_changed(&app, &store, &id);
    Ok(mark)
}

#[tauri::command]
pub async fn delete_mark(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    mark_id: String,
) -> CmdResult<()> {
    let store = store(&state);
    let live = state.recording.live_meeting().is_some_and(|(l, _)| l == id);
    let extras = state.extras.clone();
    let (store, id) = blocking(move || {
        if live {
            mt_core::store::marks::delete_mark(&store.meeting_dir(&id), &mark_id)?;
        } else if store.delete_mark(&id, &mark_id)? {
            extras.after_edit(&id);
        }
        Ok((store, id))
    })
    .await?;
    marks_changed(&app, &store, &id);
    Ok(())
}

// ───────────────────────── vocabulary ─────────────────────────

#[tauri::command]
pub async fn get_vocabulary(state: State<'_, AppState>) -> CmdResult<VocabularyView> {
    let extras = state.extras.clone();
    Ok(blocking(move || Ok(extras.vocabulary_view())).await?)
}

#[tauri::command]
pub async fn set_vocabulary(
    state: State<'_, AppState>,
    terms: Vec<Term>,
) -> CmdResult<VocabularyView> {
    let extras = state.extras.clone();
    Ok(blocking(move || extras.set_terms(terms)).await?)
}

#[tauri::command]
pub async fn dismiss_vocabulary_suggestion(
    state: State<'_, AppState>,
    from: String,
    term: String,
) -> CmdResult<VocabularyView> {
    let extras = state.extras.clone();
    Ok(blocking(move || extras.dismiss_suggestion(&from, &term)).await?)
}

/// Runs the vocabulary pass over every finished meeting.
#[tauri::command]
pub async fn apply_vocabulary_to_past(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<VocabularyApplied> {
    let extras = state.extras.clone();
    let busy = busy_meetings(&state);
    let applied = blocking(move || extras.apply_vocabulary_to_all(&busy)).await?;
    if applied.meetings > 0 {
        // Open transcripts reload on this.
        events::emit_ext(
            &app,
            EVENT_VOCABULARY_CHANGED,
            &state.extras.vocabulary_view(),
        );
    }
    Ok(applied)
}

// ───────────────────────── people ─────────────────────────

#[tauri::command]
pub async fn list_people(state: State<'_, AppState>) -> CmdResult<Vec<PersonSummary>> {
    let extras = state.extras.clone();
    let index = state.index.clone();
    Ok(blocking(move || {
        let people = extras.people()?;
        Ok(mt_core::people::list_people(&index.lock(), &people)?)
    })
    .await?)
}

fn person_detail(state: &AppState, id: &str) -> crate::Result<PersonDetail> {
    let people = state.extras.people()?;
    let idx = state.index.lock();
    let summary = mt_core::people::list_people(&idx, &people)?
        .into_iter()
        .find(|p| p.person.id == id)
        .ok_or_else(|| mt_core::Error::InvalidId(id.to_owned()))?;
    let meetings = mt_core::people::person_meetings(&idx, &summary.person)?;
    Ok(PersonDetail {
        summary,
        history: meetings,
    })
}

#[tauri::command]
pub async fn get_person(state: State<'_, AppState>, id: String) -> CmdResult<PersonDetail> {
    Ok(tokio::task::block_in_place(|| person_detail(&state, &id))?)
}

#[tauri::command]
pub async fn get_person_lines(
    state: State<'_, AppState>,
    id: String,
    query: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> CmdResult<PersonLines> {
    let extras = state.extras.clone();
    let index = state.index.clone();
    Ok(blocking(move || {
        let people = extras.people()?;
        let person = people
            .get(&id)
            .ok_or_else(|| mt_core::Error::InvalidId(id.clone()))?;
        Ok(mt_core::people::person_lines(
            &index.lock(),
            person,
            query.as_deref(),
            limit.unwrap_or(0),
            offset.unwrap_or(0),
        )?)
    })
    .await?)
}

#[tauri::command]
pub async fn add_person(state: State<'_, AppState>, name: String) -> CmdResult<Person> {
    let extras = state.extras.clone();
    Ok(blocking(move || extras.edit_people(|p| p.add(&name))).await?)
}

/// Changes whichever of name, aliases and hidden are given.
#[tauri::command]
pub async fn update_person(
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
    aliases: Option<Vec<String>>,
    hidden: Option<bool>,
) -> CmdResult<Person> {
    let extras = state.extras.clone();
    Ok(blocking(move || {
        extras.edit_people(|p| {
            if let Some(n) = &name {
                p.rename(&id, n)?;
            }
            if let Some(a) = &aliases {
                p.set_aliases(&id, a)?;
            }
            if let Some(h) = hidden {
                p.set_hidden(&id, h)?;
            }
            p.get(&id)
                .cloned()
                .ok_or_else(|| mt_core::Error::InvalidId(id.clone()))
        })
    })
    .await?)
}

/// Folds person `from` into person `into`.
#[tauri::command]
pub async fn merge_people(
    state: State<'_, AppState>,
    into: String,
    from: String,
) -> CmdResult<Person> {
    let extras = state.extras.clone();
    Ok(blocking(move || extras.edit_people(|p| p.merge(&into, &from))).await?)
}

#[tauri::command]
pub async fn remove_person(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    let extras = state.extras.clone();
    Ok(blocking(move || extras.edit_people(|p| p.remove(&id))).await?)
}

// ───────────────────────── automation ─────────────────────────

#[tauri::command]
pub async fn get_automation(state: State<'_, AppState>) -> CmdResult<Automation> {
    Ok(state.extras.automation())
}

/// `Partial<Automation>` as `{ patch }`; returns the settings after the write.
#[tauri::command]
pub async fn set_automation(
    app: AppHandle,
    state: State<'_, AppState>,
    patch: serde_json::Value,
) -> CmdResult<Automation> {
    let before = state.extras.automation();
    // A shortcut the OS refuses is not saved: bind first, undo if the save fails.
    let wanted = patch
        .get("mark_shortcut")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .filter(|s| *s != before.mark_shortcut);
    if let Some(new) = &wanted {
        mt_core::settings::validate_shortcut(new).map_err(crate::Error::from)?;
        if *new == state.settings.read().record_shortcut {
            return Err(crate::Error::Internal(
                "that shortcut already starts and stops recording".into(),
            )
            .into());
        }
        crate::shortcuts::rebind_mark(&app, &before.mark_shortcut, new)?;
    }
    let extras = state.extras.clone();
    let saved = blocking(move || extras.set_automation(patch)).await;
    let (next, changed) = match saved {
        Ok(v) => v,
        Err(e) => {
            if let Some(new) = &wanted
                && let Err(e2) = crate::shortcuts::rebind_mark(&app, new, &before.mark_shortcut)
            {
                tracing::warn!(error = %e2, "mark shortcut could not be restored");
            }
            return Err(e.into());
        }
    };
    if !changed.is_empty() {
        tracing::info!(?changed, "automation change");
        events::emit_ext(&app, EVENT_AUTOMATION_CHANGED, &next);
    }
    Ok(next)
}

/// Native folder panel for the export folder; saves and returns the choice (`None` when cancelled).
#[tauri::command]
pub async fn choose_export_folder(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    let current = state.extras.automation().auto_export_dir;
    let start = (!current.is_empty()).then(|| camino::Utf8PathBuf::from(current));
    let Some(dir) =
        super::library::pick_folder(&app, "Choose Export Folder", start.as_deref()).await
    else {
        return Ok(None);
    };
    let patch = serde_json::json!({ "auto_export_dir": dir.as_str() });
    set_automation(app.clone(), state, patch).await?;
    Ok(Some(dir.to_string()))
}

/// Exports one meeting to the export folder now; returns the main file written.
#[tauri::command]
pub async fn export_now(state: State<'_, AppState>, id: MeetingId) -> CmdResult<Option<String>> {
    ensure_editable(&state, &id)?;
    let extras = state.extras.clone();
    let out = blocking(move || extras.export(&id)).await?;
    Ok(out.markdown.or(out.json).map(|p| p.to_string()))
}

/// Exports every finished meeting to the export folder.
#[tauri::command]
pub async fn export_all(state: State<'_, AppState>) -> CmdResult<ExportAllResult> {
    let extras = state.extras.clone();
    let busy = busy_meetings(&state);
    let ids = state.index.lock().all_ids().map_err(crate::Error::from)?;
    Ok(blocking(move || {
        let mut out = ExportAllResult {
            exported: 0,
            failed: 0,
        };
        for (id, _) in ids {
            if busy.contains(&id) {
                continue;
            }
            match extras.export(&id) {
                Ok(_) => out.exported += 1,
                Err(e) => {
                    tracing::warn!(meeting = %id, error = %e, "export failed");
                    out.failed += 1;
                }
            }
        }
        Ok(out)
    })
    .await?)
}

/// Runs the configured hook on the newest meeting and reports what happened.
#[tauri::command]
pub async fn test_meeting_hook(state: State<'_, AppState>) -> CmdResult<HookTestResult> {
    let extras = state.extras.clone();
    Ok(blocking(move || extras.test_hook()).await?)
}
