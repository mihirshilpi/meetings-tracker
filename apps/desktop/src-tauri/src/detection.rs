//! `DetectionService`: owns the shared mic listener + observer, the `TeamsDetector`, prompt timers and the
//! `on_call` policy (BACKEND-SPEC 1.5, 4.2 notes).

use std::sync::Arc;

use mt_capture::detector::TeamsDetector;
use mt_capture::mic_listener::MicListenerShared;
use mt_capture::observer::ObserverShared;
use mt_core::ids::CallId;
use mt_core::ipc::{self, OnCall};

use crate::events::EventSink;

/// What the controller/HUD does on `CallDetected` (policy × can_record).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallAction {
    /// HUD A (or A′ when !can_record).
    Prompt,
    PromptBlocked,
    StartRecording,
    LogOnly,
    /// A recording is live: HUD E.
    OfferSwitch,
}

/// Pure policy of 4.2 notes: Ask → prompt; Always → start; Never → log only; blocked when Screen Recording is off.
pub fn decide(policy: OnCall, can_record: bool, while_recording: bool) -> CallAction {
    todo!()
}

pub struct DetectionService {
    detector: parking_lot::Mutex<TeamsDetector>,
    mic_listener: Option<Arc<MicListenerShared>>,
    observer: Option<ObserverShared>,
    events: Arc<dyn EventSink>,
}

impl DetectionService {
    pub fn new(
        detector: TeamsDetector,
        mic_listener: Option<Arc<MicListenerShared>>,
        observer: Option<ObserverShared>,
        events: Arc<dyn EventSink>,
    ) -> Self {
        Self {
            detector: parking_lot::Mutex::new(detector),
            mic_listener,
            observer,
            events,
        }
    }

    /// Spawns the input loop (mic listener + observer broadcasts + 1 s tick).
    pub fn start(self: &Arc<Self>) {
        todo!()
    }

    pub fn current_call(&self) -> Option<ipc::DetectedCall> {
        self.detector.lock().current_call().cloned()
    }

    /// `ignore_call` → `call://ignored`.
    pub fn ignore(&self, call_id: &CallId) {
        todo!()
    }

    pub fn shared_mic_listener(&self) -> Option<Arc<MicListenerShared>> {
        self.mic_listener.clone()
    }

    pub fn shared_observer(&self) -> Option<ObserverShared> {
        self.observer.clone()
    }

    /// Sleep/wake decision input: call window still present or Teams still holds the mic.
    pub fn episode_evidence(&self) -> bool {
        self.detector.lock().episode_evidence()
    }
}
