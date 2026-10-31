//! `get_appearance` and `system://appearance` (macOS via `platform::appearance`, defaults elsewhere).

use mt_core::ipc::Appearance;

pub fn current() -> Appearance {
    crate::platform::appearance::current()
}
