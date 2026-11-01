//! Fake `macos-meeting-observer` (BACKEND-SPEC 7.1): NDJSON on stdout (`hello`, `apps`, `windows`, `roster`,
//! `active_speaker`, `ax_status`, `error`); honours stdin `ax on/off`, `dump`. Timeline in
//! `MT_FAKE_SCRIPT_MEETING_OBSERVER`.
//!
//! Startup follows `native/meeting-observer/README.md`: `hello`, `apps`, one `windows`, `ready`, then the timeline
//! and a `heartbeat` every 5 s (scaled). The timeline is an array of `{"at_ms": N, "emit": {...event...}}` (the event
//! is printed with `v`/`ts` added) and `{"at_ms": N, "exit": code}`. With `--ax-untrusted` (or `--ax off`), roster
//! and active-speaker events from the timeline are suppressed; `--ax-untrusted` also prints the README's
//! `permission_denied`/`accessibility` error plus `ax_status{available:false, reason:"not_trusted"}` (also selected by
//! `MT_FAKE_OBSERVER_AX_UNTRUSTED=1`). EOF on stdin and SIGTERM exit 0.

#[path = "common.rs"]
mod common;

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use clap::Parser;
use serde_json::{Value, json};

/// Environment variable naming the timeline (file path or inline JSON).
const ENV_SCRIPT: &str = "MT_FAKE_SCRIPT_MEETING_OBSERVER";

/// `1`: behave as with `--ax-untrusted`.
const ENV_AX_UNTRUSTED: &str = "MT_FAKE_OBSERVER_AX_UNTRUSTED";

/// Heartbeat period of the real helper.
const HEARTBEAT_MS: u64 = 5_000;

#[derive(Parser, Debug)]
#[command(name = "macos-meeting-observer")]
struct Cli {
    #[arg(long, value_delimiter = ',')]
    bundle_prefixes: Vec<String>,
    #[arg(long)]
    self_pid: Option<u32>,
    #[arg(long, default_value_t = 1000)]
    apps_interval_ms: u64,
    #[arg(long, default_value_t = 1000)]
    windows_interval_ms: u64,
    #[arg(long, default_value_t = 1000)]
    ax_interval_ms: u64,
    #[arg(long, default_value_t = 5000)]
    roster_interval_ms: u64,
    #[arg(long, default_value = "on")]
    ax: String,
    #[arg(long)]
    adapter: Option<String>,
    /// Fake-only: the pid reported for Teams.
    #[arg(long, default_value_t = 4242)]
    teams_pid: u32,
    /// Fake-only: report `ax_status{available:false}`.
    #[arg(long, default_value_t = false)]
    ax_untrusted: bool,
}

/// One timeline entry.
#[derive(Debug, serde::Deserialize)]
struct Step {
    at_ms: u64,
    #[serde(default)]
    emit: Option<Value>,
    #[serde(default)]
    exit: Option<u8>,
}

/// Prints one event with `v` and `ts`. Returns false when stdout is closed.
fn emit(mut ev: Value) -> bool {
    if let Some(obj) = ev.as_object_mut() {
        obj.insert("v".into(), json!(1));
        obj.insert("ts".into(), json!(common::epoch_ms()));
    }
    common::out_line(&ev.to_string())
}

fn main() -> anyhow::Result<ExitCode> {
    let cli = Cli::parse();
    common::install_signal_handlers(false)?;
    let steps: Option<Vec<Step>> = common::load_script(ENV_SCRIPT)?;
    let t0 = Instant::now();
    // The Rust client passes the real argv only, so tests can also select the untrusted path through the env.
    let trusted =
        !(cli.ax_untrusted || std::env::var_os(ENV_AX_UNTRUSTED).is_some_and(|v| v == "1"));
    let ax_on = Arc::new(AtomicBool::new(cli.ax == "on"));
    let eof = Arc::new(AtomicBool::new(false));
    let prefixes = if cli.bundle_prefixes.is_empty() {
        vec!["com.microsoft.teams".to_owned()]
    } else {
        cli.bundle_prefixes.clone()
    };

    let startup = [
        json!({"type": "hello", "version": "0.1.0-fake", "ax_trusted": trusted, "screen_recording": true,
               "bundle_prefixes": prefixes, "adapter_version": "fake", "ax_enabled": ax_on.load(Ordering::SeqCst),
               "pid": std::process::id()}),
        json!({"type": "apps", "apps": [{"bundle_id": "com.microsoft.teams2", "pid": cli.teams_pid,
               "name": "Microsoft Teams", "helper_pids": [cli.teams_pid + 18], "launched_at": common::epoch_ms() - 60_000}]}),
        json!({"type": "windows", "owner_pid": cli.teams_pid, "call_window": null,
               "main_window": {"id": 9001, "title": "Chat | Microsoft Teams", "meeting_name": null,
                               "bounds": {"x": 0, "y": 0, "w": 1440, "h": 900}, "layer": 0, "on_screen": true, "class": "main"},
               "compact_window": null, "popout_windows": [], "presenting_toolbar": null, "sharing": "none", "all": []}),
        json!({"type": "ready", "pid": std::process::id()}),
    ];
    for ev in startup {
        if !emit(ev) {
            return Ok(ExitCode::SUCCESS);
        }
    }
    if !trusted {
        emit(
            json!({"type": "error", "code": "permission_denied", "permission": "accessibility",
                    "message": "Accessibility permission is not granted (fake)"}),
        );
        emit(
            json!({"type": "ax_status", "available": false, "reason": "not_trusted", "web_area_pid": null}),
        );
    }

    {
        let ax_on = ax_on.clone();
        let eof = eof.clone();
        common::stdin_lines(move |line| {
            match line.as_deref().map(str::trim) {
            None => eof.store(true, Ordering::SeqCst),
            Some("ax on") => {
                ax_on.store(true, Ordering::SeqCst);
                if trusted {
                    emit(json!({"type": "ax_status", "available": true, "reason": null, "web_area_pid": null}));
                }
            }
            Some("ax off") => {
                ax_on.store(false, Ordering::SeqCst);
                emit(json!({"type": "ax_status", "available": false, "reason": "disabled", "web_area_pid": null}));
            }
            Some("dump") => common::err_line(
                &json!({"type": "ax_node", "v": 1, "ts": common::epoch_ms(), "pid": 0, "depth": 0, "path": "0",
                        "role": "AXApplication", "children": 0})
                .to_string(),
            ),
            Some(other) => common::err_line(&format!("[observer] unknown command: {other}")),
        }
        });
    }

    let alive = || !eof.load(Ordering::SeqCst) && !common::terminated();
    let heartbeat = common::scaled(HEARTBEAT_MS);
    let mut next_heartbeat = t0 + heartbeat;
    let mut wait_until = |target: Instant| -> bool {
        while alive() && Instant::now() < target {
            if Instant::now() >= next_heartbeat {
                emit(json!({"type": "heartbeat", "uptime_ms": t0.elapsed().as_millis() as u64}));
                next_heartbeat += heartbeat;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        alive()
    };

    for step in steps.unwrap_or_default() {
        if !wait_until(t0 + common::scaled(step.at_ms)) {
            return Ok(ExitCode::SUCCESS);
        }
        if let Some(code) = step.exit {
            common::err_line(&format!("[observer] fake exit {code}"));
            return Ok(ExitCode::from(code));
        }
        let Some(ev) = step.emit else { continue };
        let kind = ev.get("type").and_then(Value::as_str).unwrap_or_default();
        let needs_ax = matches!(kind, "roster" | "active_speaker");
        if needs_ax && (!trusted || !ax_on.load(Ordering::SeqCst)) {
            continue;
        }
        if !emit(ev) {
            return Ok(ExitCode::SUCCESS);
        }
    }
    while wait_until(Instant::now() + Duration::from_millis(100)) {}
    Ok(ExitCode::SUCCESS)
}
