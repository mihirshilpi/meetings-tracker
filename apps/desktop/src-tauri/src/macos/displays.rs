//! Displays for HUD placement, in the global CoreGraphics space (points, origin top-left of the primary display,
//! y down): the same space as the observer's window bounds and Tauri's logical positions.
//!
//! Frames, ids and scales come from CoreGraphics, which is thread-safe. On the main thread the visible frames
//! (below the menu bar, notch included) are refined from `NSScreen`; elsewhere `visible == frame` and callers add
//! [`menu_bar_height`], which is what `hud::hud_origin` does.

use objc2::MainThreadMarker;
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSScreen;
use objc2_core_foundation::CGRect;
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGError,
    CGGetActiveDisplayList, CGMainDisplayID,
};
use objc2_foundation::{NSNumber, ns_string};

use super::util::{
    DEFAULT_MENU_BAR_HEIGHT, best_display, cocoa_to_cg, scale_from_widths, top_inset_cocoa,
};
use crate::platform_api::{DisplayFrame, Rect};

/// More displays than any Mac can drive.
const MAX_DISPLAYS: usize = 32;

fn rect(r: CGRect) -> Rect {
    Rect {
        x: r.origin.x,
        y: r.origin.y,
        w: r.size.width,
        h: r.size.height,
    }
}

fn active_display_ids() -> Vec<CGDirectDisplayID> {
    let mut ids = [0 as CGDirectDisplayID; MAX_DISPLAYS];
    let mut count: u32 = 0;
    // SAFETY: `ids` has room for `MAX_DISPLAYS` entries and `count` is a valid out-pointer.
    let err = unsafe { CGGetActiveDisplayList(MAX_DISPLAYS as u32, ids.as_mut_ptr(), &mut count) };
    if err != CGError::Success {
        tracing::warn!(error = err.0, "displays: CGGetActiveDisplayList failed");
        return Vec::new();
    }
    ids.into_iter().take(count as usize).collect()
}

fn cg_frame(id: CGDirectDisplayID) -> DisplayFrame {
    let frame = rect(CGDisplayBounds(id));
    let mode = CGDisplayCopyDisplayMode(id);
    let scale = scale_from_widths(
        CGDisplayMode::pixel_width(mode.as_deref()),
        CGDisplayMode::width(mode.as_deref()),
    );
    DisplayFrame {
        id,
        frame,
        visible: frame,
        scale,
    }
}

/// Sets `visible` (and `scale`) from `NSScreen` for each display AppKit knows about.
fn refine_on_main_thread(mtm: MainThreadMarker, displays: &mut [DisplayFrame]) {
    let primary_height = rect(CGDisplayBounds(CGMainDisplayID())).h;
    for screen in NSScreen::screens(mtm) {
        let Some(id) = screen
            .deviceDescription()
            .objectForKey(ns_string!("NSScreenNumber"))
            .and_then(|n| n.downcast::<NSNumber>().ok())
            .map(|n| n.unsignedIntValue())
        else {
            continue;
        };
        if let Some(d) = displays.iter_mut().find(|d| d.id == id) {
            d.visible = cocoa_to_cg(rect(screen.visibleFrame()), primary_height);
            d.scale = screen.backingScaleFactor();
        }
    }
}

fn displays() -> Vec<DisplayFrame> {
    autoreleasepool(|_| {
        let mut all: Vec<DisplayFrame> = active_display_ids().into_iter().map(cg_frame).collect();
        if let Some(mtm) = MainThreadMarker::new() {
            refine_on_main_thread(mtm, &mut all);
        }
        all
    })
}

/// The display holding the largest part of `rect` (global top-left points), or `None` when it is on no display.
pub fn display_for_rect(rect: Rect) -> Option<DisplayFrame> {
    best_display(rect, &displays())
}

/// The display with the menu bar (`CGMainDisplayID`).
pub fn main_display() -> DisplayFrame {
    let main_id = CGMainDisplayID();
    displays()
        .into_iter()
        .find(|d| d.id == main_id)
        .unwrap_or_else(|| {
            tracing::warn!(main_id, "displays: main display not in the active list");
            cg_frame(main_id)
        })
}

/// Height of the menu bar on the main display in points (taller on displays with a notch). Measured from
/// `NSScreen` on the main thread; elsewhere, and when the menu bar auto-hides, the standard height.
pub fn menu_bar_height() -> f64 {
    let Some(mtm) = MainThreadMarker::new() else {
        return DEFAULT_MENU_BAR_HEIGHT;
    };
    autoreleasepool(|_| {
        // `screens()[0]` holds the menu bar (`mainScreen` is the screen with the key window).
        let measured = NSScreen::screens(mtm)
            .firstObject()
            .map(|s| top_inset_cocoa(rect(s.frame()), rect(s.visibleFrame())))
            .unwrap_or(0.0);
        if measured > 0.0 {
            measured
        } else {
            DEFAULT_MENU_BAR_HEIGHT
        }
    })
}
