//! `TrayController`: icon states, menu rebuild, 1 s timer (BACKEND-SPEC 1.5.5, UI-SPEC 2.8).
//!
//! The menu content is a pure function of a [`TrayContext`] ([`menu_model`]), so the status block, the item ids and
//! the timer title are unit-tested without the Tauri runtime. The desktop half builds the native `Menu` from the
//! model, swaps it on change and runs the 1 s title timer.

use mt_core::ids::MeetingId;
use mt_core::ipc::{ProblemCode, RecordingStateKind};

/// The five static glyph states (UI-SPEC 2.8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayIconState {
    Idle,
    Detected,
    Recording,
    Processing,
    Problem,
}

impl TrayIconState {
    /// File stem of the pre-rendered glyph under `icons/tray/`.
    pub fn file_stem(self) -> &'static str {
        match self {
            TrayIconState::Idle => "idle",
            TrayIconState::Detected => "detected",
            TrayIconState::Recording => "recording",
            TrayIconState::Processing => "processing",
            TrayIconState::Problem => "problem",
        }
    }

    /// The plain glyph is a template image; the dotted ones keep their colour.
    pub fn is_template(self) -> bool {
        self == TrayIconState::Idle
    }
}

/// Menu item ids.
pub const ITEM_PRIMARY: &str = "primary";
pub const ITEM_SECONDARY: &str = "secondary";
pub const ITEM_OPEN: &str = "open";
pub const ITEM_SETTINGS: &str = "settings";
pub const ITEM_QUIT: &str = "quit";
pub const ITEM_LIVE: &str = "live";
pub const RECENT_PREFIX: &str = "recent_";
pub const STATUS_PREFIX: &str = "status_";
/// Max characters of a status-block transcript line (UI-SPEC 2.8).
pub const STATUS_LINE_CHARS: usize = 40;
/// Recent meetings listed in the menu.
pub const RECENT_COUNT: usize = 5;

/// A menu click this soon after recording started was aimed at the item the menu showed before ("Record Now").
pub const START_RACE_WINDOW_MS: i64 = 2_000;

/// Whether a click on the primary item arrived within [`START_RACE_WINDOW_MS`] of the recording starting.
pub fn click_raced_recording_start(
    started_at: Option<chrono::DateTime<chrono::Utc>>,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    started_at.is_some_and(|t| {
        let ms = (now - t).num_milliseconds();
        (0..START_RACE_WINDOW_MS).contains(&ms)
    })
}

/// `mm:ss` (or `h:mm:ss`) title while recording.
pub fn format_title(elapsed_ms: u64) -> String {
    mt_core::time::format_mm_ss(elapsed_ms)
}

/// Glyph for the current app state: a raised problem wins, then recording, processing, a detected call.
pub fn icon_state(
    recording: RecordingStateKind,
    call_detected: bool,
    problem: Option<ProblemCode>,
) -> TrayIconState {
    // A diarization failure is a post-meeting banner, not a menu bar alarm.
    let alarming = problem.is_some_and(|c| c != ProblemCode::DiarizationFailed);
    if alarming {
        return TrayIconState::Problem;
    }
    match recording {
        RecordingStateKind::Recording | RecordingStateKind::Grace => TrayIconState::Recording,
        RecordingStateKind::Processing => TrayIconState::Processing,
        RecordingStateKind::Detected => TrayIconState::Detected,
        RecordingStateKind::Idle if call_detected => TrayIconState::Detected,
        RecordingStateKind::Idle => TrayIconState::Idle,
    }
}

/// What the status block shows.
#[derive(Clone, Debug, PartialEq)]
pub enum TrayStatus {
    /// Nothing happening.
    Idle,
    /// A Teams call is in progress and not recorded.
    Detected {
        /// Meeting title when known.
        title: Option<String>,
        /// Since detection.
        since_ms: u64,
    },
    /// Recording (possibly in its stop grace).
    Recording {
        /// "Teams" / "Manual".
        app_label: &'static str,
        /// Since `started_at`.
        elapsed_ms: u64,
        /// Remaining stop grace.
        grace_left_ms: Option<u64>,
        /// Last finalised lines `(speaker, text)`, oldest first.
        last_lines: Vec<(String, String)>,
        /// AX active speaker, `None` when nobody.
        speaking: Option<String>,
        /// AX names stream available.
        names_available: bool,
        /// `(frames, ms since the last one)`; `None` when snapshots are off.
        snapshots: Option<(u32, Option<u64>)>,
    },
    /// Post-processing a finished meeting.
    Processing {
        /// Meeting duration.
        duration_ms: u64,
        /// Current stage.
        stage: mt_core::ipc::ProcessingStage,
    },
    /// A problem needs the user.
    Problem {
        /// Problem title.
        title: String,
        /// Problem body.
        body: String,
        /// Action label, if any.
        action: Option<String>,
    },
}

/// Inputs of [`menu_model`].
#[derive(Clone, Debug, PartialEq)]
pub struct TrayContext {
    /// Status block.
    pub status: TrayStatus,
    /// Accelerator label of the record shortcut ("⌃⌥⌘R").
    pub shortcut_label: String,
    /// `(id, title, when)` of the last meetings.
    pub recent: Vec<(MeetingId, String, String)>,
}

/// One native menu row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    /// A clickable or disabled item.
    Item {
        /// Item id (see the `ITEM_*` constants).
        id: String,
        /// Label.
        text: String,
        /// Clickable.
        enabled: bool,
    },
    /// Hairline.
    Separator,
}

/// How to get the native menu from showing `old` to showing `new`.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuUpdate {
    /// Nothing changed.
    None,
    /// Same items in the same order: change these in place, `(index, text, enabled)`.
    Patch(Vec<(usize, String, bool)>),
    /// Items were added, removed or reordered: build a new menu.
    Rebuild,
}

/// While recording, the timer, the last transcript lines and the snapshot count change every second. Replacing the
/// whole menu for that closes or redraws a menu the user has open (the "glitching" dropdown); changing the text
/// of the existing items does not. Only a different set of items needs a new menu.
pub fn menu_update(old: Option<&[MenuEntry]>, new: &[MenuEntry]) -> MenuUpdate {
    let Some(old) = old else {
        return MenuUpdate::Rebuild;
    };
    if old.len() != new.len() {
        return MenuUpdate::Rebuild;
    }
    let mut patch = Vec::new();
    for (i, (a, b)) in old.iter().zip(new).enumerate() {
        match (a, b) {
            (MenuEntry::Separator, MenuEntry::Separator) => {}
            (
                MenuEntry::Item {
                    id: ia,
                    text: ta,
                    enabled: ea,
                },
                MenuEntry::Item {
                    id: ib,
                    text: tb,
                    enabled: eb,
                },
            ) if ia == ib => {
                if ta != tb || ea != eb {
                    patch.push((i, tb.clone(), *eb));
                }
            }
            _ => return MenuUpdate::Rebuild,
        }
    }
    if patch.is_empty() {
        MenuUpdate::None
    } else {
        MenuUpdate::Patch(patch)
    }
}

/// The label the native item shows: "Label    ⌃⌥⌘R" when the model text carries an accelerator after a tab.
pub fn native_label(text: &str) -> String {
    match text.split_once('\t') {
        Some((label, accel)) => format!("{label}    {accel}"),
        None => text.to_owned(),
    }
}

fn item(id: impl Into<String>, text: impl Into<String>, enabled: bool) -> MenuEntry {
    MenuEntry::Item {
        id: id.into(),
        text: text.into(),
        enabled,
    }
}

/// Truncates to `max` characters with an ellipsis.
pub fn truncate_chars(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// `m:ss` without zero-padded minutes ("0:12"), `h:mm:ss` from an hour.
fn short_clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn minutes(ms: u64) -> String {
    let m = ms / 60_000;
    if m < 1 {
        "less than a minute".to_owned()
    } else if m == 1 {
        "1 min".to_owned()
    } else {
        format!("{m} min")
    }
}

/// The full menu for a context (UI-SPEC 2.8 layout). Status rows are disabled `status_1..status_5`.
pub fn menu_model(ctx: &TrayContext) -> Vec<MenuEntry> {
    let mut status: Vec<String> = Vec::new();
    let mut actions: Vec<MenuEntry> = Vec::new();
    let rec = format!("Record Now\t{}", ctx.shortcut_label);
    match &ctx.status {
        TrayStatus::Idle => {
            status.push("Not recording".into());
            status.push("Watching for Teams calls".into());
            actions.push(item(ITEM_PRIMARY, rec, true));
        }
        TrayStatus::Detected { title, since_ms } => {
            status.push("Teams call in progress".into());
            status.push(match title {
                Some(t) => format!(
                    "“{}” · started {} ago",
                    truncate_chars(t, 32),
                    minutes(*since_ms)
                ),
                None => format!("Started {} ago", minutes(*since_ms)),
            });
            actions.push(item(
                ITEM_PRIMARY,
                format!("Record Teams Call\t{}", ctx.shortcut_label),
                true,
            ));
            actions.push(item(ITEM_SECONDARY, "Not for This Call", true));
        }
        TrayStatus::Recording {
            app_label,
            elapsed_ms,
            grace_left_ms,
            last_lines,
            speaking,
            names_available,
            snapshots,
        } => {
            status.push(match grace_left_ms {
                Some(left) => format!("Call ended · stopping in {} s", left.div_ceil(1000)),
                None => format!("Recording · {app_label} · {}", format_title(*elapsed_ms)),
            });
            for (who, text) in last_lines.iter().rev().take(2).rev() {
                status.push(format!(
                    "{}   {}",
                    truncate_chars(who, 12),
                    truncate_chars(text, STATUS_LINE_CHARS)
                ));
            }
            status.push(if !names_available {
                "Speaker names off".into()
            } else {
                match speaking {
                    Some(n) => format!("▸ {} is speaking", truncate_chars(n, 24)),
                    None => "Nobody is speaking".into(),
                }
            });
            status.push(match snapshots {
                Some((0, _)) | None => "No screen shared".into(),
                Some((n, Some(ago))) => format!(
                    "{n} snapshot{} · last {} ago",
                    if *n == 1 { "" } else { "s" },
                    short_clock(*ago)
                ),
                Some((n, None)) => format!("{n} snapshot{}", if *n == 1 { "" } else { "s" }),
            });
            if grace_left_ms.is_some() {
                actions.push(item(ITEM_PRIMARY, "Keep Recording", true));
                actions.push(item(
                    ITEM_SECONDARY,
                    format!("Stop Recording\t{}", ctx.shortcut_label),
                    true,
                ));
            } else {
                actions.push(item(
                    ITEM_PRIMARY,
                    format!("Stop Recording\t{}", ctx.shortcut_label),
                    true,
                ));
            }
            actions.push(item(ITEM_LIVE, "Open Live Transcript", true));
        }
        TrayStatus::Processing { duration_ms, stage } => {
            status.push(format!("Finishing up · {}", minutes(*duration_ms)));
            status.push(
                match stage {
                    mt_core::ipc::ProcessingStage::Transcribing => "Transcribing again…",
                    mt_core::ipc::ProcessingStage::Finalising => "Saving transcript…",
                    mt_core::ipc::ProcessingStage::Diarizing => "Separating speakers…",
                    mt_core::ipc::ProcessingStage::Indexing => "Indexing…",
                }
                .into(),
            );
            actions.push(item(ITEM_PRIMARY, "Open Meeting", true));
        }
        TrayStatus::Problem {
            title,
            body,
            action,
        } => {
            status.push(title.clone());
            status.push(body.clone());
            if let Some(a) = action {
                actions.push(item(ITEM_PRIMARY, a.clone(), true));
            }
        }
    }
    let mut out: Vec<MenuEntry> = status
        .into_iter()
        .take(5)
        .enumerate()
        .map(|(i, s)| item(format!("{STATUS_PREFIX}{}", i + 1), s, false))
        .collect();
    out.push(MenuEntry::Separator);
    out.extend(actions);
    if !ctx.recent.is_empty() {
        out.push(MenuEntry::Separator);
        out.push(item("recent_header", "Recent", false));
        for (id, title, when) in ctx.recent.iter().take(RECENT_COUNT) {
            out.push(item(
                format!("{RECENT_PREFIX}{id}"),
                format!("   {}\t{when}", truncate_chars(title, 32)),
                true,
            ));
        }
    }
    out.push(MenuEntry::Separator);
    out.push(item(ITEM_OPEN, "Open Meetings Tracker\t⌃⌥⌘M", true));
    out.push(item(ITEM_SETTINGS, "Settings…\t⌘,", true));
    out.push(item(ITEM_QUIT, "Quit Meetings Tracker\t⌘Q", true));
    out
}

/// Turns a Tauri accelerator ("Control+Alt+Super+R") into the macOS glyph label ("⌃⌥⌘R").
pub fn shortcut_label(accel: &str) -> String {
    let mut mods = String::new();
    let mut key = String::new();
    for part in accel.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "control" | "ctrl" => mods.push('⌃'),
            "alt" | "option" => mods.push('⌥'),
            "shift" => mods.push('⇧'),
            "super" | "cmd" | "command" | "meta" | "commandorcontrol" | "cmdorctrl" => {
                mods.push('⌘')
            }
            _ => key = part.to_ascii_uppercase(),
        }
    }
    // macOS order: ⌃⌥⇧⌘.
    let order = ['⌃', '⌥', '⇧', '⌘'];
    let mut sorted: String = order.iter().filter(|c| mods.contains(**c)).collect();
    sorted.push_str(&key);
    sorted
}

/// Native tray: icon, title timer and menu.
pub struct TrayController {
    state: parking_lot::Mutex<TrayIconState>,
    #[cfg(feature = "desktop")]
    last_menu: parking_lot::Mutex<Option<Vec<MenuEntry>>>,
    /// Native items of the menu currently installed, parallel to `last_menu`.
    #[cfg(feature = "desktop")]
    menu_items: parking_lot::Mutex<Vec<Option<tauri::menu::MenuItem<tauri::Wry>>>>,
    #[cfg(feature = "desktop")]
    last_title: parking_lot::Mutex<Option<String>>,
}

impl TrayController {
    /// A controller whose tray is not created yet.
    pub fn new() -> Self {
        Self {
            state: parking_lot::Mutex::new(TrayIconState::Idle),
            #[cfg(feature = "desktop")]
            last_menu: parking_lot::Mutex::new(None),
            #[cfg(feature = "desktop")]
            menu_items: parking_lot::Mutex::new(Vec::new()),
            #[cfg(feature = "desktop")]
            last_title: parking_lot::Mutex::new(None),
        }
    }

    /// The current glyph state.
    pub fn state(&self) -> TrayIconState {
        *self.state.lock()
    }
}

#[cfg(feature = "desktop")]
mod desktop {
    use std::time::Duration;

    use tauri::image::Image;
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::TrayIconBuilder;
    use tauri::{AppHandle, Manager};

    use super::*;
    use crate::state::AppState;

    pub(super) const TRAY_ID: &str = "main";

    fn icon_for(app: &AppHandle, state: TrayIconState) -> Option<Image<'static>> {
        let rel = format!("icons/tray/{}@2x.png", state.file_stem());
        let candidates = [
            app.path().resource_dir().ok().map(|d| d.join(&rel)),
            Some(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(&rel)),
        ];
        for path in candidates.into_iter().flatten() {
            if path.is_file() {
                match Image::from_path(&path) {
                    Ok(img) => return Some(img),
                    Err(e) => {
                        tracing::warn!(path = %path.display(), error = %e, "tray: glyph unreadable")
                    }
                }
            }
        }
        app.default_window_icon().map(|i| i.clone().to_owned())
    }

    /// The menu plus a handle per model entry (`None` for separators), so items can be changed in place later.
    type BuiltMenu = (Menu<tauri::Wry>, Vec<Option<MenuItem<tauri::Wry>>>);

    fn build_menu(app: &AppHandle, model: &[MenuEntry]) -> tauri::Result<BuiltMenu> {
        let menu = Menu::new(app)?;
        let mut handles = Vec::with_capacity(model.len());
        for entry in model {
            match entry {
                MenuEntry::Separator => {
                    menu.append(&PredefinedMenuItem::separator(app)?)?;
                    handles.push(None);
                }
                MenuEntry::Item { id, text, enabled } => {
                    // The accelerator is shown as part of the label; global shortcuts are registered separately.
                    let native = MenuItem::with_id(
                        app,
                        id.as_str(),
                        native_label(text),
                        *enabled,
                        None::<&str>,
                    )?;
                    menu.append(&native)?;
                    handles.push(Some(native));
                }
            }
        }
        Ok((menu, handles))
    }

    /// The menu bar timer changes every second. With the default font a "1" is narrower than a "0", so the
    /// item changes width, its neighbours shift and an open menu moves with it. Fixed-width digits stop that.
    fn steady_title_digits(app: &AppHandle) {
        #[cfg(target_os = "macos")]
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            let done = tray.with_inner_tray_icon(|inner| {
                use objc2::runtime::AnyObject;
                use objc2::{class, msg_send};
                let Some(item) = inner.ns_status_item() else {
                    return;
                };
                // SAFETY: runs on the main thread (with_inner_tray_icon); plain AppKit getters and setters
                // on objects kept alive by the status item.
                unsafe {
                    let button: *mut AnyObject = msg_send![&*item, button];
                    if button.is_null() {
                        return;
                    }
                    let current: *mut AnyObject = msg_send![button, font];
                    let size: f64 = if current.is_null() {
                        0.0
                    } else {
                        msg_send![current, pointSize]
                    };
                    // NSFontWeightRegular is 0.
                    let font: *mut AnyObject = msg_send![
                        class!(NSFont),
                        monospacedDigitSystemFontOfSize: size,
                        weight: 0.0f64
                    ];
                    if !font.is_null() {
                        let _: () = msg_send![button, setFont: font];
                    }
                }
            });
            if let Err(e) = done {
                tracing::debug!(error = %e, "tray: could not set the title font");
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = app;
    }

    impl TrayController {
        /// Creates the tray icon (Idle glyph), its menu and the 1 s title/menu refresh task.
        pub fn create(&self, app: &AppHandle) -> crate::Result<()> {
            let mut builder = TrayIconBuilder::with_id(TRAY_ID)
                .tooltip("Meetings Tracker")
                .show_menu_on_left_click(true)
                .on_menu_event(|app, ev| on_menu_event(app, ev.id().as_ref()));
            if let Some(icon) = icon_for(app, TrayIconState::Idle) {
                builder = builder
                    .icon(icon)
                    .icon_as_template(TrayIconState::Idle.is_template());
            }
            let model = menu_model(&TrayContext {
                status: TrayStatus::Idle,
                shortcut_label: shortcut_label(mt_core::settings::DEFAULT_RECORD_SHORTCUT),
                recent: Vec::new(),
            });
            let (menu, handles) =
                build_menu(app, &model).map_err(|e| crate::Error::Internal(e.to_string()))?;
            *self.menu_items.lock() = handles;
            builder
                .menu(&menu)
                .build(app)
                .map_err(|e| crate::Error::Internal(format!("tray: {e}")))?;
            *self.last_menu.lock() = Some(model);
            steady_title_digits(app);
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let mut tick =
                    tokio::time::interval(Duration::from_millis(crate::consts::TRAY_TIMER_MS));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    if let Some(state) = handle.try_state::<AppState>() {
                        state.tray.refresh(&handle);
                    }
                }
            });
            tracing::info!("tray created");
            Ok(())
        }

        /// Swaps the glyph (no-op when unchanged).
        pub fn set_state(&self, app: &AppHandle, state: TrayIconState) {
            {
                let mut cur = self.state.lock();
                if *cur == state {
                    return;
                }
                *cur = state;
            }
            let Some(tray) = app.tray_by_id(TRAY_ID) else {
                return;
            };
            if let Some(icon) = icon_for(app, state) {
                if let Err(e) = tray.set_icon(Some(icon)) {
                    tracing::warn!(error = %e, "tray: set_icon failed");
                }
                if let Err(e) = tray.set_icon_as_template(state.is_template()) {
                    tracing::debug!(error = %e, "tray: set_icon_as_template failed");
                }
            }
            tracing::debug!(?state, "tray glyph");
        }

        /// Recomputes glyph, title and menu from the app state (1 s timer and on every state change).
        pub fn refresh(&self, app: &AppHandle) {
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let snap = state.recording.snapshot();
            let problem = state.problems.lock().current().cloned();
            let detected = state.detection.current_call();
            self.set_state(
                app,
                icon_state(
                    snap.state,
                    detected.is_some(),
                    problem.as_ref().map(|p| p.code),
                ),
            );
            let settings = state.settings.read().clone();
            let title = match (snap.state, snap.started_at) {
                (RecordingStateKind::Recording | RecordingStateKind::Grace, Some(start))
                    if settings.show_menu_bar_timer =>
                {
                    let elapsed = (chrono::Utc::now() - start).num_milliseconds().max(0) as u64;
                    Some(format_title(elapsed))
                }
                _ => None,
            };
            if let Some(tray) = app.tray_by_id(TRAY_ID) {
                let mut last = self.last_title.lock();
                if *last != title {
                    if let Err(e) = tray.set_title(title.as_deref()) {
                        tracing::debug!(error = %e, "tray: set_title failed");
                    }
                    *last = title;
                }
                let ctx = state.tray_context(&snap, problem.as_ref(), detected.as_ref(), &settings);
                let model = menu_model(&ctx);
                let mut last_menu = self.last_menu.lock();
                let mut items = self.menu_items.lock();
                let mut update = menu_update(last_menu.as_deref(), &model);
                if let MenuUpdate::Patch(changes) = &update {
                    // In place: an open menu keeps its position and highlight.
                    let ok = changes.iter().all(|(i, text, enabled)| {
                        items
                            .get(*i)
                            .and_then(Option::as_ref)
                            .is_some_and(|native| {
                                native.set_text(native_label(text)).is_ok()
                                    && native.set_enabled(*enabled).is_ok()
                            })
                    });
                    if ok {
                        *last_menu = Some(model.clone());
                    } else {
                        update = MenuUpdate::Rebuild;
                    }
                }
                if update == MenuUpdate::Rebuild {
                    match build_menu(app, &model) {
                        Ok((menu, handles)) => {
                            if let Err(e) = tray.set_menu(Some(menu)) {
                                tracing::warn!(error = %e, "tray: set_menu failed");
                            }
                            *items = handles;
                            *last_menu = Some(model);
                        }
                        Err(e) => tracing::warn!(error = %e, "tray: menu build failed"),
                    }
                }
            }
        }
    }

    fn on_menu_event(app: &AppHandle, id: &str) {
        tracing::info!(item = id, "tray menu");
        let app = app.clone();
        let id = id.to_owned();
        tauri::async_runtime::spawn(async move {
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let result = match id.as_str() {
                ITEM_PRIMARY => state.tray_primary(&app).await,
                ITEM_SECONDARY => state.tray_secondary(&app).await,
                ITEM_LIVE => crate::windows::show_main(&app),
                ITEM_OPEN => crate::windows::show_main(&app),
                ITEM_SETTINGS => crate::windows::show_settings(&app, None),
                ITEM_QUIT => {
                    crate::state::quit(&app).await;
                    Ok(())
                }
                other => match other.strip_prefix(RECENT_PREFIX) {
                    Some(raw) => match MeetingId::parse(raw) {
                        Ok(mid) => {
                            crate::windows::open_meeting(&app, mid, None);
                            Ok(())
                        }
                        Err(e) => Err(e.into()),
                    },
                    None => Ok(()),
                },
            };
            if let Err(e) = result {
                tracing::warn!(item = %id, error = %e, "tray action failed");
            }
            state.tray.refresh(&app);
        });
    }
}

impl Default for TrayController {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(m: &[MenuEntry]) -> Vec<String> {
        m.iter()
            .filter_map(|e| match e {
                MenuEntry::Item { id, .. } => Some(id.clone()),
                MenuEntry::Separator => None,
            })
            .collect()
    }

    fn texts(m: &[MenuEntry]) -> Vec<String> {
        m.iter()
            .filter_map(|e| match e {
                MenuEntry::Item { text, .. } => Some(text.clone()),
                MenuEntry::Separator => None,
            })
            .collect()
    }

    #[test]
    fn title_formatting() {
        assert_eq!(format_title(0), "00:00");
        assert_eq!(format_title(5_999), "00:05");
        assert_eq!(format_title(761_000), "12:41");
        assert_eq!(format_title(3_600_000), "1:00:00");
        assert_eq!(format_title(3_661_000), "1:01:01");
    }

    #[test]
    fn icon_priority() {
        use RecordingStateKind as K;
        assert_eq!(icon_state(K::Idle, false, None), TrayIconState::Idle);
        assert_eq!(icon_state(K::Idle, true, None), TrayIconState::Detected);
        assert_eq!(
            icon_state(K::Recording, true, None),
            TrayIconState::Recording
        );
        assert_eq!(icon_state(K::Grace, false, None), TrayIconState::Recording);
        assert_eq!(
            icon_state(K::Processing, false, None),
            TrayIconState::Processing
        );
        assert_eq!(
            icon_state(K::Recording, false, Some(ProblemCode::ScreenRevoked)),
            TrayIconState::Problem
        );
        assert_eq!(
            icon_state(K::Idle, false, Some(ProblemCode::DiarizationFailed)),
            TrayIconState::Idle
        );
    }

    #[test]
    fn idle_menu() {
        let m = menu_model(&TrayContext {
            status: TrayStatus::Idle,
            shortcut_label: "⌃⌥⌘R".into(),
            recent: vec![],
        });
        assert_eq!(
            ids(&m),
            [
                "status_1", "status_2", "primary", "open", "settings", "quit"
            ]
        );
        assert!(texts(&m)[2].starts_with("Record Now"));
        assert!(matches!(&m[0], MenuEntry::Item { enabled: false, .. }));
    }

    #[test]
    fn a_ticking_recording_menu_is_patched_not_rebuilt() {
        let rec = |elapsed_ms: u64, lines: Vec<(String, String)>| {
            menu_model(&TrayContext {
                status: TrayStatus::Recording {
                    app_label: "Teams",
                    elapsed_ms,
                    grace_left_ms: None,
                    last_lines: lines,
                    speaking: None,
                    names_available: true,
                    snapshots: Some((4, Some(12_000))),
                },
                shortcut_label: "⌃⌥⌘R".into(),
                recent: vec![],
            })
        };
        let line = |t: &str| ("Me".to_owned(), t.to_owned());
        let a = rec(61_000, vec![line("one"), line("two")]);
        let b = rec(62_000, vec![line("two"), line("three")]);
        assert_eq!(menu_update(None, &a), MenuUpdate::Rebuild, "first build");
        assert_eq!(menu_update(Some(&a), &a), MenuUpdate::None);
        // One second later: timer and transcript lines differ, the items are the same.
        match menu_update(Some(&a), &b) {
            MenuUpdate::Patch(changes) => {
                assert!(changes.iter().any(|(_, text, _)| text.contains("01:02")));
                assert!(changes.len() >= 2);
            }
            other => panic!("expected an in-place patch, got {other:?}"),
        }
        // A different set of rows (first transcript line appears) needs a new menu.
        let c = rec(63_000, vec![]);
        assert_eq!(menu_update(Some(&b), &c), MenuUpdate::Rebuild);
        assert_eq!(
            native_label("Stop Recording\t⌃⌥⌘R"),
            "Stop Recording    ⌃⌥⌘R"
        );
    }

    #[test]
    fn a_click_right_after_an_automatic_start_is_not_a_stop() {
        let t0 = chrono::DateTime::parse_from_rfc3339("2026-11-17T17:31:15.512Z")
            .expect("time")
            .with_timezone(&chrono::Utc);
        // The real sequence: recording started .512, tray click .640.
        assert!(click_raced_recording_start(
            Some(t0),
            t0 + chrono::Duration::milliseconds(128)
        ));
        assert!(!click_raced_recording_start(
            Some(t0),
            t0 + chrono::Duration::milliseconds(2_000)
        ));
        assert!(!click_raced_recording_start(
            Some(t0),
            t0 - chrono::Duration::milliseconds(5)
        ));
        assert!(!click_raced_recording_start(None, t0));
    }

    #[test]
    fn recording_menu_and_grace() {
        let mut status = TrayStatus::Recording {
            app_label: "Teams",
            elapsed_ms: 761_000,
            grace_left_ms: None,
            last_lines: vec![
                ("Priya".into(), "first".into()),
                (
                    "Me".into(),
                    "a very long line that goes on and on past forty characters".into(),
                ),
                ("Priya".into(), "third".into()),
            ],
            speaking: Some("Sam".into()),
            names_available: true,
            snapshots: Some((4, Some(12_000))),
        };
        let ctx = |s: TrayStatus| TrayContext {
            status: s,
            shortcut_label: "⌃⌥⌘R".into(),
            recent: vec![(
                MeetingId::parse("2026-10-31T14-02-11Z-k3m9qa").expect("id"),
                "Weekly sync".into(),
                "14:02".into(),
            )],
        };
        let m = menu_model(&ctx(status.clone()));
        let t = texts(&m);
        assert_eq!(t[0], "Recording · Teams · 12:41");
        assert!(t[1].starts_with("Me") && t[1].ends_with('…'), "{}", t[1]);
        assert!(t[2].contains("third"));
        assert_eq!(t[3], "▸ Sam is speaking");
        assert_eq!(t[4], "4 snapshots · last 0:12 ago");
        assert!(ids(&m).contains(&"recent_2026-10-31T14-02-11Z-k3m9qa".to_owned()));
        if let TrayStatus::Recording { grace_left_ms, .. } = &mut status {
            *grace_left_ms = Some(9_200);
        }
        let m = menu_model(&ctx(status));
        let t = texts(&m);
        assert_eq!(t[0], "Call ended · stopping in 10 s");
        assert!(t.iter().any(|s| s == "Keep Recording"));
    }

    #[test]
    fn shortcut_labels() {
        assert_eq!(shortcut_label("Control+Alt+Super+R"), "⌃⌥⌘R");
        assert_eq!(shortcut_label("Super+Shift+m"), "⇧⌘M");
    }

    #[test]
    fn truncation() {
        assert_eq!(truncate_chars("abc", 5), "abc");
        assert_eq!(truncate_chars("abcdef", 4), "abc…");
    }
}
