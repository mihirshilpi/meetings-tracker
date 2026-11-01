//! `mt-doctor`: prints sidecar resolution, model presence, permissions and index health as one JSON report
//! (WP5, BACKEND-SPEC 6.5 / 8.5). Used by `scripts/dev-check.sh` and the Settings "Diagnostics" button.
//!
//! Exit status: 0 when the report was produced and the index is healthy (or absent), 1 when the index is
//! unreadable, 2 when the app paths cannot be resolved.

use app_lib::permissions::TccReading;
use camino::Utf8PathBuf;
use mt_core::index::Index;
use mt_core::paths::{AppPaths, SidecarPaths};
use mt_core::settings::Settings;
use serde_json::{Value, json};

fn exe_dir() -> Utf8PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
        .and_then(|p| Utf8PathBuf::from_path_buf(p).ok())
        .unwrap_or_else(|| Utf8PathBuf::from("."))
}

/// `(json, healthy)` for the index at `paths.db_path`, opened read-only.
fn index_report(paths: &AppPaths) -> (Value, bool) {
    if !paths.db_path.exists() {
        return (json!({ "path": paths.db_path, "present": false }), true);
    }
    let idx = match Index::open_ro(&paths.db_path) {
        Ok(i) => i,
        Err(e) => {
            return (
                json!({ "path": paths.db_path, "present": true, "ok": false, "error": e.to_string() }),
                false,
            );
        }
    };
    let check: Result<String, _> = idx
        .connection()
        .query_row("PRAGMA quick_check", [], |r| r.get(0));
    let counts = idx.count_and_bytes();
    let ok = matches!(check.as_deref(), Ok("ok")) && counts.is_ok();
    let (meetings, bytes) = counts.unwrap_or((0, 0));
    (
        json!({
            "path": paths.db_path,
            "present": true,
            "ok": ok,
            "quick_check": check.unwrap_or_else(|e| e.to_string()),
            "meetings": meetings,
            "bytes": bytes,
        }),
        ok,
    )
}

fn main() {
    let base = match AppPaths::discover() {
        Ok(p) => p,
        Err(e) => {
            println!(
                "{}",
                json!({ "ok": false, "error": format!("app paths: {e}") })
            );
            std::process::exit(2);
        }
    };
    let settings = Settings::load_or_default(&base);
    let paths = match &settings {
        Ok(s) => base
            .clone()
            .with_storage_root(Utf8PathBuf::from(&s.storage_location)),
        Err(_) => base.clone(),
    };

    let sidecars = SidecarPaths::discover(&exe_dir());
    let sidecar_rows: Vec<Value> = sidecars
        .resolve_all()
        .into_iter()
        .map(|(name, path)| json!({ "name": name, "found": path.is_some(), "path": path }))
        .collect();

    let models = paths.model_paths();
    let tcc = TccReading::now();
    let (index, index_ok) = index_report(&paths);

    let report = json!({
        "ok": index_ok,
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "paths": {
            "support_dir": paths.support_dir,
            "storage_root": paths.storage_root,
            "logs_dir": paths.logs_dir,
            "models_dir": paths.models_dir,
        },
        "settings": match &settings {
            Ok(s) => json!({ "ok": true, "engine": s.effective_engine(), "diarize": s.diarize }),
            Err(e) => json!({ "ok": false, "error": e.to_string() }),
        },
        "sidecars": sidecar_rows,
        "models": {
            "orukeet_installed": models.orukeet_installed(),
            "speaker_models_installed": models.speaker_models_installed(),
        },
        "permissions": {
            "microphone": tcc.microphone,
            "screen": tcc.screen_preflight,
            "accessibility": tcc.accessibility,
        },
        "index": index,
    });
    match serde_json::to_string_pretty(&report) {
        Ok(s) => println!("{s}"),
        Err(e) => println!("{{\"ok\":false,\"error\":\"{e}\"}}"),
    }
    if !index_ok {
        std::process::exit(1);
    }
}
