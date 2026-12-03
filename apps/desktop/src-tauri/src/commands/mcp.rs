//! Connect-to-Claude commands (UI-SPEC 10.2; frontend-gaps `reinstall_mcp`).

use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use mt_core::ipc::*;
use mt_core::paths::BIN_MEETINGS_MCP;
use tauri::{AppHandle, Manager, State};

use super::CmdResult;
use crate::state::AppState;

/// `meetings-mcp --check` budget.
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// The `meetings-mcp` binary: beside the app executable (inside the bundle: `Contents/MacOS`).
pub fn binary_path() -> Utf8PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
        .and_then(|p| Utf8PathBuf::from_path_buf(p).ok())
        .unwrap_or_else(|| Utf8PathBuf::from("."))
        .join(BIN_MEETINGS_MCP)
}

/// `McpConfig` for `binary` (research/rmcp-server.md 9 snippet; Claude Code one-liner).
pub fn mcp_config(binary: &Utf8Path) -> McpConfig {
    let desktop = serde_json::json!({
        "mcpServers": {
            "meetings": {
                "command": binary.as_str(),
                "args": [],
                "env": { "RUST_LOG": "info" }
            }
        }
    });
    McpConfig {
        desktop_json: serde_json::to_string_pretty(&desktop).unwrap_or_default(),
        code_command: format!(
            "claude mcp add --transport stdio --scope user meetings -- \"{}\"",
            binary
        ),
        binary_path: binary.to_string(),
        binary_present: binary.is_file(),
    }
}

/// Parses the last JSON object line of `meetings-mcp --check` output.
pub fn parse_check(stdout: &str) -> Option<McpCheck> {
    stdout
        .lines()
        .rev()
        .map(str::trim)
        .filter(|l| l.starts_with('{'))
        .find_map(|l| serde_json::from_str::<McpCheck>(l).ok())
}

#[tauri::command]
pub async fn get_mcp_config(_state: State<'_, AppState>) -> CmdResult<McpConfig> {
    Ok(mcp_config(&binary_path()))
}

/// Spawns `meetings-mcp --check` (10 s timeout) and parses its JSON line.
#[tauri::command]
pub async fn check_mcp(state: State<'_, AppState>) -> CmdResult<McpCheck> {
    let bin = binary_path();
    let fail = |error: String| McpCheck {
        ok: false,
        version: None,
        meetings: None,
        error: Some(error),
    };
    if !bin.is_file() {
        return Ok(fail(format!("{bin} is missing")));
    }
    let root = state.paths.read().storage_root.clone();
    let mut cmd = tokio::process::Command::new(bin.as_std_path());
    cmd.arg("--root")
        .arg(root.as_str())
        .arg("--check")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = match tokio::time::timeout(CHECK_TIMEOUT, cmd.output()).await {
        Err(_) => return Ok(fail("meetings-mcp --check timed out after 10 s".into())),
        Ok(Err(e)) => return Ok(fail(format!("could not start meetings-mcp: {e}"))),
        Ok(Ok(o)) => o,
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(match parse_check(&stdout) {
        Some(c) => c,
        None => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            tracing::warn!(status = ?out.status, %stderr, "meetings-mcp --check printed no status line");
            fail(format!(
                "meetings-mcp exited with {} and no status line",
                out.status
            ))
        }
    })
}

/// Copies `meetings-mcp` from the bundle resources back to `binary_path` (chmod +x) and returns the fresh config.
#[tauri::command]
pub async fn reinstall_mcp(app: AppHandle) -> CmdResult<McpConfig> {
    let dest = binary_path();
    let src = app
        .path()
        .resource_dir()
        .ok()
        .and_then(|d| Utf8PathBuf::from_path_buf(d).ok())
        .map(|d| d.join(BIN_MEETINGS_MCP))
        .filter(|p| p.is_file() && *p != dest)
        .ok_or_else(|| crate::Error::Internal("no meetings-mcp in the app resources".into()))?;
    let dest2 = dest.clone();
    super::blocking(move || {
        let tmp = dest2.with_extension("tmp");
        std::fs::copy(&src, &tmp).map_err(|e| mt_core::Error::Io {
            path: tmp.clone(),
            source: e,
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(
                |e| mt_core::Error::Io {
                    path: tmp.clone(),
                    source: e,
                },
            )?;
        }
        std::fs::rename(&tmp, &dest2).map_err(|e| mt_core::Error::Io {
            path: dest2.clone(),
            source: e,
        })?;
        Ok(())
    })
    .await?;
    tracing::info!(path = %dest, "meetings-mcp reinstalled");
    Ok(mcp_config(&dest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_quotes_the_path() {
        // Not the real /Applications path: the app may be installed on the machine running the tests.
        let c = mcp_config(Utf8Path::new(
            "/nonexistent/Meetings Tracker.app/Contents/MacOS/meetings-mcp",
        ));
        assert!(
            c.code_command
                .ends_with("-- \"/nonexistent/Meetings Tracker.app/Contents/MacOS/meetings-mcp\"")
        );
        let v: serde_json::Value = serde_json::from_str(&c.desktop_json).expect("json");
        assert_eq!(
            v["mcpServers"]["meetings"]["command"],
            "/nonexistent/Meetings Tracker.app/Contents/MacOS/meetings-mcp"
        );
        assert!(!c.binary_present);
    }

    #[test]
    fn check_line_is_found() {
        let out = "starting\n{\"ok\":true,\"version\":\"0.1.0\",\"meetings\":3}\n";
        let c = parse_check(out).expect("parsed");
        assert!(c.ok);
        assert_eq!(c.meetings, Some(3));
        assert!(parse_check("no json").is_none());
    }
}
