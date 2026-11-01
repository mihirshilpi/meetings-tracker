//! Sleep/wake: an `NSWorkspaceWillSleepNotification` / `NSWorkspaceDidWakeNotification` observer, and an
//! `IOPMAssertion` that keeps the Mac from idle-sleeping while a recording is live.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{AnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceWillSleepNotification,
};
use objc2_core_foundation::CFString;
use objc2_foundation::NSNotification;

use crate::platform_api::PowerEvent;

type PowerCallback = Arc<dyn Fn(PowerEvent) + Send + Sync + 'static>;

/// Instance variables of [`PowerNotificationObserver`].
struct PowerIvars {
    cb: PowerCallback,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the class does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "MTPowerNotificationObserver"]
    #[ivars = PowerIvars]
    struct PowerNotificationObserver;

    impl PowerNotificationObserver {
        #[unsafe(method(willSleep:))]
        fn will_sleep(&self, _note: &NSNotification) {
            self.fire(PowerEvent::WillSleep);
        }

        #[unsafe(method(didWake:))]
        fn did_wake(&self, _note: &NSNotification) {
            self.fire(PowerEvent::DidWake);
        }
    }

    unsafe impl NSObjectProtocol for PowerNotificationObserver {}
);

// SAFETY: the only ivar is an `Arc<dyn Fn + Send + Sync>`, and NSObject's retain/release are thread-safe.
unsafe impl Send for PowerNotificationObserver {}
// SAFETY: as above; the methods only read the immutable ivar.
unsafe impl Sync for PowerNotificationObserver {}

impl PowerNotificationObserver {
    fn new(cb: PowerCallback) -> Retained<Self> {
        let this = Self::alloc().set_ivars(PowerIvars { cb });
        // SAFETY: `-[NSObject init]` on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }

    fn fire(&self, event: PowerEvent) {
        tracing::info!(?event, "power: notification");
        let cb = &self.ivars().cb;
        // A panic must not unwind into AppKit's notification dispatch.
        if catch_unwind(AssertUnwindSafe(|| cb(event))).is_err() {
            tracing::error!(?event, "power: callback panicked");
        }
    }
}

/// Keeps the sleep/wake registration alive; unregisters on drop.
pub struct PowerObserver {
    observer: Option<Retained<PowerNotificationObserver>>,
}

impl Drop for PowerObserver {
    fn drop(&mut self) {
        let Some(observer) = self.observer.take() else {
            return;
        };
        autoreleasepool(|_| {
            let center = NSWorkspace::sharedWorkspace().notificationCenter();
            let any: &AnyObject = &observer;
            // SAFETY: `observer` was registered on this centre by `register` and is still alive.
            unsafe { center.removeObserver(any) };
        });
        tracing::debug!("power: observer removed");
    }
}

/// Registers `cb` for `WillSleep` / `DidWake`. AppKit posts both on the main thread, so `cb` runs there and must
/// not block (hand the event to a channel or task). Keep the returned guard alive to stay registered.
pub fn register(cb: impl Fn(PowerEvent) + Send + Sync + 'static) -> PowerObserver {
    autoreleasepool(|_| {
        let observer = PowerNotificationObserver::new(Arc::new(cb));
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        let any: &AnyObject = &observer;
        // SAFETY: both selectors exist on the observer with the `(NSNotification *)` signature, and the guard
        // removes the observer before it is deallocated.
        unsafe {
            center.addObserver_selector_name_object(
                any,
                sel!(willSleep:),
                Some(NSWorkspaceWillSleepNotification),
                None,
            );
            center.addObserver_selector_name_object(
                any,
                sel!(didWake:),
                Some(NSWorkspaceDidWakeNotification),
                None,
            );
        }
        tracing::info!("power: sleep/wake observer registered");
        PowerObserver {
            observer: Some(observer),
        }
    })
}

// ───────────────────────── idle-sleep assertion ─────────────────────────

/// `kIOPMAssertionLevelOn`.
const IOPM_ASSERTION_LEVEL_ON: u32 = 255;
/// `kIOReturnSuccess`.
const IO_RETURN_SUCCESS: i32 = 0;
/// `kIOPMAssertionTypePreventUserIdleSystemSleep`: the display may sleep, the system may not.
const ASSERTION_PREVENT_IDLE_SYSTEM_SLEEP: &str = "PreventUserIdleSystemSleep";

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        assertion_type: &CFString,
        level: u32,
        name: &CFString,
        assertion_id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(assertion_id: u32) -> i32;
}

/// An `IOPMAssertion` preventing idle system sleep; released on drop. Hold one for the life of a recording.
#[derive(Debug)]
pub struct SleepAssertion {
    id: u32,
}

impl Drop for SleepAssertion {
    fn drop(&mut self) {
        // SAFETY: `id` came from a successful `IOPMAssertionCreateWithName` and is released exactly once.
        let rc = unsafe { IOPMAssertionRelease(self.id) };
        if rc == IO_RETURN_SUCCESS {
            tracing::info!(id = self.id, "power: idle-sleep assertion released");
        } else {
            tracing::warn!(id = self.id, rc, "power: IOPMAssertionRelease failed");
        }
    }
}

/// Prevents idle system sleep until the returned guard drops. `reason` shows in `pmset -g assertions`.
///
/// `platform_stub::power::prevent_idle_sleep` is the no-op twin, so callers use `crate::platform::power`.
pub fn prevent_idle_sleep(reason: &str) -> crate::Result<SleepAssertion> {
    let kind = CFString::from_static_str(ASSERTION_PREVENT_IDLE_SYSTEM_SLEEP);
    let name = CFString::from_str(reason);
    let mut id: u32 = 0;
    // SAFETY: both strings are valid CFStrings for the duration of the call and `id` is a valid out-pointer.
    let rc = unsafe { IOPMAssertionCreateWithName(&kind, IOPM_ASSERTION_LEVEL_ON, &name, &mut id) };
    if rc != IO_RETURN_SUCCESS {
        tracing::warn!(rc, reason, "power: IOPMAssertionCreateWithName failed");
        return Err(crate::Error::Internal(format!(
            "IOPMAssertionCreateWithName failed: 0x{rc:08x}"
        )));
    }
    tracing::info!(id, reason, "power: idle-sleep assertion taken");
    Ok(SleepAssertion { id })
}
