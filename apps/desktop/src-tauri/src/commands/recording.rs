//! Recording commands (UI-SPEC 10.2/10.3; BACKEND-SPEC 1.5.2, 4.3).

use mt_core::ids::CallId;
use mt_core::ipc::*;
use tauri::{AppHandle, State};

use super::CmdResult;
use crate::hud::{HudDispatch, dispatch};
use crate::recording::{StartArgs, StopCause};
use crate::state::AppState;

#[tauri::command]
pub async fn get_recording_state(state: State<'_, AppState>) -> CmdResult<RecordingState> {
    let mut snap = state.recording.snapshot();
    if snap.call.is_none() {
        snap.call = state.detection.current_call();
    }
    if snap.problem.is_none() {
        snap.problem = state.problems.lock().current().cloned();
    }
    if snap.state == RecordingStateKind::Idle && snap.call.is_some() {
        snap.state = RecordingStateKind::Detected;
    }
    Ok(snap)
}

/// Rejected with `{code: "screen_permission"}` when Screen Recording is off.
#[tauri::command]
pub async fn start_recording(state: State<'_, AppState>, call_id: Option<CallId>) -> CmdResult<()> {
    state.start_recording(call_id).await?;
    Ok(())
}

#[tauri::command]
pub async fn stop_recording(state: State<'_, AppState>) -> CmdResult<()> {
    state.recording.stop(StopCause::User).await?;
    Ok(())
}

#[tauri::command]
pub async fn keep_recording(state: State<'_, AppState>) -> CmdResult<()> {
    state.recording.keep().await?;
    Ok(())
}

#[tauri::command]
pub async fn ignore_call(state: State<'_, AppState>, call_id: CallId) -> CmdResult<()> {
    state.detection.ignore(&call_id);
    Ok(())
}

#[tauri::command]
pub async fn switch_recording(state: State<'_, AppState>, call_id: CallId) -> CmdResult<()> {
    state.switch_recording(call_id).await?;
    Ok(())
}

#[tauri::command]
pub async fn subscribe_levels(state: State<'_, AppState>) -> CmdResult<()> {
    let n = state
        .levels_subscribers
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        + 1;
    state.recording.set_levels_subscribers(n);
    Ok(())
}

#[tauri::command]
pub async fn unsubscribe_levels(state: State<'_, AppState>) -> CmdResult<()> {
    // Saturating decrement by hand: `fetch_update` is deprecated on current stable and its replacement
    // `try_update` is newer than our MSRV.
    let counter = &state.levels_subscribers;
    let mut prev = counter.load(std::sync::atomic::Ordering::SeqCst);
    loop {
        match counter.compare_exchange(
            prev,
            prev.saturating_sub(1),
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        ) {
            Ok(_) => break,
            Err(now) => prev = now,
        }
    }
    state
        .recording
        .set_levels_subscribers(prev.saturating_sub(1));
    Ok(())
}

#[tauri::command]
pub async fn start_test_recording(state: State<'_, AppState>) -> CmdResult<()> {
    state.recording.start(StartArgs::Test).await?;
    Ok(())
}

/// `hud_action{variant, action}` (1.5.5 dispatch table, plus the `grace` stop-grace panel of revision R1).
#[tauri::command]
pub async fn hud_action(
    app: AppHandle,
    state: State<'_, AppState>,
    variant: HudVariant,
    action: HudAction,
) -> CmdResult<()> {
    tracing::debug!(?variant, ?action, "hud action");
    if variant == HudVariant::Grace {
        // The grace panel lives outside the priority queue: any action hides it, primary also keeps recording.
        state.hud.hide_grace(&app);
        if dispatch(variant, action) == HudDispatch::KeepRecording {
            state.recording.keep().await?;
        }
        return Ok(());
    }
    let showing = state.hud.showing().filter(|e| e.variant == variant);
    let r: crate::Result<()> = match dispatch(variant, action) {
        HudDispatch::PauseTimer => {
            state.hud.set_hover(true);
            Ok(())
        }
        HudDispatch::ResumeTimer => {
            state.hud.set_hover(false);
            Ok(())
        }
        HudDispatch::StartRecording => {
            state.hud.hide(&app);
            let call = showing
                .and_then(|e| e.call)
                .map(|c| c.call_id)
                .or_else(|| state.detection.current_call().map(|c| c.call_id));
            state.start_recording(call).await
        }
        HudDispatch::IgnoreCall => {
            state.hud.hide(&app);
            if let Some(call) = showing
                .and_then(|e| e.call)
                .or_else(|| state.detection.current_call())
            {
                state.detection.ignore(&call.call_id);
            }
            Ok(())
        }
        HudDispatch::OpenPrivacyPaneScreen => {
            crate::state::open_privacy_pane(&app, PermissionKind::Screen)
        }
        HudDispatch::StopRecording => {
            state.hud.hide(&app);
            state.recording.stop(StopCause::User).await
        }
        HudDispatch::ShowMainWindow => {
            state.hud.hide(&app);
            match showing.and_then(|e| e.meeting) {
                Some(m) => crate::windows::open_meeting(&app, m.id, None),
                None => crate::windows::show_main(&app)?,
            }
            Ok(())
        }
        HudDispatch::ProblemAction(_) => {
            let (command, meeting) = match showing.and_then(|e| e.problem) {
                Some(p) => (p.action.map(|a| a.command), None),
                None => (
                    state
                        .problems
                        .lock()
                        .current()
                        .and_then(|p| p.action.as_ref().map(|a| a.command.clone())),
                    None,
                ),
            };
            state.hud.hide(&app);
            match command {
                Some(c) => crate::state::run_problem_action(&app, &c, meeting).await,
                None => Ok(()),
            }
        }
        HudDispatch::SwitchRecording => {
            state.hud.hide(&app);
            match showing.and_then(|e| e.call) {
                Some(call) => state.switch_recording(call.call_id).await,
                None => Ok(()),
            }
        }
        HudDispatch::Hide => {
            state.hud.hide(&app);
            Ok(())
        }
        HudDispatch::HideAsTimeout => {
            state.hud.hide(&app);
            state.detection.prompt_timed_out();
            Ok(())
        }
        HudDispatch::KeepRecording => state.recording.keep().await,
        HudDispatch::None => Ok(()),
    };
    r?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grace_variant_parses() {
        let v: HudVariant = serde_json::from_str("\"grace\"").expect("grace");
        assert_eq!(v, HudVariant::Grace);
        let v: HudVariant = serde_json::from_str("\"newCall\"").expect("newCall");
        assert_eq!(v, HudVariant::NewCall);
    }
}
