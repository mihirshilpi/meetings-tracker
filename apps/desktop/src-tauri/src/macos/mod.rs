//! macOS-only platform layer (BACKEND-SPEC 1.6). Owned by WP7: thin objc2 wrappers with exactly the signatures
//! of `platform_stub` (the Linux stand-in), which is the compile-checked reference for this API.
//!
//! [`power::prevent_idle_sleep`] / [`power::SleepAssertion`] and [`process::bundle_id_for_pid`] have no-op twins in
//! `platform_stub`, so callers use them through `crate::platform` on every target.
//!
//! Threading: everything except [`alert::confirm_sheet`] (which hops to the main thread itself) is callable from
//! any thread. Notification callbacks ([`power::register`], [`appearance::watch`]) run on the main thread.

pub mod alert;
pub mod appearance;
pub mod displays;
pub mod power;
pub mod process;
pub mod recycle;
pub mod tcc;
#[cfg(feature = "desktop")]
pub mod titlebar;
pub(crate) mod util;
