fn main() {
    // `get_app_info.build`: the short git commit when the source is a git checkout (absent otherwise).
    println!("cargo:rerun-if-env-changed=MT_GIT_COMMIT");
    if std::env::var_os("MT_GIT_COMMIT").is_none()
        && let Ok(out) = std::process::Command::new("git")
            .args(["rev-parse", "--short", "HEAD"])
            .output()
        && out.status.success()
    {
        let commit = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !commit.is_empty() {
            println!("cargo:rustc-env=MT_GIT_COMMIT={commit}");
        }
    }
    // tauri-build requires the `tauri` dependency, which only the `desktop` feature pulls in (BACKEND-SPEC 7.5:
    // `cargo test -p app --no-default-features` builds the pure logic on Linux).
    if std::env::var_os("CARGO_FEATURE_DESKTOP").is_some() {
        tauri_build::build()
    }
}
