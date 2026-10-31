// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(feature = "desktop")]
    app_lib::run();
    #[cfg(not(feature = "desktop"))]
    eprintln!(
        "app was built without the `desktop` feature; only the pure-logic library is available"
    );
}
