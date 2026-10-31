//! Fake `macos-meeting-observer` (BACKEND-SPEC 7.1): NDJSON on stdout (`hello`, `apps`, `windows`, `roster`,
//! `active_speaker`, `ax_status`, `error`); honours stdin `ax on/off`, `dump`. Timeline in `MT_FAKE_SCRIPT_MEETING_OBSERVER`.
#![allow(dead_code, unused)]
use clap::Parser;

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

fn main() -> anyhow::Result<()> {
    let _cli = Cli::parse();
    todo!("WP2: fake meeting observer")
}
