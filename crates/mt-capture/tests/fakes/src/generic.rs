//! `mt-fake-sidecar` for the supervisor contract tests (BACKEND-SPEC 7.3).
#![allow(dead_code, unused)]
use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "mt-fake-sidecar")]
struct Cli {
    #[arg(long)]
    ready_after_ms: Option<u64>,
    #[arg(long)]
    exit_after_ms: Option<u64>,
    #[arg(long, default_value_t = 0)]
    exit_code: i32,
    #[arg(long, default_value_t = false)]
    ignore_sigterm: bool,
    #[arg(long, default_value_t = false)]
    never_ready: bool,
    /// Spawn a grandchild to prove process-group kill.
    #[arg(long, default_value_t = false)]
    spawn_child: bool,
    /// Emit a fatal readiness line instead of ready.
    #[arg(long, default_value_t = false)]
    fatal_ready: bool,
}

fn main() -> anyhow::Result<()> {
    let _cli = Cli::parse();
    todo!("WP2: generic fake sidecar")
}
