//! Fake `sherpa-onnx-diarize` (BACKEND-SPEC 7.1): prints `start -- end speaker_NN` lines from `--script` (or derives
//! alternating speakers from the wav length), `progress NN%` on stderr; `--exit-code`, `--hang`.
#![allow(dead_code, unused)]
use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "sherpa-onnx-diarize")]
struct Cli {
    #[arg(long)]
    script: Option<String>,
    #[arg(long, default_value_t = 0)]
    exit_code: i32,
    /// Timeout path: never exit.
    #[arg(long, default_value_t = false)]
    hang: bool,
    /// The real binary's `--segmentation.pyannote-model=...` style flags and the wav path.
    #[arg(allow_hyphen_values = true, num_args = 0.., trailing_var_arg = true)]
    rest: Vec<String>,
}

fn main() -> anyhow::Result<()> {
    let _cli = Cli::parse();
    todo!("WP2: fake diarizer")
}
