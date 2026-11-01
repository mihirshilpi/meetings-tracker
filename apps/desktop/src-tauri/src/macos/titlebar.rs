//! Keeps the web titlebar controls on the traffic lights' centreline.
//!
//! The overlay titlebar's buttons are placed by AppKit (and moved by tao's inset), so their exact height on a given
//! macOS release is not something CSS can know. After layout changes this reads the close button's frame and sets
//! `--titlebar-center` (px from the window top to the buttons' centre) on the page; the titlebar strips centre their
//! controls on it (falls back to 26 px in `tokens.css`).

use objc2::msg_send;
use objc2::rc::autoreleasepool;
use objc2::runtime::AnyObject;
use objc2_core_foundation::CGRect;
use tauri::{Runtime, WebviewWindow};

/// `NSWindowCloseButton`
const NS_WINDOW_CLOSE_BUTTON: usize = 0;

/// Distance from the top of the window's content to the close button's centre, in points. Main thread only.
fn close_button_center(ns_window: *mut AnyObject) -> Option<f64> {
    if ns_window.is_null() {
        return None;
    }
    autoreleasepool(|_| {
        // SAFETY: `ns_window` is the live NSWindow of a Tauri window and this runs on the main thread; every message
        // here is a plain NSWindow/NSView getter with the argument and return types AppKit declares.
        unsafe {
            let close: *mut AnyObject =
                msg_send![ns_window, standardWindowButton: NS_WINDOW_CLOSE_BUTTON];
            let content: *mut AnyObject = msg_send![ns_window, contentView];
            if close.is_null() || content.is_null() {
                return None;
            }
            let hidden: bool = msg_send![close, isHidden];
            if hidden {
                return None;
            }
            let bounds: CGRect = msg_send![close, bounds];
            let nil: *mut AnyObject = std::ptr::null_mut();
            let in_window: CGRect = msg_send![close, convertRect: bounds, toView: nil];
            let content_bounds: CGRect = msg_send![content, bounds];
            let center =
                content_bounds.size.height - (in_window.origin.y + in_window.size.height / 2.0);
            (center.is_finite() && (4.0..=80.0).contains(&center)).then_some(center)
        }
    })
}

/// Measures on the main thread and pushes the value to the page. Safe to call from any thread.
pub fn sync<R: Runtime>(w: &WebviewWindow<R>) {
    let win = w.clone();
    let _ = w.run_on_main_thread(move || {
        let Ok(ptr) = win.ns_window() else { return };
        if let Some(center) = close_button_center(ptr.cast()) {
            let js = format!(
                "document.documentElement.style.setProperty('--titlebar-center','{center:.1}px')"
            );
            if let Err(e) = win.eval(&js) {
                tracing::debug!(error = %e, "titlebar: eval failed");
            }
        }
    });
}

/// Re-measures whenever AppKit may have moved the buttons (shown, resized, fullscreen, scale change).
pub fn install<R: Runtime>(w: &WebviewWindow<R>) {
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
