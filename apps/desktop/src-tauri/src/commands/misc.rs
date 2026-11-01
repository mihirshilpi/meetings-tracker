//! Window/report/log commands (UI-SPEC 10.3; frontend-gaps "Backend needs").

use camino::Utf8PathBuf;
use mt_core::ids::MeetingId;
use mt_core::ipc::*;
use serde::Serialize;
use tauri::{AppHandle, State};

use super::CmdResult;
use crate::state::AppState;

#[tauri::command]
pub async fn show_main_window(app: AppHandle, meeting_id: Option<MeetingId>) -> CmdResult<()> {
    match meeting_id {
        Some(id) => crate::windows::open_meeting(&app, id, None),
        None => crate::windows::show_main(&app)?,
    }
    Ok(())
}

#[tauri::command]
pub async fn report_issue(app: AppHandle, code: ProblemCode) -> CmdResult<()> {
    crate::state::report_issue(&app, code)?;
    Ok(())
}

#[tauri::command]
pub async fn open_logs(app: AppHandle, _state: State<'_, AppState>) -> CmdResult<()> {
    crate::state::open_logs(&app)?;
    Ok(())
}

/// True when `path` is inside one of `roots` after resolving `..` and symlinks (a missing path is refused).
pub fn path_allowed(path: &std::path::Path, roots: &[Utf8PathBuf]) -> bool {
    let Ok(p) = std::fs::canonicalize(path) else {
        return false;
    };
    roots.iter().any(|r| {
        std::fs::canonicalize(r.as_std_path())
            .map(|r| p.starts_with(r))
            .unwrap_or(false)
    })
}

/// Reveals a path in Finder; only paths under the storage root or the logs folder (`{code: "io"}` otherwise).
#[tauri::command]
pub async fn reveal_path(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> CmdResult<()> {
    let roots = {
        let p = state.paths.read();
        vec![p.storage_root.clone(), p.logs_dir.clone()]
    };
    let target = std::path::PathBuf::from(&path);
    if !path_allowed(&target, &roots) {
        tracing::warn!(path, "reveal_path refused");
        return Err(crate::Error::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "only the storage and logs folders can be revealed",
        ))
        .into());
    }
    let utf8 = Utf8PathBuf::from(path);
    super::library::reveal(&app, &utf8)?;
    Ok(())
}

/// `get_app_info` result.
#[derive(Debug, Clone, Serialize)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    /// Short git commit of the build, when known.
    pub build: Option<String>,
}

#[tauri::command]
pub async fn get_app_info(app: AppHandle) -> CmdResult<AppInfo> {
    let info = app.package_info();
    Ok(AppInfo {
        name: info.name.clone(),
        version: info.version.to_string(),
        build: option_env!("MT_GIT_COMMIT")
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    })
}

#[tauri::command]
pub async fn open_settings(app: AppHandle, pane: Option<String>) -> CmdResult<()> {
    crate::windows::show_settings(&app, pane.as_deref())?;
    Ok(())
}

#[tauri::command]
pub async fn open_onboarding(app: AppHandle) -> CmdResult<()> {
    crate::windows::show_onboarding(&app)?;
    Ok(())
}

#[tauri::command]
pub async fn close_onboarding(app: AppHandle) -> CmdResult<()> {
    crate::windows::close_onboarding(&app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_is_confined() {
        let d = tempfile::tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        let inside = root.join("meetings");
        std::fs::create_dir_all(&inside).expect("mkdir");
        assert!(path_allowed(
            inside.as_std_path(),
            std::slice::from_ref(&root)
        ));
        assert!(!path_allowed(
            inside.join("..").join("..").as_std_path(),
            std::slice::from_ref(&root)
        ));
        assert!(!path_allowed(std::path::Path::new("/etc"), &[root]));
    }
}
