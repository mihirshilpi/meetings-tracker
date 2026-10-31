//! Fake `macos-screen-keyframes` (BACKEND-SPEC 7.1): NDJSON on stderr (`ready`, `frame{...}`, `presenting_mode`,
//! `error`), writes real JPEGs (`image` crate) named `frame-<offset9>.jpg` into `--output-dir`; honours stdin
//! `presenting`, `snapshot`, EOF. Script in `MT_FAKE_SCRIPT_SCREEN_KEYFRAMES`.
#![allow(dead_code, unused)]
use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "macos-screen-keyframes")]
struct Cli {
    #[arg(long)]
    output_dir: String,
    #[arg(long)]
    start_epoch_ms: i64,
    #[arg(long, default_value_t = 5000)]
    interval_ms: u32,
    #[arg(long, default_value_t = 1500)]
    settle_ms: u32,
    #[arg(long, default_value_t = 300_000)]
    heartbeat_ms: u32,
    #[arg(long, default_value_t = 0.10)]
    threshold: f64,
    #[arg(long, default_value_t = 1920)]
    max_long_edge: u32,
    #[arg(long, value_delimiter = ',')]
    bundle_id: Vec<String>,
    #[arg(long, value_delimiter = ',')]
    exclude_bundle_id: Vec<String>,
}

/// Script: `frame{at_ms, source, reason, title}`, `crash{at_ms}`, `ready_delay_ms`.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
enum Step {
    Frame {
        at_ms: u64,
        source: String,
        reason: String,
        title: Option<String>,
    },
    Crash {
        at_ms: u64,
    },
    ReadyDelayMs {
        ms: u64,
    },
}

fn main() -> anyhow::Result<()> {
    let _cli = Cli::parse();
    todo!("WP2: fake screen keyframes")
}
