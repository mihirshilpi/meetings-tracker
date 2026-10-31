//! Fake `macos-mic-listener` (BACKEND-SPEC 7.1): `CAPABILITY PID|AGGREGATE`, `MIC_START <pid>`, `MIC_STOP <pid>`,
//! `MIC_ACTIVE/INACTIVE` on stdout from the script in `MT_FAKE_SCRIPT_MIC_LISTENER`.
#![allow(dead_code, unused)]
use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "macos-mic-listener")]
struct Cli {}

/// Script: `cap`, `start{pid, at_ms}`, `stop{pid, at_ms}`, `exit{at_ms}`.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
enum Step {
    Cap { mode: String },
    Start { pid: u32, at_ms: u64 },
    Stop { pid: u32, at_ms: u64 },
    Exit { at_ms: u64 },
}

fn main() -> anyhow::Result<()> {
    let _cli = Cli::parse();
    todo!("WP2: fake mic listener")
}
