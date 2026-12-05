//! `meetings-mcp install <client>`: connects a client to this server through the client's own supported path.
//!
//! - **claude-code** runs `claude mcp add --scope user meetings -- <this binary>`.
//! - **claude-desktop** writes a `.mcpb` extension (a zip with a manifest and the server) and opens it, so Claude
//!   Desktop shows its own install dialog. Nothing is written into Claude's configuration files from here.
//! - **print** shows the settings for any other client.
//!
//! The extension starts the `meetings-mcp` inside the app when it is still there, so it stays current when the app
//! updates, and falls back to the copy packed into the extension.

use std::io::Write as _;
use std::process::{Command as Process, ExitCode};

use camino::{Utf8Path, Utf8PathBuf};
use flate2::Compression;
use flate2::write::DeflateEncoder;
use serde::Serialize;

use crate::{Args, Command, InstallTarget};

/// Name the server is registered under in every client.
pub const SERVER_NAME: &str = "meetings";
/// Overrides the `claude` executable (tests).
pub const ENV_CLAUDE_BIN: &str = "MT_CLAUDE_BIN";
pub const MCPB_FILE: &str = "meetings-tracker.mcpb";
const ICON_PNG: &[u8] = include_bytes!("../../../apps/desktop/src-tauri/icons/icon.png");

/// What `install` did, also printed as one JSON line with `--json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstallOutcome {
    pub ok: bool,
    /// "claude-code", "claude-desktop" or "print".
    pub target: &'static str,
    /// One or two plain sentences for the user.
    pub message: String,
    /// The command to run by hand when `ok` is false, or the command that was run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The extension file that was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// Quotes `s` for a POSIX shell when it needs it.
pub(crate) fn sh_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:@%+,".contains(&b));
    if safe {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn shell_line(argv: &[String]) -> String {
    argv.iter()
        .map(|a| sh_quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The arguments this server is started with: `--root <dir>` only when one was given to `install`.
fn server_args(root: Option<&Utf8Path>) -> Vec<String> {
    match root {
        Some(r) => vec!["--root".to_owned(), r.to_string()],
        None => Vec::new(),
    }
}

/// `claude mcp add --transport stdio --scope user meetings -- <exe> [--root <dir>]`, without the leading `claude`.
pub(crate) fn claude_add_args(exe: &Utf8Path, root: Option<&Utf8Path>) -> Vec<String> {
    let mut v: Vec<String> = [
        "mcp",
        "add",
        "--transport",
        "stdio",
        "--scope",
        "user",
        SERVER_NAME,
        "--",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    v.push(exe.to_string());
    v.extend(server_args(root));
    v
}

fn claude_remove_args() -> Vec<String> {
    ["mcp", "remove", "--scope", "user", SERVER_NAME]
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

/// The `claude` executable: `$MT_CLAUDE_BIN`, then `PATH`, then the places its installers use.
pub(crate) fn find_claude() -> Option<Utf8PathBuf> {
    if let Ok(p) = std::env::var(ENV_CLAUDE_BIN)
        && !p.trim().is_empty()
    {
        let p = Utf8PathBuf::from(p.trim());
        return p.is_file().then_some(p);
    }
    let mut dirs: Vec<Utf8PathBuf> = std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|d| !d.is_empty())
        .map(Utf8PathBuf::from)
        .collect();
    if let Ok(home) = std::env::var("HOME") {
        let home = Utf8PathBuf::from(home);
        dirs.push(home.join(".claude/local"));
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".npm-global/bin"));
    }
    dirs.push("/opt/homebrew/bin".into());
    dirs.push("/usr/local/bin".into());
    dirs.into_iter()
        .map(|d| d.join("claude"))
        .find(|p| p.is_file())
}

/// Registers (or with `remove`, unregisters) the server with Claude Code.
pub(crate) fn install_claude_code(
    exe: &Utf8Path,
    root: Option<&Utf8Path>,
    remove: bool,
    dry_run: bool,
) -> InstallOutcome {
    let add = claude_add_args(exe, root);
    let remove_args = claude_remove_args();
    let by_hand = format!(
        "claude {}",
        shell_line(if remove { &remove_args } else { &add })
    );
    let outcome = |ok: bool, message: String| InstallOutcome {
        ok,
        target: "claude-code",
        message,
        command: Some(by_hand.clone()),
        path: None,
    };
    if dry_run {
        return outcome(
            true,
            "Dry run: this is the command that would be run.".to_owned(),
        );
    }
    let Some(claude) = find_claude() else {
        return outcome(
            false,
            "The `claude` command was not found. Install Claude Code, or run the command yourself in a terminal where `claude` works.".to_owned(),
        );
    };
    let run = |args: &[String]| Process::new(claude.as_std_path()).args(args).output();
    // Replace an older registration so the path and arguments are current. A missing one is not an error.
    let removed = run(&claude_remove_args());
    if remove {
        return match removed {
            Ok(out) if out.status.success() => outcome(
                true,
                "Removed the meetings server from Claude Code.".to_owned(),
            ),
            Ok(out) => outcome(
                false,
                format!(
                    "Claude Code did not remove it: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            ),
            Err(e) => outcome(false, format!("Could not run {claude}: {e}")),
        };
    }
    match run(&add) {
        Ok(out) if out.status.success() => outcome(
            true,
            "Added to Claude Code for every project. Start a new Claude Code session and ask about your meetings; /mcp shows the connection.".to_owned(),
        ),
        Ok(out) => outcome(
            false,
            format!(
                "Claude Code refused the registration: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        ),
        Err(e) => outcome(false, format!("Could not run {claude}: {e}")),
    }
}

/// One file of a zip archive.
pub(crate) struct ZipEntry<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
    /// Unix permission bits, e.g. `0o755`.
    pub mode: u32,
}

/// A deflate zip with Unix permissions (what `.mcpb` is). Timestamps are fixed so the same input gives the same file.
pub(crate) fn write_zip(entries: &[ZipEntry<'_>]) -> std::io::Result<Vec<u8>> {
    const DOS_TIME: u16 = 0;
    const DOS_DATE: u16 = (46 << 9) | (1 << 5) | 1; // 2026-01-01
    let too_big =
        || std::io::Error::new(std::io::ErrorKind::InvalidInput, "file too large for a zip");
    let mut out = Vec::new();
    let mut central = Vec::new();
    for e in entries {
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(e.data)?;
        let packed = enc.finish()?;
        let crc = crc32fast::hash(e.data);
        let (packed_len, raw_len, offset, name_len) = (
            u32::try_from(packed.len()).map_err(|_| too_big())?,
            u32::try_from(e.data.len()).map_err(|_| too_big())?,
            u32::try_from(out.len()).map_err(|_| too_big())?,
            u16::try_from(e.name.len()).map_err(|_| too_big())?,
        );
        // Local file header.
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 names
        out.extend_from_slice(&8u16.to_le_bytes()); // deflate
        out.extend_from_slice(&DOS_TIME.to_le_bytes());
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&packed_len.to_le_bytes());
        out.extend_from_slice(&raw_len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(e.name.as_bytes());
        out.extend_from_slice(&packed);
        // Central directory entry.
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&0x031eu16.to_le_bytes()); // made by: Unix, 3.0
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&8u16.to_le_bytes());
        central.extend_from_slice(&DOS_TIME.to_le_bytes());
        central.extend_from_slice(&DOS_DATE.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&packed_len.to_le_bytes());
        central.extend_from_slice(&raw_len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&[0u8; 8]); // extra, comment, disk, internal attrs
        central.extend_from_slice(&((0o100_000 | e.mode) << 16).to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(e.name.as_bytes());
    }
    let (count, central_len, central_at) = (
        u16::try_from(entries.len()).map_err(|_| too_big())?,
        u32::try_from(central.len()).map_err(|_| too_big())?,
        u32::try_from(out.len()).map_err(|_| too_big())?,
    );
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&central_len.to_le_bytes());
    out.extend_from_slice(&central_at.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

/// The first sentence of a tool description, for the extension's tool list.
fn first_sentence(text: &str) -> String {
    match text.find(". ") {
        Some(i) => text[..=i].to_owned(),
        None => text.to_owned(),
    }
}

/// `manifest.json` of the extension.
pub(crate) fn manifest(tools: &[(String, String)]) -> serde_json::Value {
    serde_json::json!({
        "manifest_version": "0.3",
        "name": "meetings-tracker",
        "display_name": "Meetings Tracker",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Read the meetings recorded on this Mac by Meetings Tracker: transcripts, speakers and screen snapshots.",
        "long_description": "Gives Claude read-only access to the meetings Meetings Tracker recorded on this Mac. Claude can list and search meetings, read transcripts with speaker names and times, look at the screen snapshots taken during a call, and pull out the lines where commitments, deadlines and decisions were voiced. Nothing leaves this Mac except what Claude reads into the conversation. The Meetings Tracker app must have recorded at least one meeting.",
        "author": { "name": "Meetings Tracker" },
        "icon": "icon.png",
        "server": {
            "type": "binary",
            "entry_point": "server/meetings-mcp",
            "mcp_config": {
                "command": "${__dirname}/server/meetings-mcp",
                "args": [],
                "env": {
                    "MT_STORAGE_ROOT": "${user_config.storage_folder}",
                    "RUST_LOG": "info"
                }
            }
        },
        "user_config": {
            "storage_folder": {
                "type": "directory",
                "title": "Meetings folder",
                "description": "Leave empty to use the folder set in Meetings Tracker (Settings > Storage). Set it only if you keep meetings somewhere else.",
                "required": false
            }
        },
        "tools": tools
            .iter()
            .map(|(name, description)| serde_json::json!({ "name": name, "description": first_sentence(description) }))
            .collect::<Vec<_>>(),
        "tools_generated": false,
        "prompts_generated": true,
        "keywords": ["meetings", "transcripts", "notes"],
        "license": "MIT",
        "compatibility": { "platforms": ["darwin", "linux"] }
    })
}

/// The launcher that is the extension's entry point.
pub(crate) fn launcher(app_binary: &Utf8Path) -> String {
    format!(
        "#!/bin/sh\n\
         # Starts the meetings-mcp that ships inside Meetings Tracker, so this extension stays current when the app\n\
         # updates, and falls back to the copy packed with the extension.\n\
         case \"${{MT_STORAGE_ROOT:-}}\" in ''|'${{'*) unset MT_STORAGE_ROOT ;; esac\n\
         APP_BIN={}\n\
         if [ -x \"$APP_BIN\" ]; then exec \"$APP_BIN\" \"$@\"; fi\n\
         exec \"$(dirname \"$0\")/meetings-mcp-bundled\" \"$@\"\n",
        sh_quote(app_binary.as_str())
    )
}

/// The bytes of the `.mcpb` for the server binary at `exe`.
pub(crate) fn build_mcpb(exe: &Utf8Path, tools: &[(String, String)]) -> anyhow::Result<Vec<u8>> {
    let binary = std::fs::read(exe).map_err(|e| anyhow::anyhow!("cannot read {exe}: {e}"))?;
    let manifest = serde_json::to_vec_pretty(&manifest(tools))?;
    let launcher = launcher(exe);
    Ok(write_zip(&[
        ZipEntry {
            name: "manifest.json",
            data: &manifest,
            mode: 0o644,
        },
        ZipEntry {
            name: "icon.png",
            data: ICON_PNG,
            mode: 0o644,
        },
        ZipEntry {
            name: "server/meetings-mcp",
            data: launcher.as_bytes(),
            mode: 0o755,
        },
        ZipEntry {
            name: "server/meetings-mcp-bundled",
            data: &binary,
            mode: 0o755,
        },
    ])?)
}

/// Name and description of every tool, sorted by name.
fn tool_list() -> Vec<(String, String)> {
    let Ok(server) = crate::server::MeetingsServer::open(Utf8PathBuf::from("/nonexistent")) else {
        return Vec::new();
    };
    let mut tools: Vec<(String, String)> = server
        .tools()
        .into_iter()
        .map(|t| {
            (
                t.name.to_string(),
                t.description.map(|d| d.to_string()).unwrap_or_default(),
            )
        })
        .collect();
    tools.sort();
    tools
}

/// Writes the extension and, unless `no_open`, hands it to the system to open (Claude Desktop on a Mac).
pub(crate) fn install_claude_desktop(
    exe: &Utf8Path,
    output: &Utf8Path,
    no_open: bool,
    dry_run: bool,
) -> InstallOutcome {
    let outcome = |ok: bool, message: String| InstallOutcome {
        ok,
        target: "claude-desktop",
        message,
        command: None,
        path: Some(output.to_string()),
    };
    if dry_run {
        return outcome(
            true,
            format!("Dry run: the extension would be written to {output}."),
        );
    }
    let written = build_mcpb(exe, &tool_list()).and_then(|bytes| {
        if let Some(dir) = output.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(output, bytes)?;
        Ok(())
    });
    if let Err(e) = written {
        return outcome(
            false,
            format!("Could not write the extension to {output}: {e}"),
        );
    }
    if no_open {
        return outcome(
            true,
            "Extension written. Open it with Claude Desktop (double-click it, or Settings > Extensions > Advanced settings > Install Extension).".to_owned(),
        );
    }
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    match Process::new(opener).arg(output.as_std_path()).status() {
        Ok(s) if s.success() => outcome(
            true,
            "Claude Desktop should now show an install dialog for Meetings Tracker. Choose Install, then start a new chat.".to_owned(),
        ),
        _ => outcome(
            false,
            "The extension was written but could not be opened. Is Claude Desktop installed? Double-click the file, or use Settings > Extensions > Advanced settings > Install Extension in Claude Desktop.".to_owned(),
        ),
    }
}

/// Settings for any other client.
pub(crate) fn print_settings(exe: &Utf8Path, root: Option<&Utf8Path>) -> InstallOutcome {
    let json = serde_json::json!({
        "mcpServers": {
            SERVER_NAME: { "command": exe.as_str(), "args": server_args(root), "env": { "RUST_LOG": "info" } }
        }
    });
    let message = format!(
        "Stdio (most clients), as a config entry:\n{}\n\nClaude Code:\n  claude {}\n\nHTTP (clients that cannot start a program):\n  start:   {} --http\n  address: http://127.0.0.1:{}{}\n  header:  Authorization: Bearer <output of `{} token`>",
        serde_json::to_string_pretty(&json).unwrap_or_default(),
        shell_line(&claude_add_args(exe, root)),
        sh_quote(exe.as_str()),
        crate::http::DEFAULT_PORT,
        crate::http::MCP_PATH,
        sh_quote(exe.as_str()),
    );
    InstallOutcome {
        ok: true,
        target: "print",
        message,
        command: None,
        path: None,
    }
}

/// This executable's path.
fn current_exe() -> anyhow::Result<Utf8PathBuf> {
    let exe = std::env::current_exe()?;
    Utf8PathBuf::from_path_buf(exe).map_err(|p| anyhow::anyhow!("{} is not UTF-8", p.display()))
}

/// Runs `install` and prints the outcome (plain text, or one JSON line with `--json`). Exit code 1 when it failed.
pub fn run(args: &Args) -> ExitCode {
    let Some(Command::Install {
        target,
        remove,
        dry_run,
        no_open,
        json,
        output,
    }) = &args.command
    else {
        return ExitCode::FAILURE;
    };
    let exe = match current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("meetings-mcp: cannot find this program's own path: {e}");
            return ExitCode::FAILURE;
        }
    };
    let root = args.root.as_deref();
    let outcome = match target {
        InstallTarget::ClaudeCode => install_claude_code(&exe, root, *remove, *dry_run),
        InstallTarget::ClaudeDesktop => {
            let output = match output {
                Some(o) => o.clone(),
                None => match crate::support_dir() {
                    Ok(dir) => dir.join(crate::http::MCP_DIR).join(MCPB_FILE),
                    Err(e) => {
                        eprintln!("meetings-mcp: cannot find the app's support folder: {e}");
                        return ExitCode::FAILURE;
                    }
                },
            };
            install_claude_desktop(&exe, &output, *no_open, *dry_run)
        }
        InstallTarget::Print => print_settings(&exe, root),
    };
    tracing::info!(target = outcome.target, ok = outcome.ok, "install");
    if *json {
        println!("{}", serde_json::to_string(&outcome).unwrap_or_default());
    } else {
        println!("{}", outcome.message);
        if let Some(path) = &outcome.path {
            println!("File: {path}");
        }
        if let Some(command) = &outcome.command {
            println!("Command: {command}");
        }
    }
    if outcome.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quoting() {
        assert_eq!(sh_quote("/usr/bin/meetings-mcp"), "/usr/bin/meetings-mcp");
        assert_eq!(
            sh_quote("/Applications/Meetings Tracker.app/x"),
            "'/Applications/Meetings Tracker.app/x'"
        );
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
        assert_eq!(sh_quote(""), "''");
    }

    #[test]
    fn claude_code_command_line() {
        let exe = Utf8Path::new("/Applications/Meetings Tracker.app/Contents/MacOS/meetings-mcp");
        let out = install_claude_code(exe, Some(Utf8Path::new("/data/m")), false, true);
        assert!(out.ok);
        assert_eq!(
            out.command.as_deref(),
            Some(
                "claude mcp add --transport stdio --scope user meetings -- '/Applications/Meetings Tracker.app/Contents/MacOS/meetings-mcp' --root /data/m"
            )
        );
        let out = install_claude_code(exe, None, true, true);
        assert_eq!(
            out.command.as_deref(),
            Some("claude mcp remove --scope user meetings")
        );
    }

    /// Reads a zip written by `write_zip` back: `(name, mode, bytes)` per entry.
    fn read_zip(zip: &[u8]) -> Vec<(String, u32, Vec<u8>)> {
        use std::io::Read as _;
        let u16_at = |i: usize| usize::from(u16::from_le_bytes([zip[i], zip[i + 1]]));
        let u32_at = |i: usize| u32::from_le_bytes([zip[i], zip[i + 1], zip[i + 2], zip[i + 3]]);
        let end = zip.len() - 22;
        assert_eq!(u32_at(end), 0x0605_4b50);
        let count = u16_at(end + 10);
        let mut at = u32_at(end + 16) as usize;
        let mut out = Vec::new();
        for _ in 0..count {
            assert_eq!(u32_at(at), 0x0201_4b50);
            let (crc, packed, raw, name_len) = (
                u32_at(at + 16),
                u32_at(at + 20) as usize,
                u32_at(at + 24) as usize,
                u16_at(at + 28),
            );
            let mode = (u32_at(at + 38) >> 16) & 0o777;
            let local = u32_at(at + 42) as usize;
            let name = String::from_utf8(zip[at + 46..at + 46 + name_len].to_vec()).expect("name");
            let data_at = local + 30 + u16_at(local + 26) + u16_at(local + 28);
            let mut data = Vec::new();
            flate2::read::DeflateDecoder::new(&zip[data_at..data_at + packed])
                .read_to_end(&mut data)
                .expect("inflate");
            assert_eq!(data.len(), raw);
            assert_eq!(crc32fast::hash(&data), crc);
            out.push((name, mode, data));
            at += 46 + name_len;
        }
        out
    }

    #[test]
    fn the_extension_holds_a_manifest_a_launcher_and_the_binary() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = Utf8Path::from_path(dir.path())
            .expect("utf8")
            .join("My App/meetings-mcp");
        std::fs::create_dir_all(exe.parent().expect("parent")).expect("mkdir");
        std::fs::write(&exe, b"\x7fELF fake binary").expect("write");
        let tools = vec![(
            "list_meetings".to_owned(),
            "List meetings. Each entry has an id.".to_owned(),
        )];
        let zip = build_mcpb(&exe, &tools).expect("mcpb");
        assert_eq!(
            build_mcpb(&exe, &tools).expect("again"),
            zip,
            "deterministic"
        );
        let entries = read_zip(&zip);
        let names: Vec<(&str, u32)> = entries.iter().map(|(n, m, _)| (n.as_str(), *m)).collect();
        assert_eq!(
            names,
            [
                ("manifest.json", 0o644),
                ("icon.png", 0o644),
                ("server/meetings-mcp", 0o755),
                ("server/meetings-mcp-bundled", 0o755)
            ]
        );
        let manifest: serde_json::Value = serde_json::from_slice(&entries[0].2).expect("json");
        assert_eq!(manifest["server"]["type"], "binary");
        assert_eq!(manifest["server"]["entry_point"], "server/meetings-mcp");
        assert_eq!(manifest["tools"][0]["description"], "List meetings.");
        assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
        assert!(entries[1].2.starts_with(b"\x89PNG"));
        let script = String::from_utf8(entries[2].2.clone()).expect("utf8");
        assert!(script.starts_with("#!/bin/sh\n"));
        assert!(script.contains(&format!("APP_BIN='{exe}'")), "{script}");
        assert_eq!(entries[3].2, b"\x7fELF fake binary");
    }

    #[test]
    fn the_manifest_lists_every_tool() {
        let tools = tool_list();
        assert_eq!(
            tools.len(),
            crate::server::MeetingsServer::tool_names().len()
        );
        let m = manifest(&tools);
        for t in m["tools"].as_array().expect("tools") {
            let d = t["description"].as_str().expect("description");
            assert!(d.ends_with('.') && d.len() < 400, "{d}");
        }
    }

    #[test]
    fn print_shows_all_three_ways() {
        let out = print_settings(Utf8Path::new("/opt/x/meetings-mcp"), None);
        assert!(out.message.contains("\"command\": \"/opt/x/meetings-mcp\""));
        assert!(out.message.contains(
            "claude mcp add --transport stdio --scope user meetings -- /opt/x/meetings-mcp"
        ));
        assert!(out.message.contains("http://127.0.0.1:8737/mcp"));
    }
}
