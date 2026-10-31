//! Fake `sherpa-onnx-online-ws` (BACKEND-SPEC 7.1): binds `--port`, prints `Started! Listening on 127.0.0.1:<port>`,
//! accepts WS connections, emits scripted result frames per N bytes received, answers `Done` with `Done!`.
#![allow(dead_code, unused)]
use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "sherpa-onnx-online-ws")]
struct Cli {
    #[arg(long)]
    port: u16,
    /// One line per segment, with `partial_steps`.
    #[arg(long)]
    transcript: Option<String>,
    /// Truncation path: never answer `Done!`.
    #[arg(long, default_value_t = false)]
    never_done: bool,
    #[arg(long)]
    crash_after_ms: Option<u64>,
    /// Exit with "address in use" on stderr.
    #[arg(long, default_value_t = false)]
    refuse_port: bool,
    #[arg(long = "tokens")]
    tokens: Option<String>,
    #[arg(long = "encoder")]
    encoder: Option<String>,
    #[arg(long = "decoder")]
    decoder: Option<String>,
    #[arg(long = "joiner")]
    joiner: Option<String>,
    #[arg(long, allow_hyphen_values = true, num_args = 0.., trailing_var_arg = true)]
    rest: Vec<String>,
}

fn main() -> anyhow::Result<()> {
    let _cli = Cli::parse();
    todo!("WP2: fake sherpa online ws server")
}
