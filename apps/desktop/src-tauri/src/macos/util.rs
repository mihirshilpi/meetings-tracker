//! Pure helpers for the macOS layer: colour formatting, display geometry and raw-value mapping.
//!
//! Nothing in this file touches an Apple API, so its unit tests run anywhere (the WP7 harness compiles this file on
//! Linux through `#[path]`; see the WP7 report). Every function here is called by one of the sibling modules.

use crate::platform_api::{DisplayFrame, MicStatus, Rect};

/// `NSAlertFirstButtonReturn`: the response code of the first button added to an `NSAlert`.
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub(crate) const ALERT_FIRST_BUTTON_RETURN: isize = 1000;

/// Menu bar height used when AppKit cannot be asked (off the main thread): macOS 11+ on a display without a notch.
pub(crate) const DEFAULT_MENU_BAR_HEIGHT: f64 = 24.0;

/// Maps a raw `AVAuthorizationStatus` (`NotDetermined = 0`, `Restricted = 1`, `Denied = 2`, `Authorized = 3`).
/// An unknown future value maps to `NotDetermined`, so the UI keeps offering the request button rather than
/// claiming a grant.
pub(crate) fn mic_status_from_raw(raw: isize) -> MicStatus {
    match raw {
        1 => MicStatus::Restricted,
        2 => MicStatus::Denied,
        3 => MicStatus::Authorized,
        _ => MicStatus::NotDetermined,
    }
}

/// True when an `NSAlert` sheet ended on its first (confirming) button.
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub(crate) fn alert_confirmed(response: isize) -> bool {
    response == ALERT_FIRST_BUTTON_RETURN
}

/// `#RRGGBB` (upper case) for sRGB components in `0.0..=1.0`. Out-of-range and NaN components are clamped.
pub(crate) fn rgb_to_hex(r: f64, g: f64, b: f64) -> String {
    format!("#{:02X}{:02X}{:02X}", channel(r), channel(g), channel(b))
}

fn channel(c: f64) -> u8 {
    if c.is_nan() {
        return 0;
    }
    // Clamped to 0..=255 first, so the cast cannot truncate.
    (c.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// WCAG 2 relative luminance of an sRGB colour.
fn luminance(r: f64, g: f64, b: f64) -> f64 {
    fn lin(c: f64) -> f64 {
        let c = if c.is_nan() { 0.0 } else { c.clamp(0.0, 1.0) };
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// Relative luminance above which text on the accent is black. macOS draws white on every accent except yellow
/// (luminance about 0.6); blue, orange and green sit between 0.2 and 0.45, where strict WCAG maximisation would
/// pick black and not match the system controls next to our UI.
const DARK_TEXT_LUMINANCE: f64 = 0.5;

/// The text colour (`#FFFFFF` or `#000000`) to draw on an accent-coloured background, matching AppKit's choice.
pub(crate) fn contrast_text(r: f64, g: f64, b: f64) -> &'static str {
    if luminance(r, g, b) > DARK_TEXT_LUMINANCE {
        "#000000"
    } else {
        "#FFFFFF"
    }
}

/// True when an `NSAppearance` name or the `AppleInterfaceStyle` default denotes a dark appearance.
pub(crate) fn is_dark_style(name: &str) -> bool {
    name.contains("Dark")
}

/// Area shared by two rectangles (0 when they do not overlap).
pub(crate) fn intersection_area(a: Rect, b: Rect) -> f64 {
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    if w > 0.0 && h > 0.0 { w * h } else { 0.0 }
}

fn contains_point(r: Rect, x: f64, y: f64) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// The display holding the largest part of `rect` (all in global top-left-origin points). A degenerate `rect`
/// (zero width or height) picks the display containing its origin. `None` when `rect` is on no display.
pub(crate) fn best_display(rect: Rect, displays: &[DisplayFrame]) -> Option<DisplayFrame> {
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return displays
            .iter()
            .find(|d| contains_point(d.frame, rect.x, rect.y))
            .copied();
    }
    let mut best: Option<(f64, DisplayFrame)> = None;
    for d in displays {
        let area = intersection_area(rect, d.frame);
        if area > 0.0 && best.is_none_or(|(a, _)| area > a) {
            best = Some((area, *d));
        }
    }
    best.map(|(_, d)| d)
}

/// Converts a Cocoa rectangle (origin bottom-left of the primary display, y up) to the global CoreGraphics space
/// used everywhere else in the app (origin top-left of the primary display, y down).
pub(crate) fn cocoa_to_cg(r: Rect, primary_height: f64) -> Rect {
    Rect {
        x: r.x,
        y: primary_height - (r.y + r.h),
        w: r.w,
        h: r.h,
    }
}

/// Height of the strip above a display's visible frame (the menu bar, including a notch), in points. Both rects
/// are in the same Cocoa space. 0 when the menu bar is hidden.
pub(crate) fn top_inset_cocoa(frame: Rect, visible: Rect) -> f64 {
    ((frame.y + frame.h) - (visible.y + visible.h)).max(0.0)
}

/// Backing scale from a display mode's pixel and point widths; 1.0 when either is unknown.
pub(crate) fn scale_from_widths(pixel_width: usize, point_width: usize) -> f64 {
    if pixel_width == 0 || point_width == 0 {
        1.0
    } else {
        pixel_width as f64 / point_width as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    fn display(id: u32, frame: Rect) -> DisplayFrame {
        DisplayFrame {
            id,
            frame,
            visible: frame,
            scale: 2.0,
        }
    }

    #[test]
    fn mic_status_maps_every_raw_value() {
        assert_eq!(mic_status_from_raw(0), MicStatus::NotDetermined);
        assert_eq!(mic_status_from_raw(1), MicStatus::Restricted);
        assert_eq!(mic_status_from_raw(2), MicStatus::Denied);
        assert_eq!(mic_status_from_raw(3), MicStatus::Authorized);
        assert_eq!(mic_status_from_raw(42), MicStatus::NotDetermined);
        assert_eq!(mic_status_from_raw(-1), MicStatus::NotDetermined);
    }

    #[test]
    fn alert_first_button_confirms() {
        assert!(alert_confirmed(1000));
        assert!(!alert_confirmed(1001));
        assert!(!alert_confirmed(0));
    }

    #[test]
    fn hex_rounds_and_clamps() {
        assert_eq!(rgb_to_hex(0.0, 122.0 / 255.0, 1.0), "#007AFF");
        assert_eq!(rgb_to_hex(1.5, -0.2, f64::NAN), "#FF0000");
        assert_eq!(rgb_to_hex(0.5, 0.5, 0.5), "#808080");
    }

    #[test]
    fn contrast_text_matches_macos_accents() {
        // System blue, orange, green, purple, red, graphite: white text.
        assert_eq!(contrast_text(0.0, 0.478, 1.0), "#FFFFFF");
        assert_eq!(contrast_text(1.0, 0.584, 0.0), "#FFFFFF");
        assert_eq!(contrast_text(0.384, 0.729, 0.275), "#FFFFFF");
        assert_eq!(contrast_text(0.584, 0.239, 0.588), "#FFFFFF");
        assert_eq!(contrast_text(0.878, 0.22, 0.243), "#FFFFFF");
        assert_eq!(contrast_text(0.4, 0.4, 0.4), "#FFFFFF");
        // System yellow: black text.
        assert_eq!(contrast_text(1.0, 0.784, 0.0), "#000000");
        assert_eq!(contrast_text(1.0, 1.0, 1.0), "#000000");
        assert_eq!(contrast_text(0.0, 0.0, 0.0), "#FFFFFF");
    }

    #[test]
    fn dark_style_names() {
        assert!(is_dark_style("Dark"));
        assert!(is_dark_style("NSAppearanceNameDarkAqua"));
        assert!(is_dark_style(
            "NSAppearanceNameAccessibilityHighContrastDarkAqua"
        ));
        assert!(!is_dark_style("NSAppearanceNameAqua"));
        assert!(!is_dark_style(""));
    }

    #[test]
    fn intersection_area_cases() {
        let a = rect(0.0, 0.0, 100.0, 100.0);
        assert_eq!(intersection_area(a, rect(50.0, 50.0, 100.0, 100.0)), 2500.0);
        assert_eq!(intersection_area(a, rect(100.0, 0.0, 10.0, 10.0)), 0.0);
        assert_eq!(intersection_area(a, rect(-10.0, -10.0, 5.0, 5.0)), 0.0);
        assert_eq!(intersection_area(a, a), 10_000.0);
    }

    #[test]
    fn best_display_picks_largest_overlap() {
        let left = display(1, rect(0.0, 0.0, 1440.0, 900.0));
        let right = display(2, rect(1440.0, -200.0, 2560.0, 1440.0));
        let both = [left, right];
        // Mostly on the right display.
        let win = rect(1300.0, 100.0, 800.0, 600.0);
        assert_eq!(best_display(win, &both).map(|d| d.id), Some(2));
        // Mostly on the left display.
        let win = rect(900.0, 100.0, 800.0, 600.0);
        assert_eq!(best_display(win, &both).map(|d| d.id), Some(1));
        // Off every display.
        assert_eq!(best_display(rect(-5000.0, 0.0, 10.0, 10.0), &both), None);
        // Degenerate rect: origin containment.
        assert_eq!(
            best_display(rect(2000.0, 0.0, 0.0, 0.0), &both).map(|d| d.id),
            Some(2)
        );
        assert_eq!(best_display(rect(-1.0, 0.0, 0.0, 0.0), &both), None);
        assert_eq!(best_display(win, &[]), None);
    }

    #[test]
    fn cocoa_rects_flip_into_cg_space() {
        // Primary 1440x900; a visible frame below a 24 pt menu bar and above a 70 pt Dock.
        let visible = rect(0.0, 70.0, 1440.0, 806.0);
        assert_eq!(cocoa_to_cg(visible, 900.0), rect(0.0, 24.0, 1440.0, 806.0));
        // A secondary display above the primary has a negative CG y.
        let above = rect(0.0, 900.0, 1920.0, 1080.0);
        assert_eq!(
            cocoa_to_cg(above, 900.0),
            rect(0.0, -1080.0, 1920.0, 1080.0)
        );
    }

    #[test]
    fn top_inset_is_menu_bar_height() {
        let frame = rect(0.0, 0.0, 1512.0, 982.0);
        assert_eq!(top_inset_cocoa(frame, rect(0.0, 0.0, 1512.0, 945.0)), 37.0);
        assert_eq!(top_inset_cocoa(frame, frame), 0.0);
        assert_eq!(top_inset_cocoa(frame, rect(0.0, 0.0, 1512.0, 1000.0)), 0.0);
    }

    #[test]
    fn scale_from_mode_widths() {
        assert_eq!(scale_from_widths(2880, 1440), 2.0);
        assert_eq!(scale_from_widths(1920, 1920), 1.0);
        assert_eq!(scale_from_widths(0, 1440), 1.0);
        assert_eq!(scale_from_widths(2880, 0), 1.0);
    }
}
