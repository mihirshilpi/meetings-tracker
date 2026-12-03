//! Keeps the web titlebar controls on the traffic lights' centreline.
//!
//! The main window has a transparent, full-size-content titlebar. On its own that is the plain 28 pt titlebar with the
//! traffic lights centred at ~14 pt, and nudging them with tao's traffic-light inset does not stick: AppKit lays the
//! titlebar out again after the first draw and puts them back (seen on macOS 26/27). What makes a tall titlebar is a
//! toolbar: an empty, unified `NSToolbar` (the trick Electron's `hiddenInset` uses) grows the titlebar to 52 pt and
//! AppKit itself centres the lights in it, as in Notes and Mail.
//!
//! Their exact position on a given macOS release is still not something CSS can know, so after layout changes this
//! reads the buttons' frames and sets `--titlebar-center` (px from the window top to the buttons' centre) and
//! `--titlebar-lights-end` (px from the window's left edge to the zoom button's right edge) on the page; the titlebar
//! strips centre their controls on the former and the sidebar toggle starts after the latter (fallbacks in
//! `tokens.css`).

use objc2::msg_send;
use objc2::rc::autoreleasepool;
use objc2::runtime::AnyObject;
use objc2_core_foundation::CGRect;
use objc2_foundation::NSString;
use tauri::{Runtime, WebviewWindow};

/// `NSWindowCloseButton` / `NSWindowZoomButton`
const NS_WINDOW_CLOSE_BUTTON: usize = 0;
const NS_WINDOW_ZOOM_BUTTON: usize = 2;
/// `NSWindowToolbarStyleUnified`
const NS_WINDOW_TOOLBAR_STYLE_UNIFIED: isize = 3;

/// Where the traffic lights are, in points from the window's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lights {
    /// Vertical centre of the buttons.
    pub center_y: f64,
    /// Right edge of the zoom (rightmost) button.
    pub end_x: f64,
}

/// Gives the window an empty unified toolbar so the titlebar is the tall kind. Main thread only; idempotent.
fn install_toolbar(ns_window: *mut AnyObject) {
    if ns_window.is_null() {
        return;
    }
    autoreleasepool(|_| {
        // SAFETY: `ns_window` is the live NSWindow of a Tauri window and this runs on the main thread; the messages are
        // plain NSWindow/NSToolbar methods with the argument types AppKit declares.
        unsafe {
            let existing: *mut AnyObject = msg_send![ns_window, toolbar];
            if !existing.is_null() {
                return;
            }
            let class = objc2::class!(NSToolbar);
            let ident = NSString::from_str("mt.titlebar-spacer");
            let toolbar: *mut AnyObject = msg_send![class, alloc];
            let toolbar: *mut AnyObject = msg_send![toolbar, initWithIdentifier: &*ident];
            if toolbar.is_null() {
                return;
            }
            let _: () = msg_send![toolbar, setShowsBaselineSeparator: false];
            let _: () = msg_send![ns_window, setToolbarStyle: NS_WINDOW_TOOLBAR_STYLE_UNIFIED];
            let _: () = msg_send![ns_window, setToolbar: toolbar];
            let _: () = msg_send![toolbar, release];
        }
    });
}

/// Measures the traffic lights. Main thread only.
fn measure(ns_window: *mut AnyObject) -> Option<Lights> {
    if ns_window.is_null() {
        return None;
    }
    autoreleasepool(|_| {
        // SAFETY: `ns_window` is the live NSWindow of a Tauri window and this runs on the main thread; every message
        // here is a plain NSWindow/NSView getter with the argument and return types AppKit declares.
        unsafe {
            let close: *mut AnyObject =
                msg_send![ns_window, standardWindowButton: NS_WINDOW_CLOSE_BUTTON];
            let zoom: *mut AnyObject =
                msg_send![ns_window, standardWindowButton: NS_WINDOW_ZOOM_BUTTON];
            let content: *mut AnyObject = msg_send![ns_window, contentView];
            if close.is_null() || zoom.is_null() || content.is_null() {
                return None;
            }
            let hidden: bool = msg_send![close, isHidden];
            if hidden {
                return None;
            }
            let nil: *mut AnyObject = std::ptr::null_mut();
            let close_bounds: CGRect = msg_send![close, bounds];
            let close_in_window: CGRect = msg_send![close, convertRect: close_bounds, toView: nil];
            let zoom_bounds: CGRect = msg_send![zoom, bounds];
            let zoom_in_window: CGRect = msg_send![zoom, convertRect: zoom_bounds, toView: nil];
            let content_bounds: CGRect = msg_send![content, bounds];
            // AppKit's y axis points up; the page's points down from the window top.
            let center_y = content_bounds.size.height
                - (close_in_window.origin.y + close_in_window.size.height / 2.0);
            let end_x = zoom_in_window.origin.x + zoom_in_window.size.width;
            let plausible = center_y.is_finite()
                && (4.0..=80.0).contains(&center_y)
                && end_x.is_finite()
                && (20.0..=200.0).contains(&end_x);
            plausible.then_some(Lights { center_y, end_x })
        }
    })
}

/// Measures on the main thread and pushes the values to the page. Safe to call from any thread.
pub fn sync<R: Runtime>(w: &WebviewWindow<R>) {
    let win = w.clone();
    let _ = w.run_on_main_thread(move || {
        let Ok(ptr) = win.ns_window() else { return };
        if let Some(lights) = measure(ptr.cast()) {
            tracing::debug!(?lights, "titlebar: traffic lights measured");
            let js = format!(
                "document.documentElement.style.setProperty('--titlebar-center','{:.1}px');\
                 document.documentElement.style.setProperty('--titlebar-lights-end','{:.1}px')",
                lights.center_y, lights.end_x
            );
            if let Err(e) = win.eval(&js) {
                tracing::debug!(error = %e, "titlebar: eval failed");
            }
        }
    });
}

/// Makes the titlebar the tall kind and re-measures whenever AppKit may have moved the buttons (shown, resized,
/// fullscreen, scale change).
pub fn install<R: Runtime>(w: &WebviewWindow<R>) {
    let win = w.clone();
    let _ = w.run_on_main_thread(move || {
        if let Ok(ptr) = win.ns_window() {
            install_toolbar(ptr.cast());
        }
        sync(&win);
    });
    let handle = w.clone();
    w.on_window_event(move |ev| {
        if matches!(
            ev,
            tauri::WindowEvent::Resized(_)
                | tauri::WindowEvent::Focused(true)
                | tauri::WindowEvent::ScaleFactorChanged { .. }
        ) {
            sync(&handle);
        }
    });
}
