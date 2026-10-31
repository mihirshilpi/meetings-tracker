//! Fake `macos-audio-tap` (BACKEND-SPEC 7.1): JSON lines on stderr (`start`, `error{code}`, `stop`), PCM16 on stdout
//! at `--sample-rate/--chunk-ms`. Scenario via flags or `MT_FAKE_SCRIPT_AUDIO_TAP`; time scaled by `MT_FAKE_TIME_SCALE`.
#![allow(dead_code, unused)]
use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "macos-audio-tap")]
struct Cli {
    #[arg(long, default_value_t = 16_000)]
    sample_rate: u32,
    #[arg(long, default_value_t = 100)]
    chunk_ms: u32,
    /// `sine:440 | wav:<path> | silence | script`
    #[arg(long, default_value = "sine:440")]
    source: String,
}

/// Script steps: `start_after_ms`, `emit_chunks{n, rms}`, `stall_ms`, `error{code, fatal}`, `exit{code}`, `ignore_sigterm`.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
enum Step {
    StartAfterMs { ms: u64 },
    EmitChunks { n: u32, rms: f32 },
    StallMs { ms: u64 },
    Error { code: String, fatal: bool },
    Exit { code: i32 },
    IgnoreSigterm,
}

fn main() -> anyhow::Result<()> {
    let _cli = Cli::parse();
    todo!("WP2: fake audio tap")
}
