//! `HudController`: nspanel creation, show/hide variants, positioning, auto-dismiss timers (BACKEND-SPEC 1.5.5, 4.8).
//! `HudQueue` is the pure priority/queue logic tested on Linux.

use std::time::Instant;

use mt_core::ipc::{HudAction, HudShowEvent, HudVariant};

/// The command a `hud_action` dispatches to (1.5.5 table).
#[derive(Clone, Debug, PartialEq)]
pub enum HudDispatch {
    StartRecording,
    IgnoreCall,
    OpenPrivacyPaneScreen,
    StopRecording,
    ShowMainWindow,
    ProblemAction(String),
    SwitchRecording,
    Hide,
    /// A: close counts as prompt timeout, not ignore.
    HideAsTimeout,
    PauseTimer,
    ResumeTimer,
    None,
}

pub fn dispatch(variant: HudVariant, action: HudAction) -> HudDispatch {
    todo!()
}

/// Auto-dismiss per variant (4.8): A 20 s, A′ none, B 4 s, C 8 s, D none, E 20 s.
pub fn auto_dismiss_ms(variant: HudVariant) -> Option<u64> {
    todo!()
}

/// Pure priority/queue rules of 4.8.
#[derive(Debug, Default)]
pub struct HudQueue {
    showing: Option<(HudShowEvent, Option<Instant>)>,
    queued: Vec<HudShowEvent>,
    paused: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HudCommand {
    Show(Box<HudShowEvent>),
    Hide,
}

impl HudQueue {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn request(&mut self, ev: HudShowEvent, now: Instant) -> Vec<HudCommand> {
        todo!()
    }
    pub fn dismiss(&mut self, now: Instant) -> Vec<HudCommand> {
        todo!()
    }
    pub fn set_hover(&mut self, hovering: bool, now: Instant) {
        todo!()
    }
    pub fn tick(&mut self, now: Instant) -> Vec<HudCommand> {
        todo!()
    }
}

pub struct HudController {
    queue: parking_lot::Mutex<HudQueue>,
}

impl HudController {
    pub fn new() -> Self {
        Self {
            queue: parking_lot::Mutex::new(HudQueue::new()),
        }
    }

    /// Creates the hidden `hud` nspanel (macOS) / a plain hidden always-on-top window elsewhere.
    #[cfg(feature = "desktop")]
    pub fn create(&self, app: &tauri::AppHandle) -> crate::Result<()> {
        todo!()
    }

    #[cfg(feature = "desktop")]
    pub fn show(&self, app: &tauri::AppHandle, ev: HudShowEvent) {
        todo!()
    }

    #[cfg(feature = "desktop")]
    pub fn hide(&self, app: &tauri::AppHandle) {
        todo!()
    }
}

impl Default for HudController {
    fn default() -> Self {
        Self::new()
    }
}
