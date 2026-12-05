//! Emit helpers: one `emit_*` fn per UI-SPEC 10.5 event, taking the Appendix B payload type (BACKEND-SPEC 8.0).
//! Written up front and frozen. Emission goes through `EventSink` so the recording/detection logic is testable on
//! Linux without the Tauri runtime (`CollectingSink`); `tauri::AppHandle` implements it under feature `desktop`.

use mt_core::ipc::*;
use serde::Serialize;

/// Where an event goes: every window, or one window by label (`hud://*` → "hud", `ui://*` → "main").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmitTarget {
    All,
    Window(&'static str),
}

pub const WINDOW_MAIN: &str = "main";
pub const WINDOW_HUD: &str = "hud";
/// Not a window: events addressed here go to the live feed only (`live::FeedSink`).
pub const WINDOW_FEED: &str = "live-feed";
/// The whole transcript line of a finished segment, for the live feed (docs/LIVE-FEED.md).
pub const EVENT_FEED_SEGMENT: &str = "feed://segment";

/// Object-safe event sink. Payloads are pre-serialised so the trait has no generic methods.
pub trait EventSink: Send + Sync + 'static {
    fn emit_value(&self, target: EmitTarget, event: &'static str, payload: serde_json::Value);
}

fn send<T: Serialize>(sink: &dyn EventSink, target: EmitTarget, event: &'static str, payload: &T) {
    match serde_json::to_value(payload) {
        Ok(v) => sink.emit_value(target, event, v),
        Err(e) => tracing::error!(event, error = %e, "event payload failed to serialise"),
    }
}

/// An event added after the frozen list (`mt_core::ipc_ext`), to every window.
pub fn emit_ext<T: Serialize>(sink: &dyn EventSink, event: &'static str, payload: &T) {
    send(sink, EmitTarget::All, event, payload);
}

/// `EVENT_CALL_DETECTED`.
pub fn emit_call_detected(sink: &dyn EventSink, payload: &CallDetectedEvent) {
    send(sink, EmitTarget::All, EVENT_CALL_DETECTED, payload);
}

/// `EVENT_CALL_IGNORED`.
pub fn emit_call_ignored(sink: &dyn EventSink, payload: &CallIgnoredEvent) {
    send(sink, EmitTarget::All, EVENT_CALL_IGNORED, payload);
}

/// `EVENT_CALL_ENDED`.
pub fn emit_call_ended(sink: &dyn EventSink, payload: &CallEndedEvent) {
    send(sink, EmitTarget::All, EVENT_CALL_ENDED, payload);
}

/// `EVENT_RECORDING_STARTED`.
pub fn emit_recording_started(sink: &dyn EventSink, payload: &RecordingStartedEvent) {
    send(sink, EmitTarget::All, EVENT_RECORDING_STARTED, payload);
}

/// `EVENT_RECORDING_LEVELS`.
pub fn emit_recording_levels(sink: &dyn EventSink, payload: &Levels) {
    send(sink, EmitTarget::All, EVENT_RECORDING_LEVELS, payload);
}

/// `EVENT_RECORDING_GRACE`.
pub fn emit_recording_grace(sink: &dyn EventSink, payload: &RecordingGraceEvent) {
    send(sink, EmitTarget::All, EVENT_RECORDING_GRACE, payload);
}

/// `EVENT_RECORDING_GRACE_CANCELLED`.
pub fn emit_recording_grace_cancelled(
    sink: &dyn EventSink,
    payload: &RecordingGraceCancelledEvent,
) {
    send(
        sink,
        EmitTarget::All,
        EVENT_RECORDING_GRACE_CANCELLED,
        payload,
    );
}

/// `EVENT_RECORDING_RESUMED`.
pub fn emit_recording_resumed(sink: &dyn EventSink, payload: &RecordingResumedEvent) {
    send(sink, EmitTarget::All, EVENT_RECORDING_RESUMED, payload);
}

/// `EVENT_RECORDING_FINISHED`.
pub fn emit_recording_finished(sink: &dyn EventSink, payload: &RecordingFinishedEvent) {
    send(sink, EmitTarget::All, EVENT_RECORDING_FINISHED, payload);
}

/// `EVENT_TRANSCRIPT_PARTIAL`.
pub fn emit_transcript_partial(sink: &dyn EventSink, payload: &TranscriptPartialEvent) {
    send(sink, EmitTarget::All, EVENT_TRANSCRIPT_PARTIAL, payload);
}

/// `EVENT_TRANSCRIPT_SEGMENT`.
pub fn emit_transcript_segment(sink: &dyn EventSink, payload: &TranscriptSegmentEvent) {
    send(sink, EmitTarget::All, EVENT_TRANSCRIPT_SEGMENT, payload);
}

/// `EVENT_FEED_SEGMENT`: the line as written to disk (speaker name included), to the live feed only. Emit it
/// just before `emit_transcript_segment`.
pub fn emit_feed_segment(
    sink: &dyn EventSink,
    meeting_id: &mt_core::ids::MeetingId,
    line: &mt_core::store::transcript::TranscriptLine,
) {
    let payload = serde_json::json!({
        "meeting_id": meeting_id,
        "id": line.id,
        "offset_ms": line.offset_ms,
        "duration_ms": line.duration_ms,
        "source": line.source,
        "speaker_key": line.speaker_key,
        "speaker": line.speaker,
        "speaker_source": line.speaker_source,
        "text": line.text,
        "truncated": line.truncated,
    });
    sink.emit_value(EmitTarget::Window(WINDOW_FEED), EVENT_FEED_SEGMENT, payload);
}

/// `EVENT_FRAMES_KEPT`.
pub fn emit_frames_kept(sink: &dyn EventSink, payload: &FramesKeptEvent) {
    send(sink, EmitTarget::All, EVENT_FRAMES_KEPT, payload);
}

/// `EVENT_SPEAKER_ACTIVE`.
pub fn emit_speaker_active(sink: &dyn EventSink, payload: &SpeakerActiveEvent) {
    send(sink, EmitTarget::All, EVENT_SPEAKER_ACTIVE, payload);
}

/// `EVENT_MEETING_PROCESSING`.
pub fn emit_meeting_processing(sink: &dyn EventSink, payload: &MeetingProcessingEvent) {
    send(sink, EmitTarget::All, EVENT_MEETING_PROCESSING, payload);
}

/// `EVENT_MEETING_SPEAKERS_UPDATED`.
pub fn emit_meeting_speakers_updated(sink: &dyn EventSink, payload: &MeetingSpeakersUpdatedEvent) {
    send(
        sink,
        EmitTarget::All,
        EVENT_MEETING_SPEAKERS_UPDATED,
        payload,
    );
}

/// `EVENT_MEETING_READY`.
pub fn emit_meeting_ready(sink: &dyn EventSink, payload: &MeetingReadyEvent) {
    send(sink, EmitTarget::All, EVENT_MEETING_READY, payload);
}

/// `EVENT_MEETING_UPDATED`.
pub fn emit_meeting_updated(sink: &dyn EventSink, payload: &MeetingUpdatedEvent) {
    send(sink, EmitTarget::All, EVENT_MEETING_UPDATED, payload);
}

/// `EVENT_GROUPS_CHANGED`: the groups, their order or their counts changed.
pub fn emit_groups_changed(sink: &dyn EventSink, payload: &GroupsChangedEvent) {
    send(sink, EmitTarget::All, EVENT_GROUPS_CHANGED, payload);
}

/// `EVENT_MEETING_DELETED`.
pub fn emit_meeting_deleted(sink: &dyn EventSink, payload: &MeetingDeletedEvent) {
    send(sink, EmitTarget::All, EVENT_MEETING_DELETED, payload);
}

/// `EVENT_MEETING_RECOVERED`.
pub fn emit_meeting_recovered(sink: &dyn EventSink, payload: &MeetingRecoveredEvent) {
    send(sink, EmitTarget::All, EVENT_MEETING_RECOVERED, payload);
}

/// `EVENT_PROBLEM_RAISED`.
pub fn emit_problem_raised(sink: &dyn EventSink, payload: &ProblemRaisedEvent) {
    send(sink, EmitTarget::All, EVENT_PROBLEM_RAISED, payload);
}

/// `EVENT_PROBLEM_CLEARED`.
pub fn emit_problem_cleared(sink: &dyn EventSink, payload: &ProblemClearedEvent) {
    send(sink, EmitTarget::All, EVENT_PROBLEM_CLEARED, payload);
}

/// `EVENT_HEALTH_CHANGED`.
pub fn emit_health_changed(sink: &dyn EventSink, payload: &HealthChangedEvent) {
    send(sink, EmitTarget::All, EVENT_HEALTH_CHANGED, payload);
}

/// `EVENT_HEALTH_NOTICE`.
pub fn emit_health_notice(sink: &dyn EventSink, payload: &HealthNoticeEvent) {
    send(sink, EmitTarget::All, EVENT_HEALTH_NOTICE, payload);
}

/// `EVENT_PERMISSION_CHANGED`.
pub fn emit_permission_changed(sink: &dyn EventSink, payload: &PermissionChangedEvent) {
    send(sink, EmitTarget::All, EVENT_PERMISSION_CHANGED, payload);
}

/// `EVENT_SETTINGS_CHANGED`.
pub fn emit_settings_changed(sink: &dyn EventSink, payload: &SettingsChangedEvent) {
    send(sink, EmitTarget::All, EVENT_SETTINGS_CHANGED, payload);
}

/// `EVENT_MODELS_PROGRESS`.
pub fn emit_models_progress(sink: &dyn EventSink, payload: &ModelsProgressEvent) {
    send(sink, EmitTarget::All, EVENT_MODELS_PROGRESS, payload);
}

/// `EVENT_MODELS_FOUND_EXTERNAL`.
pub fn emit_models_found_external(sink: &dyn EventSink, payload: &ModelsFoundExternalEvent) {
    send(sink, EmitTarget::All, EVENT_MODELS_FOUND_EXTERNAL, payload);
}

/// `EVENT_STORAGE_CHANGED`.
pub fn emit_storage_changed(sink: &dyn EventSink, payload: &StorageChangedEvent) {
    send(sink, EmitTarget::All, EVENT_STORAGE_CHANGED, payload);
}

/// `EVENT_SYSTEM_APPEARANCE`.
pub fn emit_system_appearance(sink: &dyn EventSink, payload: &SystemAppearanceEvent) {
    send(sink, EmitTarget::All, EVENT_SYSTEM_APPEARANCE, payload);
}

/// `EVENT_UI_OPEN_MEETING`.
pub fn emit_ui_open_meeting(sink: &dyn EventSink, payload: &UiOpenMeetingEvent) {
    send(
        sink,
        EmitTarget::Window(WINDOW_MAIN),
        EVENT_UI_OPEN_MEETING,
        payload,
    );
}

/// `EVENT_UI_FOCUS_SEARCH` (no payload).
pub fn emit_ui_focus_search(sink: &dyn EventSink) {
    sink.emit_value(
        EmitTarget::Window(WINDOW_MAIN),
        EVENT_UI_FOCUS_SEARCH,
        serde_json::Value::Null,
    );
}

/// `EVENT_UI_SHOW_SHORTCUTS` (no payload): the Help menu's Keyboard Shortcuts.
pub fn emit_ui_show_shortcuts(sink: &dyn EventSink) {
    sink.emit_value(
        EmitTarget::Window(WINDOW_MAIN),
        EVENT_UI_SHOW_SHORTCUTS,
        serde_json::Value::Null,
    );
}

/// `EVENT_UI_TOGGLE_SIDEBAR` (no payload): the View menu's Toggle Sidebar.
pub fn emit_ui_toggle_sidebar(sink: &dyn EventSink) {
    sink.emit_value(
        EmitTarget::Window(WINDOW_MAIN),
        EVENT_UI_TOGGLE_SIDEBAR,
        serde_json::Value::Null,
    );
}

/// `EVENT_HUD_SHOW`.
pub fn emit_hud_show(sink: &dyn EventSink, payload: &HudShowEvent) {
    send(
        sink,
        EmitTarget::Window(WINDOW_HUD),
        EVENT_HUD_SHOW,
        payload,
    );
}

/// `EVENT_HUD_HIDE` (no payload).
pub fn emit_hud_hide(sink: &dyn EventSink) {
    sink.emit_value(
        EmitTarget::Window(WINDOW_HUD),
        EVENT_HUD_HIDE,
        serde_json::Value::Null,
    );
}

/// `EVENT_TEST_DONE`.
pub fn emit_test_done(sink: &dyn EventSink, payload: &TestDoneEvent) {
    send(sink, EmitTarget::All, EVENT_TEST_DONE, payload);
}

/// Every event name, for the frontend-contract test.
pub const ALL_EVENTS: [&str; 34] = [
    EVENT_CALL_DETECTED,
    EVENT_CALL_IGNORED,
    EVENT_CALL_ENDED,
    EVENT_RECORDING_STARTED,
    EVENT_RECORDING_LEVELS,
    EVENT_RECORDING_GRACE,
    EVENT_RECORDING_GRACE_CANCELLED,
    EVENT_RECORDING_RESUMED,
    EVENT_RECORDING_FINISHED,
    EVENT_TRANSCRIPT_PARTIAL,
    EVENT_TRANSCRIPT_SEGMENT,
    EVENT_FRAMES_KEPT,
    EVENT_SPEAKER_ACTIVE,
    EVENT_MEETING_PROCESSING,
    EVENT_MEETING_SPEAKERS_UPDATED,
    EVENT_MEETING_READY,
    EVENT_MEETING_UPDATED,
    EVENT_MEETING_DELETED,
    EVENT_MEETING_RECOVERED,
    EVENT_PROBLEM_RAISED,
    EVENT_PROBLEM_CLEARED,
    EVENT_PERMISSION_CHANGED,
    EVENT_SETTINGS_CHANGED,
    EVENT_MODELS_PROGRESS,
    EVENT_MODELS_FOUND_EXTERNAL,
    EVENT_STORAGE_CHANGED,
    EVENT_SYSTEM_APPEARANCE,
    EVENT_UI_OPEN_MEETING,
    EVENT_UI_FOCUS_SEARCH,
    EVENT_UI_TOGGLE_SIDEBAR,
    EVENT_UI_SHOW_SHORTCUTS,
    EVENT_HUD_SHOW,
    EVENT_HUD_HIDE,
    EVENT_TEST_DONE,
];

/// Test sink that records `(target, event, payload)`.
#[derive(Debug, Default)]
pub struct CollectingSink {
    pub events: parking_lot::Mutex<Vec<(EmitTarget, &'static str, serde_json::Value)>>,
}

impl CollectingSink {
    pub fn names(&self) -> Vec<&'static str> {
        self.events.lock().iter().map(|e| e.1).collect()
    }
}

impl EventSink for CollectingSink {
    fn emit_value(&self, target: EmitTarget, event: &'static str, payload: serde_json::Value) {
        self.events.lock().push((target, event, payload));
    }
}

#[cfg(feature = "desktop")]
impl<R: tauri::Runtime> EventSink for tauri::AppHandle<R> {
    fn emit_value(&self, target: EmitTarget, event: &'static str, payload: serde_json::Value) {
        use tauri::Emitter;
        let r = match target {
            EmitTarget::All => self.emit(event, payload),
            EmitTarget::Window(label) => self.emit_to(label, event, payload),
        };
        if let Err(e) = r {
            tracing::warn!(event, error = %e, "emit failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_events_target_hud_window() {
        let sink = CollectingSink::default();
        emit_hud_hide(&sink);
        assert_eq!(sink.events.lock()[0].0, EmitTarget::Window(WINDOW_HUD));
    }
}
