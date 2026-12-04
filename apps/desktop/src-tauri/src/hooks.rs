//! Seams between the pure recording/detection logic and the Tauri runtime (HUD panel, tray, permission state).
//!
//! The controller, the detection service and the processing runner never touch `tauri` directly: they emit IPC
//! events through [`crate::events::EventSink`] and call these hooks for the native surfaces (BACKEND-SPEC 4.8 HUD
//! variants, 1.5.5 tray). The desktop build implements them over an `AppHandle`; tests and `--no-default-features`
//! builds use [`NoopHooks`] / [`StaticPermissions`].

use chrono::{DateTime, Utc};
use mt_core::ids::{CallId, MeetingId};
use mt_core::ipc::{
    DetectedCall, MeetingSummary, ProblemCode, ProblemRaisedEvent, RecordingStartedEvent,
};

/// Native UI reactions to recording/detection milestones. Every method has a no-op default.
pub trait UiHooks: Send + Sync + 'static {
    /// HUD A (`blocked == false`) or A′ (`blocked == true`) for a freshly detected call.
    fn call_prompt(&self, _call: &DetectedCall, _blocked: bool) {}
    /// HUD E: a different call started while recording.
    fn call_offer_switch(&self, _call: &DetectedCall) {}
    /// The call ended or was ignored: hide any HUD about it.
    fn call_gone(&self, _call_id: &CallId) {}
    /// HUD B and the tray recording glyph.
    fn recording_started(&self, _ev: &RecordingStartedEvent) {}
    /// Stop grace began (frontend-gaps "Backend needs": `hud://show{variant: "grace"}`).
    fn grace_started(&self, _meeting_id: &MeetingId, _ends_at: DateTime<Utc>) {}
    /// Stop grace was cancelled (Keep Recording / rejoin).
    fn grace_cancelled(&self, _meeting_id: &MeetingId) {}
    /// Finishing completed; processing starts (tray grey dot).
    fn recording_finished(&self, _meeting_id: &MeetingId) {}
    /// HUD C (unless `main` shows this meeting). `disk_full` selects the "Saved what fit" copy.
    fn meeting_ready(&self, _summary: &MeetingSummary, _disk_full: bool) {}
    /// HUD D while recording; tray problem glyph.
    fn problem_raised(&self, _ev: &ProblemRaisedEvent, _while_recording: bool) {}
    /// A problem went away ("Back to full recording" for 3 s).
    fn problem_cleared(&self, _code: ProblemCode) {}
    /// A capture-health notice (or its recovery) to show in the panel while recording.
    fn health_notice(&self, _ev: &mt_core::ipc::HealthNoticeEvent) {}
    /// Anything the tray derives its state from changed.
    fn state_changed(&self) {}
}

/// Hooks that do nothing (tests, headless tools).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopHooks;

impl UiHooks for NoopHooks {}

/// Read-only view of the TCC permissions (implemented by [`crate::permissions::PermissionsService`]).
pub trait PermissionView: Send + Sync + 'static {
    /// Screen Recording granted (system audio + snapshots).
    fn screen(&self) -> bool;
    /// Microphone granted.
    fn microphone(&self) -> bool;
    /// Accessibility granted (speaker names).
    fn accessibility(&self) -> bool;
}

/// Fixed permission answers (tests and the Linux stub path).
#[derive(Debug, Clone, Copy)]
pub struct StaticPermissions {
    /// Screen Recording.
    pub screen: bool,
    /// Microphone.
    pub microphone: bool,
    /// Accessibility.
    pub accessibility: bool,
}

impl StaticPermissions {
    /// Everything granted.
    pub const ALL: StaticPermissions = StaticPermissions {
        screen: true,
        microphone: true,
        accessibility: true,
    };
}

impl PermissionView for StaticPermissions {
    fn screen(&self) -> bool {
        self.screen
    }
    fn microphone(&self) -> bool {
        self.microphone
    }
    fn accessibility(&self) -> bool {
        self.accessibility
    }
}

/// What the recording controller tells the Teams detector (BACKEND-SPEC 4.2 `RecordingStarted` / `RecordingEnded`)
/// and asks it on wake from sleep. Implemented by [`crate::detection::DetectionService`].
pub trait DetectionLink: Send + Sync + 'static {
    /// A recording attached to `call_id` (None for a manual recording).
    fn recording_started(&self, call_id: Option<&CallId>);
    /// The live recording finished.
    fn recording_ended(&self);
    /// Call window still present or Teams still holds the mic.
    fn episode_evidence(&self) -> bool;
}
