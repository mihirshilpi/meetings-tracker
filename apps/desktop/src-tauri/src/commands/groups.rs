//! Meeting-group commands (groups revision). Thin wrappers over `crate::groups` and `mt_core::groups`.
//!
//! Every command that changes groups or memberships ends by emitting `groups://changed` with the fresh list; the
//! frontend reloads its meeting rows on that event, so bulk re-filing does not emit one event per meeting.

use chrono::Utc;
use mt_core::groups::{GroupRules, GroupsFile, starter_groups};
use mt_core::ids::MeetingId;
use mt_core::ipc::*;
use tauri::{AppHandle, Manager, State};

use super::{CmdResult, blocking};
use crate::events;
use crate::groups as glue;
use crate::state::AppState;

fn info(list: &GroupList, id: &str) -> crate::Result<GroupInfo> {
    list.groups
        .iter()
        .find(|g| g.id == id)
        .cloned()
        .ok_or_else(|| crate::Error::Internal(format!("no group {id}")))
}

/// Refreshes the mirror, recomputes the list and tells every window.
fn publish(app: &AppHandle, state: &AppState) -> crate::Result<GroupList> {
    let paths = state.paths.read().clone();
    let list = {
        let mut idx = state.index.lock();
        glue::sync_mirror(&mut idx, &paths);
        glue::group_list(&idx, &paths)?
    };
    events::emit_groups_changed(app, &list);
    Ok(list)
}

/// Re-files every stored meeting off the async runtime; the live and the processing meetings are left alone
/// (processing files a meeting itself when it finishes).
async fn refile(state: &AppState, file: GroupsFile) -> crate::Result<u32> {
    let paths = state.paths.read().clone();
    let index = state.index.clone();
    let live = state.recording.live_meeting().map(|(id, _)| id);
    let processing = state.processing.clone();
    let changed = blocking(move || {
        glue::refile_all(&paths, &index, &file, &|id| {
            live.as_ref() == Some(id) || processing.is_running(id)
        })
    })
    .await?;
    if !changed.is_empty() {
        state.invalidate_recent();
    }
    Ok(u32::try_from(changed.len()).unwrap_or(u32::MAX))
}

#[tauri::command]
pub async fn list_groups(state: State<'_, AppState>) -> CmdResult<GroupList> {
    let paths = state.paths.read().clone();
    let index = state.index.clone();
    blocking(move || glue::group_list(&index.lock(), &paths))
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn create_group(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    colour_index: Option<u8>,
    icon: Option<String>,
    rules: Option<GroupRules>,
) -> CmdResult<GroupInfo> {
    let paths = state.paths.read().clone();
    let (file, group) = {
        let _guard = glue::edit_lock();
        let mut file = GroupsFile::load(&paths).map_err(crate::Error::from)?;
        let group = file
            .create(
                &name,
                colour_index,
                icon,
                rules.unwrap_or_default(),
                Utc::now(),
            )
            .map_err(crate::Error::from)?;
        file.save(&paths).map_err(crate::Error::from)?;
        (file, group)
    };
    tracing::info!(group = %group.id, "group created");
    if !group.rules.is_empty() {
        refile(&state, file).await?;
    }
    let list = publish(&app, &state)?;
    Ok(info(&list, &group.id)?)
}

/// Changes the given fields. An empty `icon` clears it. New rules re-file the stored meetings.
#[tauri::command]
pub async fn update_group(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
    colour_index: Option<u8>,
    icon: Option<String>,
    rules: Option<GroupRules>,
) -> CmdResult<GroupInfo> {
    let paths = state.paths.read().clone();
    let rules_changed;
    let file = {
        let _guard = glue::edit_lock();
        let mut file = GroupsFile::load(&paths).map_err(crate::Error::from)?;
        let before = file.get(&id).map(|g| g.rules.clone());
        let icon = icon.map(|i| Some(i).filter(|i| !i.trim().is_empty()));
        let after = file
            .update(&id, name.as_deref(), colour_index, icon, rules)
            .map_err(crate::Error::from)?;
        rules_changed = before.as_ref() != Some(&after.rules);
        file.save(&paths).map_err(crate::Error::from)?;
        file
    };
    if rules_changed {
        refile(&state, file).await?;
    }
    let list = publish(&app, &state)?;
    Ok(info(&list, &id)?)
}

/// Deletes a group after a confirmation sheet. Its meetings stay in the library and are filed again by the
/// remaining rules.
#[tauri::command]
pub async fn delete_group(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<DeleteResult> {
    let paths = state.paths.read().clone();
    let current = {
        let idx = state.index.lock();
        glue::group_list(&idx, &paths)?
    };
    let Some(group) = current.groups.iter().find(|g| g.id == id) else {
        return Ok(DeleteResult { deleted: false });
    };
    if group.meeting_count > 0
        && let Some(w) = app
            .get_webview_window(crate::windows::MAIN)
            .or_else(|| app.webview_windows().into_values().next())
    {
        let n = group.meeting_count;
        let ok = crate::platform::alert::confirm_sheet(
            &w,
            &format!("Delete the group \u{201c}{}\u{201d}?", group.name),
            &format!(
                "{} stay{} in your library. Only the group is removed.",
                if n == 1 {
                    "Its meeting".to_owned()
                } else {
                    format!("Its {n} meetings")
                },
                if n == 1 { "s" } else { "" }
            ),
            "Delete Group",
            true,
        )
        .await;
        if !ok {
            return Ok(DeleteResult { deleted: false });
        }
    }
    let file = {
        let _guard = glue::edit_lock();
        let mut file = GroupsFile::load(&paths).map_err(crate::Error::from)?;
        if !file.delete(&id) {
            return Ok(DeleteResult { deleted: false });
        }
        file.save(&paths).map_err(crate::Error::from)?;
        file
    };
    tracing::info!(group = %id, "group deleted");
    if state.recording.release_live_group(&id)
        && let Some((live, _)) = state.recording.live_meeting()
        && let Some(d) = state.recording.live_detail(&live)
    {
        events::emit_meeting_updated(&app, &d.summary);
    }
    refile(&state, file).await?;
    publish(&app, &state)?;
    Ok(DeleteResult { deleted: true })
}

/// Sets the sidebar order, which is also the order rules are tried in.
#[tauri::command]
pub async fn reorder_groups(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> CmdResult<GroupList> {
    let paths = state.paths.read().clone();
    let file = {
        let _guard = glue::edit_lock();
        let mut file = GroupsFile::load(&paths).map_err(crate::Error::from)?;
        let before: Vec<String> = file.groups.iter().map(|g| g.id.clone()).collect();
        file.reorder(&ids);
        if before.iter().eq(file.groups.iter().map(|g| &g.id)) {
            None
        } else {
            file.save(&paths).map_err(crate::Error::from)?;
            Some(file)
        }
    };
    if let Some(file) = file {
        refile(&state, file).await?;
    }
    Ok(publish(&app, &state)?)
}

/// Puts a meeting in a group (`group_id: null` for none). The choice sticks: rules never move it again.
#[tauri::command]
pub async fn set_meeting_group(
    app: AppHandle,
    state: State<'_, AppState>,
    id: MeetingId,
    group_id: Option<String>,
) -> CmdResult<()> {
    let paths = state.paths.read().clone();
    if let Some(g) = &group_id
        && !glue::load_or_empty(&paths).contains(g)
    {
        return Err(crate::Error::Internal(format!("no group {g}")).into());
    }
    if let Some(r) = state.recording.set_live_group(&id, group_id.clone()) {
        let summary = r?;
        if let Some((m, _)) = state.recording.live_meeting_json(&id)
            && let Err(e) = state
                .index
                .lock()
                .upsert_meeting(&m, &paths.meeting_dir(&id), false)
        {
            tracing::warn!(error = %e, "set_meeting_group: live index upsert failed");
        }
        events::emit_meeting_updated(&app, &summary);
        publish(&app, &state)?;
        return Ok(());
    }
    if state.processing.is_running(&id) {
        return Err(crate::Error::Busy("the meeting is still processing".into()).into());
    }
    let index = state.index.clone();
    let summary =
        blocking(move || glue::set_stored_meeting_group(&paths, &index, &id, group_id)).await?;
    events::emit_meeting_updated(&app, &summary);
    publish(&app, &state)?;
    Ok(())
}

/// Runs every group's rules over the whole library now. Choices made by hand are kept.
#[tauri::command]
pub async fn apply_group_rules(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<GroupRulesResult> {
    let paths = state.paths.read().clone();
    let file = GroupsFile::load(&paths).map_err(crate::Error::from)?;
    let changed = refile(&state, file).await?;
    publish(&app, &state)?;
    Ok(GroupRulesResult { changed })
}

/// Creates the starter groups (1:1s, Standups, Client calls, Interviews) that do not exist yet, with their rules.
#[tauri::command]
pub async fn add_starter_groups(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<GroupList> {
    let paths = state.paths.read().clone();
    let file = {
        let _guard = glue::edit_lock();
        let mut file = GroupsFile::load(&paths).map_err(crate::Error::from)?;
        let mut added = 0;
        for (name, icon, rules) in starter_groups() {
            if file.find_by_name(name).is_none()
                && file
                    .create(name, None, Some(icon.to_owned()), rules, Utc::now())
                    .is_ok()
            {
                added += 1;
            }
        }
        if added > 0 {
            file.save(&paths).map_err(crate::Error::from)?;
        }
        (added > 0).then_some(file)
    };
    if let Some(file) = file {
        refile(&state, file).await?;
    }
    Ok(publish(&app, &state)?)
}
