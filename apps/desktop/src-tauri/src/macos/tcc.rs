//! TCC preflight/request: AVCaptureDevice (microphone), CGPreflight/RequestScreenCaptureAccess, AXIsProcessTrusted.
//!
//! System audio ("Screen & System Audio Recording" for the process tap) has no public preflight API. It is not
//! reported here: `PermissionsService` derives it from the audio-tap probe (`mt_capture` 1.2.13) and persists it in
//! `state/permissions.json`.
//!
//! Every function is safe to call from any thread; the status reads are cheap enough for the 2 s permission poll.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::autoreleasepool;
use objc2::runtime::Bool;
use objc2::{ClassType, msg_send};
use objc2_application_services::{
    AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt,
};
use objc2_av_foundation::{AVCaptureDevice, AVMediaTypeAudio};
use objc2_core_foundation::{CFBoolean, CFDictionary};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use parking_lot::Mutex;

use super::util::mic_status_from_raw;
use crate::platform_api::MicStatus;

/// A request older than this without a completion is assumed lost, and the next request re-prompts.
const MIC_REQUEST_STALE: Duration = Duration::from_secs(120);

type MicCallback = Box<dyn FnOnce(bool) + Send + 'static>;

/// Callers waiting for the microphone prompt. Concurrent requests share one system prompt.
struct MicRequests {
    callbacks: Vec<MicCallback>,
    sent_at: Option<Instant>,
}

static MIC_REQUESTS: Mutex<MicRequests> = Mutex::new(MicRequests {
    callbacks: Vec::new(),
    sent_at: None,
});

/// Completion handler of `requestAccessForMediaType:`; AVFoundation calls it on an arbitrary dispatch queue.
fn mic_request_completed(granted: bool) {
    let callbacks = {
        let mut pending = MIC_REQUESTS.lock();
        pending.sent_at = None;
        std::mem::take(&mut pending.callbacks)
    };
    tracing::info!(
        granted,
        waiters = callbacks.len(),
        "tcc: microphone request answered"
    );
    run_callbacks(callbacks, granted);
}

fn run_callbacks(callbacks: Vec<MicCallback>, granted: bool) {
    for cb in callbacks {
        // A panic must not unwind into AVFoundation's dispatch queue.
        if catch_unwind(AssertUnwindSafe(|| cb(granted))).is_err() {
            tracing::error!("tcc: microphone callback panicked");
        }
    }
}

/// `AVCaptureDevice.authorizationStatus(for: .audio)`.
pub fn microphone_status() -> MicStatus {
    autoreleasepool(|_| {
        // SAFETY: reading an AVFoundation constant; `None` only if the framework failed to load.
        let Some(media) = (unsafe { AVMediaTypeAudio }) else {
            tracing::error!("tcc: AVMediaTypeAudio unavailable");
            return MicStatus::NotDetermined;
        };
        // SAFETY: `media` is AVMediaTypeAudio, one of the two media types the method accepts.
        let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media) };
        mic_status_from_raw(status.0)
    })
}

/// `AVCaptureDevice.requestAccess(for: .audio)`. `cb` gets `true` when access is granted. When the status is already
/// decided, `cb` runs immediately on the calling thread; otherwise it runs on an AVFoundation queue once the user
/// answers the system prompt (concurrent callers share one prompt).
pub fn request_microphone(cb: impl FnOnce(bool) + Send + 'static) {
    let status = microphone_status();
    if status != MicStatus::NotDetermined {
        tracing::debug!(?status, "tcc: microphone already decided");
        run_callbacks(vec![Box::new(cb)], status == MicStatus::Authorized);
        return;
    }
    let send = {
        let mut pending = MIC_REQUESTS.lock();
        pending.callbacks.push(Box::new(cb));
        match pending.sent_at {
            Some(at) if at.elapsed() < MIC_REQUEST_STALE => false,
            _ => {
                pending.sent_at = Some(Instant::now());
                true
            }
        }
    };
    if !send {
        tracing::debug!("tcc: microphone prompt already showing; waiting for it");
        return;
    }
    autoreleasepool(|_| {
        // SAFETY: as in `microphone_status`.
        let Some(media) = (unsafe { AVMediaTypeAudio }) else {
            tracing::error!("tcc: AVMediaTypeAudio unavailable; cannot request microphone access");
            let callbacks = {
                let mut pending = MIC_REQUESTS.lock();
                pending.sent_at = None;
                std::mem::take(&mut pending.callbacks)
            };
            run_callbacks(callbacks, false);
            return;
        };
        tracing::info!("tcc: requesting microphone access");
        // AVFoundation copies the block; the `RcBlock` reference we hold is released when this scope ends.
        let completion = RcBlock::new(|granted: Bool| mic_request_completed(granted.as_bool()));
        // SAFETY: `+[AVCaptureDevice requestAccessForMediaType:completionHandler:]` takes an `AVMediaType` and a
        // `void (^)(BOOL)` block; `completion` has exactly that signature.
        unsafe {
            let _: () = msg_send![
                AVCaptureDevice::class(),
                requestAccessForMediaType: media,
                completionHandler: &*completion
            ];
        }
    });
}

/// `CGPreflightScreenCaptureAccess()`: true when the Screen & System Audio Recording grant is in effect for this
/// process (macOS applies a new grant only after a relaunch).
pub fn screen_recording_granted() -> bool {
    CGPreflightScreenCaptureAccess()
}

/// `CGRequestScreenCaptureAccess()`: shows the system prompt the first time only; returns the current grant.
pub fn request_screen_recording() -> bool {
    let granted = CGRequestScreenCaptureAccess();
    tracing::info!(granted, "tcc: screen recording requested");
    granted
}

/// `AXIsProcessTrusted()`.
pub fn accessibility_trusted() -> bool {
    // SAFETY: no arguments; callable from any thread.
    unsafe { AXIsProcessTrusted() }
}

/// `AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt: true})`: prompts (asynchronously) when not trusted;
/// returns the current state, which does not change until the user acts in System Settings.
pub fn request_accessibility() -> bool {
    autoreleasepool(|_| {
        // SAFETY: reading an ApplicationServices constant.
        let key = unsafe { kAXTrustedCheckOptionPrompt };
        let options = CFDictionary::from_slices(&[key], &[CFBoolean::new(true)]);
        // SAFETY: the dictionary maps the CFString option key to a CFBoolean, as the function documents.
        let trusted = unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) };
        tracing::info!(trusted, "tcc: accessibility requested");
        trusted
    })
}
