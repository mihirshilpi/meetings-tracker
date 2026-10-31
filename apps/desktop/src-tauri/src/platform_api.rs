//! Platform-neutral types shared by `macos` (WP7) and `platform_stub` (WP5) so both expose identical signatures.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicStatus {
    NotDetermined,
    Restricted,
    Denied,
    Authorized,
}

/// Screen-space rectangle in points (stands in for `CGRect` so the signature compiles on every target).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl From<mt_capture::observer::Bounds> for Rect {
    fn from(b: mt_capture::observer::Bounds) -> Self {
        Rect {
            x: b.x,
            y: b.y,
            w: b.w,
            h: b.h,
        }
    }
}

/// A display's full frame and visible frame (below the menu bar), in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayFrame {
    pub id: u32,
    pub frame: Rect,
    pub visible: Rect,
    pub scale: f64,
}

/// Sleep/wake notifications (`macos::power`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerEvent {
    WillSleep,
    DidWake,
}
