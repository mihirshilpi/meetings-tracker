//! Fake `macos-mic-listener` (BACKEND-SPEC 7.1): `CAPABILITY PID|AGGREGATE`, `MIC_START <pid>`, `MIC_STOP <pid>`,
//! `MIC_ACTIVE/INACTIVE` on stdout from the script in `MT_FAKE_SCRIPT_MIC_LISTENER`.
//!
//! Steps run in order; `at_ms` is relative to process start (scaled). Without a `cap` step the fake announces
//! `CAPABILITY PID` first. In aggregate mode `start`/`stop` print `MIC_ACTIVE`/`MIC_INACTIVE` (the real helper
//! cannot attribute pids there). After the script the process idles until SIGTERM; `exit` ends it early (a crash
//! when `code` is non-zero, which the supervisor restarts; with a `{"runs": [...]}` script the next run continues).

#[path = "common.rs"]
mod common;

use std::collections::BTreeSet;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Parser;

/// Environment variable naming the script (file path or inline JSON).
const ENV_SCRIPT: &str = "MT_FAKE_SCRIPT_MIC_LISTENER";

#[derive(Parser, Debug)]
#[command(name = "macos-mic-listener")]
struct Cli {}

/// Script: `cap`, `start{pid, at_ms}`, `stop{pid, at_ms}`, `exit{at_ms}`.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
enum Step {
    /// `CAPABILITY PID` (mode "pid") or `CAPABILITY AGGREGATE` (mode "aggregate").
    Cap {
        mode: String,
        #[serde(default)]
        at_ms: u64,
    },
    /// A process starts using the mic.
    Start { pid: u32, at_ms: u64 },
    /// A process stops using the mic.
    Stop { pid: u32, at_ms: u64 },
    /// The helper exits.
    Exit {
        at_ms: u64,
        #[serde(default)]
        code: u8,
    },
}

fn main() -> anyhow::Result<ExitCode> {
    let _cli = Cli::parse();
    common::install_signal_handlers(false)?;
    let steps: Vec<Step> = common::load_script(ENV_SCRIPT)?.unwrap_or_default();
    let t0 = Instant::now();
    let mut aggregate = false;
    let mut holders: BTreeSet<u32> = BTreeSet::new();
    let print = |line: &str| -> bool { common::out_line(line) };

    if !matches!(steps.first(), Some(Step::Cap { .. })) && !print("CAPABILITY PID") {
        return Ok(ExitCode::SUCCESS);
    }
    for step in steps {
        let at = match &step {
            Step::Cap { at_ms, .. }
            | Step::Start { at_ms, .. }
            | Step::Stop { at_ms, .. }
            | Step::Exit { at_ms, .. } => *at_ms,
        };
        if !common::sleep_until_scaled(t0, at) {
            return Ok(ExitCode::SUCCESS);
        }
        let ok = match step {
            Step::Cap { mode, .. } => {
                aggregate = mode.eq_ignore_ascii_case("aggregate");
                print(if aggregate {
                    "CAPABILITY AGGREGATE"
                } else {
                    "CAPABILITY PID"
                })
            }
            Step::Start { pid, .. } => {
                let was_empty = holders.is_empty();
                holders.insert(pid);
                if aggregate {
                    !was_empty || print("MIC_ACTIVE")
                } else {
                    print(&format!("MIC_START {pid}"))
                }
            }
            Step::Stop { pid, .. } => {
                holders.remove(&pid);
                if aggregate {
                    !holders.is_empty() || print("MIC_INACTIVE")
                } else {
                    print(&format!("MIC_STOP {pid}"))
                }
            }
            Step::Exit { code, .. } => {
                common::err_line(&format!("fake mic listener exiting with {code}"));
                return Ok(ExitCode::from(code));
            }
        };
        if !ok {
            return Ok(ExitCode::SUCCESS);
        }
    }
    while common::sleep_interruptible(Duration::from_millis(100)) {}
    Ok(ExitCode::SUCCESS)
}
