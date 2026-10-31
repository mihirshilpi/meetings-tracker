//! NSWorkspaceWillSleepNotification / DidWakeNotification observer.
use crate::platform_api::PowerEvent;

/// Unregisters on drop.
pub struct PowerObserver;
pub fn register(cb: impl Fn(PowerEvent) + Send + Sync + 'static) -> PowerObserver {
    todo!()
}
