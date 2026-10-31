//! `RecordingController`: the session FSM of BACKEND-SPEC 4.3; owns `CaptureSession` + engine streams + writers.

pub mod pipeline;
pub mod processing;
pub mod recovery;
pub mod speakers;

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use mt_capture::auto_end::StopReason;
use mt_capture::session::StreamKind;
use mt_core::ids::{CallId, MeetingId};
use mt_core::ipc;

use crate::Result;
use crate::events::EventSink;

pub enum StartArgs {
    Teams { call: ipc::DetectedCall },
    Manual,
    Test,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopCause {
    User,
    Switch,
    Grace,
    DiskFull,
    Quit,
    Fatal(String),
}

/// States of 4.3 (Ready is not a controller state).
#[derive(Clone, Debug, PartialEq)]
pub enum ControllerState {
    Idle,
    Starting,
    Recording {
        meeting_id: MeetingId,
    },
    Grace {
        meeting_id: MeetingId,
        ends_at: DateTime<Utc>,
        reason: StopReason,
    },
    Finishing {
        meeting_id: MeetingId,
        cause: StopCause,
    },
    Processing {
        meeting_id: MeetingId,
        stage: ipc::ProcessingStage,
    },
    Test,
}

impl StopCause {
    /// Stop-cause → `recording://finished` reason mapping of 4.3.
    pub fn reason(&self, grace_reason: Option<StopReason>) -> String {
        todo!()
    }
}

pub struct RecordingController {
    events: Arc<dyn EventSink>,
    state: parking_lot::Mutex<ControllerState>,
}

impl RecordingController {
    pub fn new(events: Arc<dyn EventSink>) -> Self {
        Self {
            events,
            state: parking_lot::Mutex::new(ControllerState::Idle),
        }
    }

    pub async fn start(&self, args: StartArgs) -> Result<ipc::RecordingStartedEvent> {
        todo!()
    }

    /// Recording|Grace -> Finishing.
    pub async fn stop(&self, cause: StopCause) -> Result<()> {
        todo!()
    }

    /// Grace -> Recording.
    pub async fn keep(&self) -> Result<()> {
        todo!()
    }

    /// Recording -> Grace (if call matches).
    pub async fn on_call_ended(&self, call_id: &CallId, reason: StopReason) {
        todo!()
    }

    /// Grace -> Recording; or Processing/Ready within RESUME_WINDOW -> Recording (resume).
    pub async fn on_call_rejoined(&self, call_id: &CallId) {
        todo!()
    }

    pub fn snapshot(&self) -> ipc::RecordingState {
        todo!()
    }

    /// Permission re-granted.
    pub async fn resume_stream(&self, kind: StreamKind) {
        todo!()
    }

    /// UI-SPEC row 13.
    pub async fn on_sleep_wake(&self, slept_for: Duration) {
        todo!()
    }

    pub fn recent_segments(&self, n: usize) -> Vec<ipc::Segment> {
        todo!()
    }

    /// Manual recording + Teams call starts: app becomes teams, title updates.
    pub fn adopt_call(&self, call: &ipc::DetectedCall) {
        todo!()
    }

    /// The 1 s tick: grace expiry, journal heartbeat, disk check, sleep-gap detection.
    pub async fn tick(&self, now: Instant) {
        todo!()
    }

    pub fn state(&self) -> ControllerState {
        self.state.lock().clone()
    }

    pub fn is_idle(&self) -> bool {
        matches!(
            *self.state.lock(),
            ControllerState::Idle | ControllerState::Processing { .. }
        )
    }
}
