//! macOS-only platform layer (BACKEND-SPEC 1.6). Owned by WP7: thin objc2 wrappers with exactly the signatures
//! of `platform_stub` (the Linux stand-in), which is the compile-checked reference for this API.

pub mod alert;
pub mod appearance;
pub mod displays;
pub mod power;
pub mod process;
pub mod recycle;
pub mod tcc;
