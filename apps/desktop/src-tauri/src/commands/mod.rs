//! Command registration (BACKEND-SPEC 1.5.2: every invoke of UI-SPEC 10.2 / 10.3). Errors serialise as
//! `{code, message}` (`mt_core::ipc::InvokeError`).

pub mod audio;
pub mod extras;
pub mod groups;
pub mod library;
pub mod live;
pub mod mcp;
pub mod misc;
pub mod models;
pub mod permissions;
pub mod recording;
pub mod settings;

pub type CmdResult<T> = std::result::Result<T, mt_core::ipc::InvokeError>;

/// Runs blocking filesystem / SQLite work off the async runtime.
pub(crate) async fn blocking<T, F>(f: F) -> crate::Result<T>
where
    F: FnOnce() -> crate::Result<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| crate::Error::Internal(format!("blocking task: {e}")))?
}

/// The `invoke_handler` for `tauri::Builder`.
pub fn handler() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        library::list_meetings,
        library::get_meeting,
        library::get_transcript,
        library::get_frames,
        library::search,
        library::search_facets,
        library::get_recent_segments,
        library::get_suggestions,
        library::set_title,
        library::rename_speaker,
        library::rerun_diarization,
        audio::set_audio_pinned,
        audio::delete_meeting_audio,
        audio::preview_audio_cleanup,
        audio::confirm_audio_cleanup,
        audio::reprocess_meeting,
        audio::restore_previous_transcript,
        library::delete_meeting,
        library::export_markdown,
        library::copy_transcript,
        library::copy_text,
        library::reveal_in_finder,
        library::save_frame,
        recording::get_recording_state,
        recording::start_recording,
        recording::stop_recording,
        recording::keep_recording,
        recording::ignore_call,
        recording::switch_recording,
        recording::subscribe_levels,
        recording::unsubscribe_levels,
        recording::start_test_recording,
        recording::hud_action,
        settings::get_settings,
        settings::set_settings,
        settings::get_ui_state,
        settings::set_ui_state,
        settings::get_storage,
        settings::clean_snapshots,
        settings::choose_storage_location,
        settings::get_appearance,
        permissions::get_permissions,
        permissions::request_permission,
        permissions::open_privacy_pane,
        permissions::relaunch,
        permissions::calendar_status,
        permissions::request_calendar_access,
        permissions::open_calendar_privacy_pane,
        models::get_models,
        models::link_external_models,
        models::copy_external_models,
        models::download_model,
        models::cancel_download,
        models::cancel_copy_external_models,
        models::set_active_engine,
        mcp::get_mcp_config,
        mcp::check_mcp,
        misc::show_main_window,
        misc::report_issue,
        misc::open_logs,
        misc::reveal_path,
        misc::get_app_info,
        misc::open_settings,
        misc::open_onboarding,
        misc::close_onboarding,
        mcp::reinstall_mcp,
        live::get_live_feed,
        live::set_live_feed,
        live::regenerate_live_token,
        live::get_agent_cards,
        live::dismiss_agent_card,
        live::agent_card_action,
        live::open_agent_card,
        live::set_cards_panel_height,
        live::reveal_live_folder,
        live::show_test_card,
        mcp::get_claude_desktop_status,
        mcp::connect_claude_desktop,
        extras::edit_segment_text,
        extras::revert_segment_text,
        extras::delete_segments,
        extras::list_marks,
        extras::add_mark,
        extras::set_mark_note,
        extras::delete_mark,
        extras::get_vocabulary,
        extras::set_vocabulary,
        extras::dismiss_vocabulary_suggestion,
        extras::apply_vocabulary_to_past,
        extras::list_people,
        extras::get_person,
        extras::get_person_lines,
        extras::add_person,
        extras::update_person,
        extras::merge_people,
        extras::remove_person,
        extras::get_automation,
        extras::set_automation,
        extras::choose_export_folder,
        extras::export_now,
        extras::export_all,
        extras::test_meeting_hook,
        groups::list_groups,
        groups::create_group,
        groups::update_group,
        groups::delete_group,
        groups::reorder_groups,
        groups::set_meeting_group,
        groups::apply_group_rules,
        groups::add_starter_groups,
        mcp::install_mcp,
    ]
}
