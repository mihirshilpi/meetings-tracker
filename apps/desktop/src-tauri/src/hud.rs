//! `HudController`: nspanel creation, show/hide variants, positioning, auto-dismiss timers (BACKEND-SPEC 1.5.5, 4.8).
//! `HudQueue` is the pure priority/queue logic tested on Linux.
//!
//! Only one HUD is visible at a time; priority D > E > A′ > A > C > B. A higher-priority request replaces the
//! current HUD; a lower one is dropped, except C (Saved), which is queued and shown once the higher one hides. The
//! HUD page runs its own auto-dismiss (and pauses it on hover); the Rust timer is a fallback that fires
//! [`HUD_FALLBACK_SLACK_MS`] after the page's (frontend-gaps "Backend needs": no second timer racing the page).

use std::time::{Duration, Instant};

use mt_core::ipc::{HudAction, HudShowEvent, HudVariant};

/// How much later than the page the Rust fallback timer fires.
pub const HUD_FALLBACK_SLACK_MS: u64 = 5_000;
/// `hud://hide` is emitted first; the panel is ordered out this much later (exit animation).
pub const HUD_ORDER_OUT_DELAY_MS: u64 = 300;

/// The command a `hud_action` dispatches to (1.5.5 table).
#[derive(Clone, Debug, PartialEq)]
pub enum HudDispatch {
    StartRecording,
    IgnoreCall,
    OpenPrivacyPaneScreen,
    StopRecording,
    ShowMainWindow,
    /// The showing problem's `action.command`; [`dispatch`] returns an empty string, which the controller fills
    /// from the HUD currently shown.
    ProblemAction(String),
    SwitchRecording,
    Hide,
    /// A: close counts as prompt timeout, not ignore.
    HideAsTimeout,
    PauseTimer,
    ResumeTimer,
    /// Grace panel primary: cancel the stop grace and keep recording.
    KeepRecording,
    None,
}

/// The 1.5.5 dispatch table.
pub fn dispatch(variant: HudVariant, action: HudAction) -> HudDispatch {
    use HudAction as A;
    use HudVariant as V;
    match (variant, action) {
        (_, A::Hover) => HudDispatch::PauseTimer,
        (_, A::Unhover) => HudDispatch::ResumeTimer,
        (V::Detected, A::Primary) => HudDispatch::StartRecording,
        (V::Detected, A::Secondary) => HudDispatch::IgnoreCall,
        (V::Detected, A::Close) => HudDispatch::HideAsTimeout,
        (V::Blocked, A::Primary) => HudDispatch::OpenPrivacyPaneScreen,
        (V::Recording, A::Primary) => HudDispatch::StopRecording,
        (V::Saved, A::Primary) => HudDispatch::ShowMainWindow,
        (V::Problem, A::Primary) => HudDispatch::ProblemAction(String::new()),
        (V::NewCall, A::Primary) => HudDispatch::SwitchRecording,
        (V::NewCall, A::Secondary) => HudDispatch::Hide,
        (V::Grace, A::Primary) => HudDispatch::KeepRecording,
        (_, A::Close) => HudDispatch::Hide,
        (V::Blocked | V::Recording | V::Saved | V::Problem | V::Grace, A::Secondary) => {
            HudDispatch::None
        }
    }
}

/// Auto-dismiss per variant (4.8): A 20 s, A′ none, B 4 s, C 8 s, D 15 s, E 20 s.
pub fn auto_dismiss_ms(variant: HudVariant) -> Option<u64> {
    use crate::consts::*;
    match variant {
        HudVariant::Detected => HUD_A_MS,
        HudVariant::Blocked => HUD_A_PRIME_MS,
        HudVariant::Recording => HUD_B_MS,
        HudVariant::Saved => HUD_C_MS,
        HudVariant::Problem => HUD_D_MS,
        HudVariant::NewCall => HUD_E_MS,
        // The grace panel stays until the grace ends or the user acts.
        HudVariant::Grace => None,
    }
}

/// Problems that interrupt with a panel: the ones that are losing part of the recording right now and that
/// the user can do something about. The rest (no snapshots, no speaker names, speaker separation failed, model
/// missing) cost nothing that can be fixed mid-call; they show in the menu bar and in the meeting, not on top
/// of the call.
pub fn problem_interrupts(code: mt_core::ipc::ProblemCode) -> bool {
    use mt_core::ipc::ProblemCode as C;
    match code {
        C::ScreenRevoked | C::MicRevoked | C::AudioTap | C::DiskLow | C::DiskFull => true,
        C::FramesSidecar | C::ModelMissing | C::DiarizationFailed | C::AxAdapter => false,
    }
}

/// A recording this short is a false start (a click that raced the automatic start, a call that never
/// connected). It is kept, but not announced.
pub const SAVED_PANEL_MIN_MS: u64 = 5_000;

/// Whether a finished meeting gets the "saved" panel.
pub fn announce_saved(duration_ms: u64, disk_full: bool, already_on_screen: bool) -> bool {
    disk_full || (!already_on_screen && duration_ms >= SAVED_PANEL_MIN_MS)
}

/// Priority rank (higher wins): D > E > A′ > A > C > B.
pub fn priority(variant: HudVariant) -> u8 {
    match variant {
        HudVariant::Problem => 6,
        HudVariant::NewCall => 5,
        HudVariant::Blocked => 4,
        HudVariant::Detected => 3,
        HudVariant::Saved => 2,
        HudVariant::Recording | HudVariant::Grace => 1,
    }
}

/// Pure priority/queue rules of 4.8.
#[derive(Debug, Default)]
pub struct HudQueue {
    showing: Option<(HudShowEvent, Option<Instant>)>,
    queued: Vec<HudShowEvent>,
    paused: bool,
    /// Time left on the timer while hover pauses it.
    remaining: Option<Duration>,
    /// Added to every auto-dismiss (fallback behind the page's own timer).
    slack: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HudCommand {
    Show(Box<HudShowEvent>),
    Hide,
}

impl HudQueue {
    /// Timers fire exactly at `auto_dismiss_ms` (tests).
    pub fn new() -> Self {
        Self::default()
    }

    /// Timers fire `slack` after `auto_dismiss_ms` (the app: a fallback behind the page's own timer).
    pub fn with_fallback_slack(slack: Duration) -> Self {
        Self {
            slack,
            ..Self::default()
        }
    }

    /// The HUD currently shown.
    pub fn showing(&self) -> Option<&HudShowEvent> {
        self.showing.as_ref().map(|(e, _)| e)
    }

    /// Variant of the HUD currently shown.
    pub fn showing_variant(&self) -> Option<HudVariant> {
        self.showing().map(|e| e.variant)
    }

    fn deadline(&self, ev: &HudShowEvent, now: Instant) -> Option<Instant> {
        ev.auto_dismiss_ms
            .map(|ms| now + Duration::from_millis(ms) + self.slack)
    }

    fn show_now(&mut self, ev: HudShowEvent, now: Instant) -> HudCommand {
        let deadline = self.deadline(&ev, now);
        self.paused = false;
        self.remaining = None;
        self.showing = Some((ev.clone(), deadline));
        HudCommand::Show(Box::new(ev))
    }

    /// A show request (4.8 priority rules).
    pub fn request(&mut self, ev: HudShowEvent, now: Instant) -> Vec<HudCommand> {
        let Some((current, _)) = &self.showing else {
            return vec![self.show_now(ev, now)];
        };
        let cur_p = priority(current.variant);
        let new_p = priority(ev.variant);
        if new_p >= cur_p {
            if current.variant == HudVariant::Saved && ev.variant != HudVariant::Saved {
                let saved = current.clone();
                self.queued.push(saved);
            }
            return vec![self.show_now(ev, now)];
        }
        if ev.variant == HudVariant::Saved {
            // Only the newest Saved is worth showing later.
            self.queued.retain(|q| q.variant != HudVariant::Saved);
            self.queued.push(ev);
        } else {
            tracing::debug!(dropped = ?ev.variant, showing = ?current.variant, "hud: lower-priority request dropped");
        }
        Vec::new()
    }

    /// The current HUD goes away (button, ✕, timer); a queued C is shown next.
    pub fn dismiss(&mut self, now: Instant) -> Vec<HudCommand> {
        if self.showing.take().is_none() {
            return Vec::new();
        }
        self.paused = false;
        self.remaining = None;
        let mut out = vec![HudCommand::Hide];
        if !self.queued.is_empty() {
            let next = self.queued.remove(0);
            out.push(self.show_now(next, now));
        }
        out
    }

    /// Hides the current HUD when `pred` matches it and drops matching queued requests.
    pub fn remove_where(
        &mut self,
        now: Instant,
        pred: impl Fn(&HudShowEvent) -> bool,
    ) -> Vec<HudCommand> {
        self.queued.retain(|q| !pred(q));
        match self.showing() {
            Some(ev) if pred(ev) => self.dismiss(now),
            _ => Vec::new(),
        }
    }

    /// Hover pauses the timer; leaving resumes it with the time that was left.
    pub fn set_hover(&mut self, hovering: bool, now: Instant) {
        let Some((_, deadline)) = self.showing.as_mut() else {
            return;
        };
        if hovering && !self.paused {
            self.paused = true;
            self.remaining = deadline.map(|d| d.saturating_duration_since(now));
            *deadline = None;
        } else if !hovering && self.paused {
            self.paused = false;
            *deadline = self.remaining.take().map(|r| now + r);
        }
    }

    /// Fires the auto-dismiss timer.
    pub fn tick(&mut self, now: Instant) -> Vec<HudCommand> {
        match &self.showing {
            Some((_, Some(deadline))) if !self.paused && now >= *deadline => self.dismiss(now),
            _ => Vec::new(),
        }
    }
}

pub struct HudController {
    queue: parking_lot::Mutex<HudQueue>,
    /// The grace HUD (`HudVariant::Grace`, shown outside the priority queue) is showing.
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    grace_showing: parking_lot::Mutex<bool>,
}

impl HudController {
    pub fn new() -> Self {
        Self {
            queue: parking_lot::Mutex::new(HudQueue::with_fallback_slack(Duration::from_millis(
                HUD_FALLBACK_SLACK_MS,
            ))),
            grace_showing: parking_lot::Mutex::new(false),
        }
    }

    /// The HUD currently shown (for `hud_action` problem commands and A timeouts).
    pub fn showing(&self) -> Option<HudShowEvent> {
        self.queue.lock().showing().cloned()
    }

    /// Builds a `hud://show` payload with the variant's auto-dismiss.
    pub fn event(
        variant: HudVariant,
        call: Option<mt_core::ipc::DetectedCall>,
        meeting: Option<mt_core::ipc::MeetingSummary>,
        problem: Option<mt_core::ipc::Problem>,
    ) -> HudShowEvent {
        HudShowEvent {
            variant,
            call,
            meeting,
            problem,
            auto_dismiss_ms: auto_dismiss_ms(variant),
            grace_ends_at: None,
            title: None,
        }
    }
}

#[cfg(feature = "desktop")]
mod desktop {
    #[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
    use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, WebviewUrl};

    use super::*;
    #[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
    use crate::consts::{HUD_HEIGHT, HUD_WIDTH};
    use crate::events::{self, WINDOW_HUD};
    use crate::platform_api::Rect;

    #[cfg(target_os = "macos")]
    tauri_nspanel::tauri_panel! {
        panel!(HudPanel {
            config: {
                can_become_key_window: false,
                can_become_main_window: false,
                is_floating_panel: true
            }
        })
    }

    /// Animates the panel's opacity with AppKit's implicit window animation (about 0.2 s).
    #[cfg(target_os = "macos")]
    fn fade_panel(panel: &objc2_app_kit::NSPanel, alpha: f64) {
        use objc2::msg_send;
        use objc2::runtime::AnyObject;
        // SAFETY: main thread; `animator` returns a proxy for the same window that accepts its setters.
        unsafe {
            let animator: *mut AnyObject = msg_send![panel, animator];
            if animator.is_null() {
                let _: () = msg_send![panel, setAlphaValue: alpha];
            } else {
                let _: () = msg_send![animator, setAlphaValue: alpha];
            }
        }
    }

    impl HudController {
        /// Creates the hidden `hud` nspanel (macOS) / a plain hidden always-on-top window elsewhere.
        pub fn create(&self, app: &AppHandle) -> crate::Result<()> {
            if app.get_webview_window(WINDOW_HUD).is_some() {
                return Ok(());
            }
            #[cfg(target_os = "macos")]
            {
                use tauri_nspanel::{CollectionBehavior, PanelBuilder, PanelLevel, StyleMask};
                PanelBuilder::<_, HudPanel>::new(app, WINDOW_HUD)
                    .url(WebviewUrl::App("hud.html".into()))
                    .level(PanelLevel::Status)
                    .style_mask(StyleMask::empty().nonactivating_panel().borderless())
                    .collection_behavior(
                        CollectionBehavior::new()
                            .can_join_all_spaces()
                            .full_screen_auxiliary()
                            .stationary()
                            .ignores_cycle(),
                    )
                    .size(tauri::Size::Logical(LogicalSize::new(
                        HUD_WIDTH, HUD_HEIGHT,
                    )))
                    .has_shadow(true)
                    .transparent(true)
                    .no_activate(true)
                    .with_window(|w| {
                        w.visible(false)
                            .content_protected(true)
                            .skip_taskbar(true)
                            .decorations(false)
                    })
                    .build()
                    .map_err(|e| crate::Error::Internal(format!("hud panel: {e}")))?;
            }
            #[cfg(not(target_os = "macos"))]
            {
                tauri::WebviewWindowBuilder::new(
                    app,
                    WINDOW_HUD,
                    WebviewUrl::App("hud.html".into()),
                )
                .title("Meetings Tracker HUD")
                .inner_size(HUD_WIDTH, HUD_HEIGHT)
                .resizable(false)
                .decorations(false)
                .always_on_top(true)
                .visible_on_all_workspaces(true)
                .skip_taskbar(true)
                .focused(false)
                .visible(false)
                .transparent(true)
                .content_protected(true)
                .build()
                .map_err(|e| crate::Error::Internal(format!("hud window: {e}")))?;
            }
            if let Some(w) = app.get_webview_window(WINDOW_HUD)
                && let Err(e) = crate::windows::apply_hud_vibrancy(&w)
            {
                tracing::debug!(error = %e, "hud: vibrancy unavailable");
            }
            // Fallback auto-dismiss timer.
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_millis(250));
                loop {
                    tick.tick().await;
                    let Some(state) = handle.try_state::<crate::state::AppState>() else {
                        continue;
                    };
                    let (was, cmds) = {
                        let mut q = state.hud.queue.lock();
                        let was = q.showing().cloned();
                        (was, q.tick(Instant::now()))
                    };
                    if !cmds.is_empty() {
                        if let Some(prev) = &was
                            && prev.variant == HudVariant::Detected
                        {
                            state.detection.prompt_timed_out();
                        }
                        state.hud.apply(&handle, cmds);
                    }
                }
            });
            tracing::info!("hud panel created");
            Ok(())
        }

        /// Requests a HUD (priority rules apply).
        pub fn show(&self, app: &AppHandle, ev: HudShowEvent) {
            let cmds = self.queue.lock().request(ev, Instant::now());
            self.apply(app, cmds);
        }

        /// Hides whatever is showing (a queued C may follow).
        pub fn hide(&self, app: &AppHandle) {
            let cmds = self.queue.lock().dismiss(Instant::now());
            self.apply(app, cmds);
            self.hide_grace(app);
        }

        /// Hides the HUD if it is one of `variants` (call ended, problem cleared…).
        pub fn hide_variants(&self, app: &AppHandle, variants: &[HudVariant]) {
            let cmds = self
                .queue
                .lock()
                .remove_where(Instant::now(), |e| variants.contains(&e.variant));
            self.apply(app, cmds);
        }

        /// Hides the HUD when it is about `call_id`.
        pub fn hide_call(&self, app: &AppHandle, call_id: &mt_core::ids::CallId) {
            let cmds = self.queue.lock().remove_where(Instant::now(), |e| {
                e.call.as_ref().is_some_and(|c| &c.call_id == call_id)
            });
            self.apply(app, cmds);
        }

        /// Hover pause / resume (`hud_action{hover|unhover}`).
        pub fn set_hover(&self, hovering: bool) {
            self.queue.lock().set_hover(hovering, Instant::now());
        }

        /// The frontend-gaps grace HUD: shown only when nothing more important is up.
        pub fn show_grace(
            &self,
            app: &AppHandle,
            meeting: Option<mt_core::ipc::MeetingSummary>,
            ends_at: chrono::DateTime<chrono::Utc>,
        ) {
            let showing = self.queue.lock().showing_variant();
            if showing.is_some_and(|v| v != HudVariant::Recording) {
                return;
            }
            if showing.is_some() {
                let cmds = self.queue.lock().dismiss(Instant::now());
                self.apply(app, cmds);
            }
            let ev = HudShowEvent {
                grace_ends_at: Some(ends_at),
                ..HudController::event(HudVariant::Grace, None, meeting, None)
            };
            events::emit_hud_show(app, &ev);
            *self.grace_showing.lock() = true;
            self.order_front(app);
        }

        /// Hides the grace HUD if it is up.
        pub fn hide_grace(&self, app: &AppHandle) {
            let was = std::mem::replace(&mut *self.grace_showing.lock(), false);
            if was && self.queue.lock().showing().is_none() {
                events::emit_hud_hide(app);
                self.order_out_later(app);
            }
        }

        fn apply(&self, app: &AppHandle, cmds: Vec<HudCommand>) {
            for cmd in cmds {
                match cmd {
                    HudCommand::Show(ev) => {
                        *self.grace_showing.lock() = false;
                        tracing::info!(variant = ?ev.variant, "hud show");
                        self.position(app, ev.call.as_ref());
                        events::emit_hud_show(app, &ev);
                        self.order_front(app);
                    }
                    HudCommand::Hide => {
                        tracing::info!("hud hide");
                        events::emit_hud_hide(app);
                        self.order_out_later(app);
                    }
                }
            }
        }

        fn order_front(&self, app: &AppHandle) {
            #[cfg(target_os = "macos")]
            {
                // AppKit: NSPanel may only be ordered from the main thread; callers run on tokio workers.
                let handle = app.clone();
                if let Err(e) = app.run_on_main_thread(move || {
                    use tauri_nspanel::ManagerExt;
                    match handle.get_webview_panel(WINDOW_HUD) {
                        Ok(panel) => {
                            // Fade the window itself: its blurred background is a native view, so a fade
                            // done by the page alone leaves an empty box popping in and out around it.
                            if !panel.is_visible() {
                                panel.set_alpha_value(0.0);
                            }
                            panel.order_front_regardless();
                            fade_panel(panel.as_panel(), 1.0);
                        }
                        Err(e) => tracing::warn!(error = ?e, "hud: panel missing"),
                    }
                }) {
                    tracing::warn!(error = %e, "hud: could not reach the main thread");
                }
            }
            #[cfg(not(target_os = "macos"))]
            if let Some(w) = app.get_webview_window(WINDOW_HUD)
                && let Err(e) = w.show()
            {
                tracing::warn!(error = %e, "hud: show failed");
            }
        }

        fn order_out_later(&self, app: &AppHandle) {
            #[cfg(target_os = "macos")]
            {
                let main = app.clone();
                let _ = app.run_on_main_thread(move || {
                    use tauri_nspanel::ManagerExt;
                    if let Ok(panel) = main.get_webview_panel(WINDOW_HUD) {
                        fade_panel(panel.as_panel(), 0.0);
                    }
                });
            }
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(HUD_ORDER_OUT_DELAY_MS)).await;
                let Some(state) = handle.try_state::<crate::state::AppState>() else {
                    return;
                };
                // Something was shown again in the meantime.
                if state.hud.queue.lock().showing().is_some() || *state.hud.grace_showing.lock() {
                    return;
                }
                #[cfg(target_os = "macos")]
                {
                    let main = handle.clone();
                    if let Err(e) = handle.run_on_main_thread(move || {
                        use tauri_nspanel::ManagerExt;
                        if let Ok(panel) = main.get_webview_panel(WINDOW_HUD) {
                            panel.hide();
                        }
                    }) {
                        tracing::debug!(error = %e, "hud: could not reach the main thread");
                    }
                }
                #[cfg(not(target_os = "macos"))]
                if let Some(w) = handle.get_webview_window(WINDOW_HUD)
                    && let Err(e) = w.hide()
                {
                    tracing::debug!(error = %e, "hud: hide failed");
                }
            });
        }

        /// 12 px below the menu bar, 12 px from the right edge of the display holding the Teams call window.
        fn position(&self, app: &AppHandle, _call: Option<&mt_core::ipc::DetectedCall>) {
            let Some(w) = app.get_webview_window(WINDOW_HUD) else {
                return;
            };
            let call_rect: Option<Rect> = app
                .try_state::<crate::state::AppState>()
                .and_then(|s| s.detection.call_window_bounds());
            let display = call_rect
                .and_then(crate::platform::displays::display_for_rect)
                .unwrap_or_else(crate::platform::displays::main_display);
            let (x, y) = hud_origin(&display, crate::platform::displays::menu_bar_height());
            if let Err(e) = w.set_position(LogicalPosition::new(x, y)) {
                tracing::debug!(error = %e, "hud: set_position failed");
            }
        }
    }
}

/// Top-left of the HUD on `display`: 12 px under the menu bar, 12 px from the right edge.
pub fn hud_origin(display: &crate::platform_api::DisplayFrame, menu_bar_height: f64) -> (f64, f64) {
    use crate::consts::{HUD_MARGIN, HUD_WIDTH};
    let f = display.frame;
    let top = if display.visible.h > 0.0 && display.visible.y > f.y {
        display.visible.y
    } else {
        f.y + menu_bar_height
    };
    (f.x + f.w - HUD_WIDTH - HUD_MARGIN, top + HUD_MARGIN)
}

impl Default for HudController {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mt_core::ipc::HudVariant as V;

    fn ev(v: HudVariant) -> HudShowEvent {
        HudController::event(v, None, None, None)
    }

    fn shown(cmds: &[HudCommand]) -> Vec<HudVariant> {
        cmds.iter()
            .filter_map(|c| match c {
                HudCommand::Show(e) => Some(e.variant),
                HudCommand::Hide => None,
            })
            .collect()
    }

    #[test]
    fn dispatch_table() {
        use HudAction as A;
        assert_eq!(
            dispatch(V::Detected, A::Primary),
            HudDispatch::StartRecording
        );
        assert_eq!(dispatch(V::Detected, A::Secondary), HudDispatch::IgnoreCall);
        assert_eq!(dispatch(V::Detected, A::Close), HudDispatch::HideAsTimeout);
        assert_eq!(
            dispatch(V::Blocked, A::Primary),
            HudDispatch::OpenPrivacyPaneScreen
        );
        assert_eq!(
            dispatch(V::Recording, A::Primary),
            HudDispatch::StopRecording
        );
        assert_eq!(dispatch(V::Saved, A::Primary), HudDispatch::ShowMainWindow);
        assert_eq!(
            dispatch(V::Problem, A::Primary),
            HudDispatch::ProblemAction(String::new())
        );
        assert_eq!(
            dispatch(V::NewCall, A::Primary),
            HudDispatch::SwitchRecording
        );
        assert_eq!(dispatch(V::NewCall, A::Secondary), HudDispatch::Hide);
        assert_eq!(dispatch(V::NewCall, A::Close), HudDispatch::Hide);
        assert_eq!(dispatch(V::Saved, A::Close), HudDispatch::Hide);
        assert_eq!(dispatch(V::Saved, A::Hover), HudDispatch::PauseTimer);
        assert_eq!(dispatch(V::Detected, A::Unhover), HudDispatch::ResumeTimer);
        assert_eq!(dispatch(V::Recording, A::Secondary), HudDispatch::None);
        assert_eq!(dispatch(V::Grace, A::Primary), HudDispatch::KeepRecording);
        assert_eq!(dispatch(V::Grace, A::Close), HudDispatch::Hide);
        assert_eq!(dispatch(V::Grace, A::Secondary), HudDispatch::None);
        assert_eq!(auto_dismiss_ms(V::Grace), None);
    }

    #[test]
    fn only_problems_that_lose_the_recording_interrupt() {
        use mt_core::ipc::ProblemCode as C;
        for c in [
            C::ScreenRevoked,
            C::MicRevoked,
            C::AudioTap,
            C::DiskLow,
            C::DiskFull,
        ] {
            assert!(problem_interrupts(c), "{c:?}");
        }
        for c in [
            C::FramesSidecar,
            C::ModelMissing,
            C::DiarizationFailed,
            C::AxAdapter,
        ] {
            assert!(!problem_interrupts(c), "{c:?}");
        }
    }

    #[test]
    fn false_starts_are_not_announced() {
        assert!(!announce_saved(1_000, false, false));
        assert!(announce_saved(60_000, false, false));
        assert!(
            !announce_saved(60_000, false, true),
            "the meeting is already on screen"
        );
        assert!(
            announce_saved(1_000, true, true),
            "a disk-full stop is always announced"
        );
    }

    #[test]
    fn auto_dismiss_values() {
        assert_eq!(auto_dismiss_ms(V::Detected), Some(20_000));
        assert_eq!(auto_dismiss_ms(V::Blocked), None);
        assert_eq!(auto_dismiss_ms(V::Recording), Some(4_000));
        assert_eq!(auto_dismiss_ms(V::Saved), Some(8_000));
        assert_eq!(auto_dismiss_ms(V::Problem), Some(15_000));
        assert_eq!(auto_dismiss_ms(V::NewCall), Some(20_000));
    }

    #[test]
    fn higher_priority_replaces_lower_is_dropped() {
        let t = Instant::now();
        let mut q = HudQueue::new();
        assert_eq!(shown(&q.request(ev(V::Recording), t)), [V::Recording]);
        assert_eq!(shown(&q.request(ev(V::Detected), t)), [V::Detected]);
        assert!(
            q.request(ev(V::Recording), t).is_empty(),
            "B under A is dropped"
        );
        assert_eq!(shown(&q.request(ev(V::Problem), t)), [V::Problem]);
        assert!(q.request(ev(V::NewCall), t).is_empty());
        assert_eq!(q.showing_variant(), Some(V::Problem));
        let cmds = q.dismiss(t);
        assert_eq!(cmds, vec![HudCommand::Hide]);
        assert_eq!(q.showing_variant(), None);
    }

    #[test]
    fn saved_is_queued_behind_d_and_e() {
        let t = Instant::now();
        let mut q = HudQueue::new();
        q.request(ev(V::Problem), t);
        assert!(q.request(ev(V::Saved), t).is_empty());
        let cmds = q.dismiss(t);
        assert_eq!(cmds[0], HudCommand::Hide);
        assert_eq!(shown(&cmds), [V::Saved]);
        // A Saved replaced by E comes back after E.
        let mut q = HudQueue::new();
        q.request(ev(V::Saved), t);
        q.request(ev(V::NewCall), t);
        assert_eq!(shown(&q.dismiss(t)), [V::Saved]);
    }

    #[test]
    fn timers_and_hover() {
        let t = Instant::now();
        let mut q = HudQueue::new();
        q.request(ev(V::Recording), t);
        assert!(q.tick(t + Duration::from_millis(3_999)).is_empty());
        assert_eq!(
            q.tick(t + Duration::from_millis(4_000)),
            vec![HudCommand::Hide]
        );

        q.request(ev(V::Detected), t);
        q.set_hover(true, t + Duration::from_secs(15));
        assert!(
            q.tick(t + Duration::from_secs(60)).is_empty(),
            "hover pauses"
        );
        q.set_hover(false, t + Duration::from_secs(60));
        assert!(q.tick(t + Duration::from_secs(64)).is_empty());
        assert_eq!(q.tick(t + Duration::from_secs(65)), vec![HudCommand::Hide]);

        // No timer for D and A′.
        q.request(ev(V::Blocked), t);
        assert!(q.tick(t + Duration::from_secs(3_600)).is_empty());
    }

    #[test]
    fn fallback_slack_delays_the_timer() {
        let t = Instant::now();
        let mut q = HudQueue::with_fallback_slack(Duration::from_secs(5));
        q.request(ev(V::Recording), t);
        assert!(q.tick(t + Duration::from_secs(8)).is_empty());
        assert_eq!(q.tick(t + Duration::from_secs(9)), vec![HudCommand::Hide]);
    }

    #[test]
    fn remove_where_hides_matching() {
        let t = Instant::now();
        let mut q = HudQueue::new();
        q.request(ev(V::Detected), t);
        assert!(q.remove_where(t, |e| e.variant == V::Problem).is_empty());
        assert_eq!(
            q.remove_where(t, |e| e.variant == V::Detected),
            vec![HudCommand::Hide]
        );
    }

    #[test]
    fn origin_is_top_right() {
        use crate::platform_api::{DisplayFrame, Rect};
        let frame = Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        };
        let d = DisplayFrame {
            id: 1,
            frame,
            visible: Rect { y: 25.0, ..frame },
            scale: 2.0,
        };
        assert_eq!(hud_origin(&d, 0.0), (1920.0 - 360.0 - 12.0, 37.0));
        let d = DisplayFrame {
            visible: frame,
            ..d
        };
        assert_eq!(hud_origin(&d, 24.0), (1548.0, 36.0));
    }
}
