//! Live feed glue (docs/LIVE-FEED.md): taps the app's own events into `mt_live::Hub`, owns the server's
//! lifetime, and shows agent cards in their own panel.
//!
//! The whole integration with the rest of the app is three lines: `install` wraps the event sink in
//! `state::bootstrap`, `events::emit_feed_segment` is called once per finished segment, and `shutdown` runs at
//! exit. Everything else lives here and in `commands::live`.

use std::sync::Arc;

use mt_live::Hub;

use crate::events::{EmitTarget, EventSink, WINDOW_FEED};

/// Label of the agent-cards panel.
pub const WINDOW_CARDS: &str = "cards";
/// To every window: a card was posted or replaced (payload: the card).
pub const EVENT_AGENT_CARD: &str = "agent://card";
/// To every window: a card went away (payload: `{id, by}`).
pub const EVENT_AGENT_CARD_DISMISSED: &str = "agent://card_dismissed";
/// To every window: live feed settings or status changed (payload: `LiveFeedInfo`).
pub const EVENT_LIVE_CHANGED: &str = "live://changed";
pub const CARDS_WIDTH: f64 = 360.0;
/// Gap between the HUD's slot and the first card.
pub const CARDS_GAP: f64 = 8.0;
/// Tallest the card stack may grow.
pub const CARDS_MAX_HEIGHT: f64 = 560.0;

/// An [`EventSink`] that also feeds the hub. Events addressed to [`WINDOW_FEED`] exist only for the hub and are
/// not forwarded to any window.
pub struct FeedSink {
    inner: Arc<dyn EventSink>,
    hub: Arc<Hub>,
}

impl FeedSink {
    pub fn new(inner: Arc<dyn EventSink>, hub: Arc<Hub>) -> Self {
        Self { inner, hub }
    }
}

impl EventSink for FeedSink {
    fn emit_value(&self, target: EmitTarget, event: &'static str, payload: serde_json::Value) {
        // The hub drops everything itself while the feed is off; this is a map lookup and a mutex.
        self.hub.ingest(event, &payload);
        if target != EmitTarget::Window(WINDOW_FEED) {
            self.inner.emit_value(target, event, payload);
        }
    }
}

/// `<support>/live`.
pub fn live_dir(paths: &mt_core::paths::AppPaths) -> std::path::PathBuf {
    paths.support_dir.join("live").into_std_path_buf()
}

/// Top-left of the card stack: the HUD's column, just under the HUD's slot so the two never overlap.
pub fn cards_origin(
    display: &crate::platform_api::DisplayFrame,
    menu_bar_height: f64,
) -> (f64, f64) {
    let (x, y) = crate::hud::hud_origin(display, menu_bar_height);
    (x, y + crate::consts::HUD_HEIGHT + CARDS_GAP)
}

/// What Settings shows: the saved settings, what is running, and whether a meeting is live.
#[derive(Clone, Debug, serde::Serialize)]
pub struct LiveFeedInfo {
    pub config: mt_live::LiveConfig,
    pub status: mt_live::LiveStatus,
    pub meeting_live: bool,
}

impl LiveFeedInfo {
    pub fn of(feed: &mt_live::LiveFeed) -> Self {
        Self {
            config: feed.config(),
            status: feed.status(),
            meeting_live: feed.hub().meeting_live(),
        }
    }
}

#[cfg(feature = "desktop")]
pub use desktop::*;

#[cfg(feature = "desktop")]
mod desktop {
    use mt_live::{LiveFeed, Subscriber, kinds};
    use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, WebviewUrl};

    use super::*;

    #[cfg(target_os = "macos")]
    tauri_nspanel::tauri_panel! {
        panel!(CardsPanel {
            config: {
                can_become_key_window: false,
                can_become_main_window: false,
                is_floating_panel: true
            }
        })
    }

    /// Creates the feed, registers it as Tauri state, starts whatever the saved settings ask for, and returns
    /// the event sink the rest of the app should use. Never fails: with no usable support folder the feed simply
    /// stays off and the app's own events flow as before.
    pub fn install(app: &AppHandle) -> Arc<dyn EventSink> {
        let plain: Arc<dyn EventSink> = Arc::new(app.clone());
        let dir = match mt_core::paths::AppPaths::discover() {
            Ok(p) => live_dir(&p),
            Err(e) => {
                tracing::warn!(error = %e, "live feed: no support folder; feed unavailable");
                return plain;
            }
        };
        let feed = LiveFeed::new(dir);
        app.manage(feed.clone());

        let (handle, f) = (app.clone(), feed.clone());
        tauri::async_runtime::spawn(async move {
            let status = f.start().await;
            if let Some(e) = &status.error {
                tracing::warn!(error = %e, "live feed: not running");
            }
            bridge_cards(handle, f).await;
        });
        Arc::new(FeedSink::new(plain, feed.hub().clone()))
    }

    /// Stops the server and removes `endpoint.json` so clients see "not running" rather than a dead port.
    pub fn shutdown(app: &AppHandle) {
        if let Some(feed) = app.try_state::<Arc<LiveFeed>>() {
            let feed = feed.inner().clone();
            tauri::async_runtime::block_on(async move { feed.shutdown().await });
        }
    }

    /// Tells every window that settings or status changed.
    pub fn emit_changed(app: &AppHandle, feed: &LiveFeed) {
        if let Err(e) = app.emit(EVENT_LIVE_CHANGED, LiveFeedInfo::of(feed)) {
            tracing::debug!(error = %e, "live feed: emit failed");
        }
    }

    /// Forwards card events from the hub to the windows and brings the panel up when a card arrives.
    async fn bridge_cards(app: AppHandle, feed: Arc<LiveFeed>) {
        let mut sub = Subscriber::new(feed.hub(), None, false);
        loop {
            let e = sub.next().await;
            match e.kind.as_str() {
                kinds::CARD => {
                    ensure_panel(&app, feed.config().hide_cards_from_capture);
                    let _ = app.emit(EVENT_AGENT_CARD, &e.data);
                }
                kinds::CARD_DISMISSED => {
                    let _ = app.emit(EVENT_AGENT_CARD_DISMISSED, &e.data);
                }
                _ => {}
            }
        }
    }

    /// Creates the hidden cards panel on first use. The page sizes and shows it through
    /// `set_cards_panel_height` once it has laid the cards out.
    fn ensure_panel(app: &AppHandle, protect: bool) {
        if app.get_webview_window(WINDOW_CARDS).is_some() {
            return;
        }
        let handle = app.clone();
        // Windows are created on the main thread.
        let r = app.run_on_main_thread(move || {
            if let Err(e) = create_panel(&handle, protect) {
                tracing::warn!(error = %e, "cards panel could not be created");
            }
        });
        if let Err(e) = r {
            tracing::warn!(error = %e, "cards: could not reach the main thread");
        }
    }

    fn create_panel(app: &AppHandle, protect: bool) -> crate::Result<()> {
        if app.get_webview_window(WINDOW_CARDS).is_some() {
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        {
            use tauri_nspanel::{CollectionBehavior, PanelBuilder, PanelLevel, StyleMask};
            PanelBuilder::<_, CardsPanel>::new(app, WINDOW_CARDS)
                .url(WebviewUrl::App("cards.html".into()))
                .level(PanelLevel::Status)
                .style_mask(StyleMask::empty().nonactivating_panel().borderless())
                .collection_behavior(
                    CollectionBehavior::new()
                        .can_join_all_spaces()
                        .full_screen_auxiliary()
                        .stationary()
                        .ignores_cycle(),
                )
                .size(tauri::Size::Logical(LogicalSize::new(CARDS_WIDTH, 1.0)))
                .has_shadow(false)
                .transparent(true)
                .no_activate(true)
                .with_window(move |w| {
                    w.visible(false)
                        .content_protected(protect)
                        .skip_taskbar(true)
                        .decorations(false)
                })
                .build()
                .map_err(|e| crate::Error::Internal(format!("cards panel: {e}")))?;
        }
        #[cfg(not(target_os = "macos"))]
        {
            tauri::WebviewWindowBuilder::new(
                app,
                WINDOW_CARDS,
                WebviewUrl::App("cards.html".into()),
            )
            .title("Meetings Tracker cards")
            .inner_size(CARDS_WIDTH, 1.0)
            .resizable(false)
            .decorations(false)
            .always_on_top(true)
            .visible_on_all_workspaces(true)
            .skip_taskbar(true)
            .focused(false)
            .visible(false)
            .transparent(true)
            .content_protected(protect)
            .build()
            .map_err(|e| crate::Error::Internal(format!("cards window: {e}")))?;
        }
        tracing::info!(protect, "cards panel created");
        Ok(())
    }

    /// Applies the "keep cards out of screen sharing" setting to a panel that already exists.
    pub fn set_capture_protection(app: &AppHandle, protect: bool) {
        if let Some(w) = app.get_webview_window(WINDOW_CARDS)
            && let Err(e) = w.set_content_protected(protect)
        {
            tracing::warn!(error = %e, "cards: content protection could not be changed");
        }
    }

    /// Sizes the panel to its content and shows it; a height of zero hides it. Called by the cards page.
    pub fn layout_panel(app: &AppHandle, height: f64) {
        let Some(w) = app.get_webview_window(WINDOW_CARDS) else {
            return;
        };
        let visible = height >= 1.0;
        if visible {
            let h = height.min(CARDS_MAX_HEIGHT);
            if let Err(e) = w.set_size(LogicalSize::new(CARDS_WIDTH, h)) {
                tracing::debug!(error = %e, "cards: set_size failed");
            }
            let call_rect = app
                .try_state::<crate::state::AppState>()
                .and_then(|s| s.detection.call_window_bounds());
            let display = call_rect
                .and_then(crate::platform::displays::display_for_rect)
                .unwrap_or_else(crate::platform::displays::main_display);
            let (x, y) = cards_origin(&display, crate::platform::displays::menu_bar_height());
            if let Err(e) = w.set_position(LogicalPosition::new(x, y)) {
                tracing::debug!(error = %e, "cards: set_position failed");
            }
        }
        #[cfg(target_os = "macos")]
        {
            // AppKit: a panel may only be ordered from the main thread.
            let handle = app.clone();
            let r = app.run_on_main_thread(move || {
                use tauri_nspanel::ManagerExt;
                if let Ok(panel) = handle.get_webview_panel(WINDOW_CARDS) {
                    if visible {
                        panel.order_front_regardless();
                    } else {
                        panel.hide();
                    }
                }
            });
            if let Err(e) = r {
                tracing::debug!(error = %e, "cards: could not reach the main thread");
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let r = if visible { w.show() } else { w.hide() };
            if let Err(e) = r {
                tracing::debug!(error = %e, "cards: show/hide failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{self, CollectingSink};
    use mt_core::ids::{MeetingId, SegmentId, SpeakerKey};
    use mt_core::ipc::{self, Source, SpeakerSource};
    use mt_core::store::transcript::TranscriptLine;
    use mt_live::hub::app_events;

    /// The hub matches the app's event names as plain strings; this pins them to the real constants.
    #[test]
    fn hub_event_names_match_the_ipc_contract() {
        assert_eq!(app_events::CALL_DETECTED, ipc::EVENT_CALL_DETECTED);
        assert_eq!(app_events::RECORDING_STARTED, ipc::EVENT_RECORDING_STARTED);
        assert_eq!(app_events::RECORDING_GRACE, ipc::EVENT_RECORDING_GRACE);
        assert_eq!(
            app_events::RECORDING_GRACE_CANCELLED,
            ipc::EVENT_RECORDING_GRACE_CANCELLED
        );
        assert_eq!(app_events::RECORDING_RESUMED, ipc::EVENT_RECORDING_RESUMED);
        assert_eq!(
            app_events::RECORDING_FINISHED,
            ipc::EVENT_RECORDING_FINISHED
        );
        assert_eq!(
            app_events::TRANSCRIPT_PARTIAL,
            ipc::EVENT_TRANSCRIPT_PARTIAL
        );
        assert_eq!(
            app_events::TRANSCRIPT_SEGMENT,
            ipc::EVENT_TRANSCRIPT_SEGMENT
        );
        assert_eq!(app_events::FRAMES_KEPT, ipc::EVENT_FRAMES_KEPT);
        assert_eq!(app_events::SPEAKER_ACTIVE, ipc::EVENT_SPEAKER_ACTIVE);
        assert_eq!(
            app_events::MEETING_SPEAKERS_UPDATED,
            ipc::EVENT_MEETING_SPEAKERS_UPDATED
        );
        assert_eq!(app_events::MEETING_READY, ipc::EVENT_MEETING_READY);
        assert_eq!(app_events::MEETING_UPDATED, ipc::EVENT_MEETING_UPDATED);
        assert_eq!(app_events::FEED_SEGMENT, events::EVENT_FEED_SEGMENT);
    }

    fn line(n: u32, name: Option<&str>, text: &str) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(Source::System, n),
            offset_ms: u64::from(n) * 1000,
            duration_ms: 800,
            source: Source::System,
            speaker_key: SpeakerKey::numbered(1),
            speaker: name.map(str::to_owned),
            speaker_source: SpeakerSource::Ax,
            text: text.to_owned(),
            words: Vec::new(),
            engine: "test".into(),
            truncated: false,
            asr_text: None,
        }
    }

    /// The real payload types, through the real emit helpers, come out of the hub as feed events, and the
    /// windows still get exactly what they got before.
    #[test]
    fn app_events_reach_the_hub_and_the_windows() {
        let windows = Arc::new(CollectingSink::default());
        let hub = Hub::new();
        hub.set_options(true, true, true);
        let sink = FeedSink::new(windows.clone(), hub.clone());
        let id = MeetingId::new("2026-12-03T10:00:00Z".parse().unwrap());

        events::emit_recording_started(
            &sink,
            &ipc::RecordingStartedEvent {
                meeting_id: id.clone(),
                started_at: "2026-12-03T10:00:00Z".parse().unwrap(),
                app: ipc::App::Teams,
                call_id: None,
                streams: ipc::Streams::default(),
            },
        );
        let l = line(1, Some("Priya Raman"), "Can we ship on Friday?");
        events::emit_feed_segment(&sink, &id, &l);
        events::emit_transcript_segment(
            &sink,
            &ipc::TranscriptSegmentEvent {
                meeting_id: id.clone(),
                segment: l.to_ipc(),
            },
        );
        events::emit_transcript_partial(
            &sink,
            &ipc::TranscriptPartialEvent {
                meeting_id: id.clone(),
                partial: ipc::Partial {
                    source: Source::System,
                    speaker_key: SpeakerKey::unresolved(),
                    text: "and".into(),
                },
            },
        );
        events::emit_recording_finished(
            &sink,
            &ipc::RecordingFinishedEvent {
                meeting_id: id.clone(),
                ended_at: "2026-12-03T10:30:00Z".parse().unwrap(),
                duration_ms: 1_800_000,
            },
        );

        assert_eq!(
            windows.names(),
            [
                ipc::EVENT_RECORDING_STARTED,
                ipc::EVENT_TRANSCRIPT_SEGMENT,
                ipc::EVENT_TRANSCRIPT_PARTIAL,
                ipc::EVENT_RECORDING_FINISHED
            ],
            "the feed-only event never reaches a window"
        );
        let page = hub.since(0, 10, None);
        let kinds: Vec<_> = page.events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["meeting_started", "segment", "meeting_ended"]);
        let seg = &page.events[1];
        assert_eq!(seg.meeting_id.as_deref(), Some(id.as_str()));
        assert_eq!(seg.data["speaker"], "Priya Raman");
        assert_eq!(seg.data["speaker_source"], "ax");
        assert_eq!(seg.data["source"], "system");
        assert_eq!(seg.data["text"], "Can we ship on Friday?");
        assert_eq!(seg.data["started_at"], "2026-12-03T10:00:01Z");
        assert_eq!(page.events[0].data["app"], "teams");
        assert_eq!(page.events[2].data["duration_ms"], 1_800_000);
    }

    #[test]
    fn a_feed_that_is_off_changes_nothing() {
        let windows = Arc::new(CollectingSink::default());
        let hub = Hub::new();
        let sink = FeedSink::new(windows.clone(), hub.clone());
        let id = MeetingId::new("2026-12-03T10:00:00Z".parse().unwrap());
        events::emit_feed_segment(&sink, &id, &line(1, None, "private"));
        events::emit_meeting_deleted(&sink, &ipc::MeetingDeletedEvent { meeting_id: id });
        assert_eq!(windows.names(), [ipc::EVENT_MEETING_DELETED]);
        assert_eq!(hub.latest(), 0);
    }

    #[test]
    fn cards_sit_under_the_hud() {
        use crate::platform_api::{DisplayFrame, Rect};
        let d = DisplayFrame {
            frame: Rect {
                x: 0.0,
                y: 0.0,
                w: 1440.0,
                h: 900.0,
            },
            visible: Rect {
                x: 0.0,
                y: 25.0,
                w: 1440.0,
                h: 875.0,
            },
            ..DisplayFrame::default()
        };
        let (hx, hy) = crate::hud::hud_origin(&d, 25.0);
        let (cx, cy) = cards_origin(&d, 25.0);
        assert_eq!(cx, hx);
        assert_eq!(cy, hy + crate::consts::HUD_HEIGHT + CARDS_GAP);
    }
}
