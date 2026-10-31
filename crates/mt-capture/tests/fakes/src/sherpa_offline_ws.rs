//! Fake `sherpa-onnx-ws` (offline variant, BACKEND-SPEC 7.1): one result per connection, then close.
#![allow(dead_code, unused)]
use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "sherpa-onnx-ws")]
struct Cli {
    #[arg(long)]
    port: u16,
    #[arg(long)]
    transcript: Option<String>,
    #[arg(long)]
    crash_after_ms: Option<u64>,
    #[arg(long, default_value_t = false)]
    refuse_port: bool,
    #[arg(long, allow_hyphen_values = true, num_args = 0.., trailing_var_arg = true)]
    rest: Vec<String>,
}

fn main() -> anyhow::Result<()> {
    let _cli = Cli::parse();
    todo!("WP2: fake sherpa offline ws server")
}
