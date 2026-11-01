//! System appearance: `NSColor.controlAccentColor`, the dark/light style, and NSWorkspace accessibility display
//! options (reduce motion / transparency, increase contrast); change notifications
//! (`AppleInterfaceThemeChangedNotification`, `AppleColorPreferencesChangedNotification`,
//! `NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification`).
//!
//! Dark mode is read from the `AppleInterfaceStyle` user default rather than `NSApp.effectiveAppearance`: the
//! default is readable from any thread (the permission/appearance poll runs on tokio workers) and is already
//! updated when `AppleInterfaceThemeChangedNotification` arrives, while `effectiveAppearance` needs the main thread
//! and lags the notification. The app never overrides its own appearance, so both report the same value.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use mt_core::ipc::Appearance;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{AnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_app_kit::{
    NSColor, NSColorSpace, NSWorkspace, NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSString, NSUserDefaults, ns_string,
};
use parking_lot::Mutex;

use super::util::{contrast_text, is_dark_style, rgb_to_hex};

/// macOS's default (blue) accent, used when the accent colour cannot be converted to sRGB.
const FALLBACK_ACCENT: (f64, f64, f64) = (0.0, 122.0 / 255.0, 1.0);

/// Some settings apply a moment after their notification; one delayed re-read catches them.
const RECHECK_DELAY: Duration = Duration::from_millis(400);

/// The current appearance. Callable from any thread.
pub fn current() -> Appearance {
    autoreleasepool(|_| {
        let (r, g, b) = accent_rgb();
        let ws = NSWorkspace::sharedWorkspace();
        Appearance {
            accent: rgb_to_hex(r, g, b),
            accent_text: contrast_text(r, g, b).to_owned(),
            dark: dark_style(),
            reduce_motion: ws.accessibilityDisplayShouldReduceMotion(),
            reduce_transparency: ws.accessibilityDisplayShouldReduceTransparency(),
            increase_contrast: ws.accessibilityDisplayShouldIncreaseContrast(),
        }
    })
}

fn accent_rgb() -> (f64, f64, f64) {
    let accent = NSColor::controlAccentColor();
    match accent.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()) {
        Some(c) => (c.redComponent(), c.greenComponent(), c.blueComponent()),
        None => {
            tracing::debug!(
                "appearance: accent colour not convertible to sRGB; using default blue"
            );
            FALLBACK_ACCENT
        }
    }
}

fn dark_style() -> bool {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(ns_string!("AppleInterfaceStyle"))
        .is_some_and(|s| is_dark_style(&s.to_string()))
}

/// Shared by the observer (main thread) and the delayed re-check thread.
struct WatchState {
    cb: Box<dyn Fn(Appearance) + Send + Sync + 'static>,
    last: Mutex<Option<Appearance>>,
}

impl WatchState {
    /// Reads the appearance and calls back when it differs from the last value delivered.
    fn check(&self) {
        let now = current();
        {
            let mut last = self.last.lock();
            if last.as_ref() == Some(&now) {
                return;
            }
            *last = Some(now.clone());
        }
        tracing::info!(dark = now.dark, accent = %now.accent, "appearance: changed");
        if catch_unwind(AssertUnwindSafe(|| (self.cb)(now))).is_err() {
            tracing::error!("appearance: callback panicked");
        }
    }
}

struct AppearanceIvars {
    state: Arc<WatchState>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the class does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "MTAppearanceObserver"]
    #[ivars = AppearanceIvars]
    struct AppearanceObserver;

    impl AppearanceObserver {
        #[unsafe(method(appearanceChanged:))]
        fn appearance_changed(&self, _note: &NSNotification) {
            let state = &self.ivars().state;
            state.check();
            let later = Arc::clone(state);
            let spawned = std::thread::Builder::new()
                .name("mt-appearance-recheck".into())
                .spawn(move || {
                    std::thread::sleep(RECHECK_DELAY);
                    later.check();
                });
            if let Err(e) = spawned {
                tracing::warn!(error = %e, "appearance: re-check thread not started");
            }
        }
    }

    unsafe impl NSObjectProtocol for AppearanceObserver {}
);

impl AppearanceObserver {
    fn new(state: Arc<WatchState>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(AppearanceIvars { state });
        // SAFETY: `-[NSObject init]` on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// Calls `cb` with the new appearance whenever the accent colour, the light/dark style or an accessibility display
/// option changes (deduplicated: only real changes are delivered). Notifications arrive on the main thread, so `cb`
/// runs there (and once more on a short-lived thread for a delayed re-read) and must not block. The registration
/// lasts for the life of the process; call this once, at setup.
pub fn watch(cb: impl Fn(Appearance) + Send + Sync + 'static) {
    autoreleasepool(|_| {
        let state = Arc::new(WatchState {
            cb: Box::new(cb),
            last: Mutex::new(Some(current())),
        });
        let observer = AppearanceObserver::new(state);
        let any: &AnyObject = &observer;
        let distributed = NSDistributedNotificationCenter::defaultCenter();
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        let theme: Retained<NSString> =
            NSString::from_str("AppleInterfaceThemeChangedNotification");
        let colors: Retained<NSString> =
            NSString::from_str("AppleColorPreferencesChangedNotification");
        // SAFETY: `appearanceChanged:` exists on the observer with the `(NSNotification *)` signature, and the
        // observer is leaked below, so it outlives every registration.
        unsafe {
            distributed.addObserver_selector_name_object(
                any,
                sel!(appearanceChanged:),
                Some(&theme),
                None,
            );
            distributed.addObserver_selector_name_object(
                any,
                sel!(appearanceChanged:),
                Some(&colors),
                None,
            );
            workspace.addObserver_selector_name_object(
                any,
                sel!(appearanceChanged:),
                Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                None,
            );
        }
        // Notification centres do not retain observers; this one must live as long as the process.
        std::mem::forget(observer);
        tracing::info!("appearance: watching system appearance changes");
    });
}
