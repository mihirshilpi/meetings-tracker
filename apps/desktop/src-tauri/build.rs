fn main() {
    // tauri-build requires the `tauri` dependency, which only the `desktop` feature pulls in (BACKEND-SPEC 7.5:
    // `cargo test -p app --no-default-features` builds the pure logic on Linux).
    if std::env::var_os("CARGO_FEATURE_DESKTOP").is_some() {
        tauri_build::build()
    }
}
