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

/// `meetings-mcp install` budget (`claude mcp add` starts Node, which can be slow on a cold start).
const INSTALL_TIMEOUT: Duration = Duration::from_secs(60);

/// Result of `install_mcp`: the JSON line of `meetings-mcp install <client> --json`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct McpInstall {
    pub ok: bool,
    /// "claude-code" or "claude-desktop".
    pub target: String,
    /// One or two plain sentences for the user.
    pub message: String,
    /// The command to run by hand when `ok` is false, or the command that was run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The extension file that was written (Claude Desktop).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// Parses the last JSON object line of `meetings-mcp install … --json` output.
pub fn parse_install(stdout: &str) -> Option<McpInstall> {
    stdout
        .lines()
        .rev()
        .map(str::trim)
        .filter(|l| l.starts_with('{'))
        .find_map(|l| serde_json::from_str::<McpInstall>(l).ok())
}

/// One-click connect: runs `meetings-mcp install <target> --json`. `target` is "claude-code" (registers the server
/// with the `claude` CLI for every project) or "claude-desktop" (builds the extension and opens it, so Claude
/// Desktop shows its install sheet). Failures come back as `ok: false` with a sentence for the pane.
#[tauri::command]
pub async fn install_mcp(target: String) -> CmdResult<McpInstall> {
    let fail = |message: String| McpInstall {
        ok: false,
        target: target.clone(),
        message,
        command: None,
        path: None,
    };
    if target != "claude-code" && target != "claude-desktop" {
        return Ok(fail(format!("unknown client {target:?}")));
    }
    let bin = binary_path();
    if !bin.is_file() {
        return Ok(fail(format!("{bin} is missing")));
    }
    let mut cmd = tokio::process::Command::new(bin.as_std_path());
    cmd.arg("install")
        .arg(&target)
        .arg("--json")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = match tokio::time::timeout(INSTALL_TIMEOUT, cmd.output()).await {
        Err(_) => {
            return Ok(fail(
                "meetings-mcp install did not finish within a minute".into(),
            ));
        }
        Ok(Err(e)) => return Ok(fail(format!("could not start meetings-mcp: {e}"))),
        Ok(Ok(o)) => o,
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(match parse_install(&stdout) {
        Some(result) => {
            tracing::info!(%target, ok = result.ok, "meetings-mcp install");
            result
        }
        None => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            tracing::warn!(status = ?out.status, %stderr, "meetings-mcp install printed no result line");
            fail(format!(
                "meetings-mcp exited with {} and no result",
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

/// Claude Desktop's configuration file: `~/Library/Application Support/Claude/claude_desktop_config.json`.
pub fn claude_desktop_config_path() -> Option<Utf8PathBuf> {
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| {
            Utf8PathBuf::from(h)
                .join("Library/Application Support/Claude")
                .join(CLAUDE_DESKTOP_CONFIG)
        })
}

const CLAUDE_DESKTOP_CONFIG: &str = "claude_desktop_config.json";
/// Our key under `mcpServers` (the same name the Copy snippet uses).
const SERVER_KEY: &str = "meetings";

/// True when `config` (the file's text) already points `mcpServers.meetings` at `binary`.
pub fn desktop_config_connected(config: &str, binary: &Utf8Path) -> bool {
    serde_json::from_str::<serde_json::Value>(config)
        .ok()
        .and_then(|v| {
            v.get("mcpServers")?
                .get(SERVER_KEY)?
                .get("command")?
                .as_str()
                .map(|c| c == binary.as_str())
        })
        .unwrap_or(false)
}

/// `existing` with `mcpServers.meetings` set to `binary`; every other key is kept as it was. An empty or missing
/// file becomes a new configuration. A file that is not a JSON object is refused, never overwritten.
pub fn merge_desktop_config(existing: Option<&str>, binary: &Utf8Path) -> Result<String, String> {
    let mut root = match existing.map(str::trim).filter(|s| !s.is_empty()) {
        None => serde_json::json!({}),
        Some(text) => serde_json::from_str::<serde_json::Value>(text)
            .map_err(|e| format!("Claude Desktop's configuration isn't valid JSON ({e})"))?,
    };
    let obj = root
        .as_object_mut()
        .ok_or("Claude Desktop's configuration isn't a JSON object")?;
    let servers = obj
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}));
    let servers = servers
        .as_object_mut()
        .ok_or("mcpServers in Claude Desktop's configuration isn't a JSON object")?;
    servers.insert(
        SERVER_KEY.into(),
        serde_json::json!({ "command": binary.as_str(), "args": [], "env": { "RUST_LOG": "info" } }),
    );
    serde_json::to_string_pretty(&root).map_err(|e| e.to_string())
}

fn desktop_status(path: &Utf8Path, binary: &Utf8Path) -> ClaudeDesktopStatus {
    ClaudeDesktopStatus {
        installed: path.parent().is_some_and(Utf8Path::is_dir),
        connected: std::fs::read_to_string(path)
            .map(|text| desktop_config_connected(&text, binary))
            .unwrap_or(false),
        config_path: path.to_string(),
    }
}

/// Writes our server into the configuration at `path`. The previous file is kept beside it as
/// `claude_desktop_config.json.before-meetings-tracker` the first time, and the write is atomic.
pub fn connect_desktop_at(path: &Utf8Path, binary: &Utf8Path) -> Result<(), String> {
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("couldn't read {path}: {e}")),
    };
    let merged = merge_desktop_config(existing.as_deref(), binary)?;
    if existing.is_some() {
        let backup = Utf8PathBuf::from(format!("{path}.before-meetings-tracker"));
        if !backup.exists() {
            std::fs::copy(path, &backup).map_err(|e| format!("couldn't back up {path}: {e}"))?;
        }
    }
    let tmp = Utf8PathBuf::from(format!("{path}.tmp"));
    std::fs::write(&tmp, merged + "\n").map_err(|e| format!("couldn't write {tmp}: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("couldn't replace {path}: {e}"))
}

#[tauri::command]
pub async fn get_claude_desktop_status(
    _state: State<'_, AppState>,
) -> CmdResult<ClaudeDesktopStatus> {
    let bin = binary_path();
    Ok(match claude_desktop_config_path() {
        Some(path) => super::blocking(move || Ok(desktop_status(&path, &bin))).await?,
        None => ClaudeDesktopStatus {
            installed: false,
            connected: false,
            config_path: String::new(),
        },
    })
}

/// Adds `meetings` to Claude Desktop's MCP servers (other servers and settings are kept). Claude Desktop reads the
/// file when it starts, so the user restarts it afterwards.
#[tauri::command]
pub async fn connect_claude_desktop(_state: State<'_, AppState>) -> CmdResult<ClaudeDesktopStatus> {
    let bin = binary_path();
    let path = claude_desktop_config_path()
        .filter(|p| p.parent().is_some_and(Utf8Path::is_dir))
        .ok_or_else(|| {
            crate::Error::Internal("Claude Desktop isn't installed on this Mac".into())
        })?;
    let status = super::blocking(move || {
        connect_desktop_at(&path, &bin).map_err(crate::Error::Internal)?;
        Ok(desktop_status(&path, &bin))
    })
    .await?;
    tracing::info!(path = %status.config_path, "meetings-mcp added to Claude Desktop");
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_other_servers_and_settings() {
        let bin = Utf8Path::new("/Applications/X.app/Contents/MacOS/meetings-mcp");
        let existing = r#"{"theme":"dark","mcpServers":{"other":{"command":"/bin/other"},"meetings":{"command":"/old"}}}"#;
        assert!(!desktop_config_connected(existing, bin));
        let merged = merge_desktop_config(Some(existing), bin).expect("merged");
        let v: serde_json::Value = serde_json::from_str(&merged).expect("json");
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["mcpServers"]["other"]["command"], "/bin/other");
        assert_eq!(v["mcpServers"]["meetings"]["command"], bin.as_str());
        assert!(desktop_config_connected(&merged, bin));
    }

    #[test]
    fn merge_starts_a_new_file_and_refuses_a_broken_one() {
        let bin = Utf8Path::new("/x/meetings-mcp");
        for empty in [None, Some(""), Some("  \n")] {
            let merged = merge_desktop_config(empty, bin).expect("merged");
            assert!(desktop_config_connected(&merged, bin));
        }
        assert!(merge_desktop_config(Some("{ not json"), bin).is_err());
        assert!(merge_desktop_config(Some("[]"), bin).is_err());
        assert!(merge_desktop_config(Some(r#"{"mcpServers":[]}"#), bin).is_err());
    }

    #[test]
    fn connect_backs_up_once_and_leaves_a_broken_file_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dir = Utf8Path::from_path(dir.path()).expect("utf8");
        let path = dir.join(CLAUDE_DESKTOP_CONFIG);
        let bin = Utf8Path::new("/x/meetings-mcp");
        assert!(!desktop_status(&path, bin).connected);

        std::fs::write(
            &path,
            r#"{"mcpServers":{"other":{"command":"/bin/other"}}}"#,
        )
        .expect("write");
        connect_desktop_at(&path, bin).expect("connect");
        assert!(desktop_status(&path, bin).connected);
        let backup = format!("{path}.before-meetings-tracker");
        let first = std::fs::read_to_string(&backup).expect("backup");
        assert!(first.contains("/bin/other") && !first.contains("meetings-mcp"));
        connect_desktop_at(&path, bin).expect("again");
        assert_eq!(std::fs::read_to_string(&backup).expect("backup"), first);

        std::fs::write(&path, "{ broken").expect("write");
        assert!(connect_desktop_at(&path, bin).is_err());
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "{ broken");
    }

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

    #[test]
    fn install_line_is_found() {
        let out = "log\n{\"ok\":false,\"target\":\"claude-code\",\"message\":\"Claude Code was not found.\",\"command\":\"claude mcp add x\"}\n";
        let r = parse_install(out).expect("parsed");
        assert!(!r.ok);
        assert_eq!(r.target, "claude-code");
        assert_eq!(r.command.as_deref(), Some("claude mcp add x"));
        assert_eq!(r.path, None);
        assert!(parse_install("{\"ok\":true}").is_none());
    }
}
