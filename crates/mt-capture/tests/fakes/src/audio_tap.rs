//! Fake `macos-audio-tap` (BACKEND-SPEC 7.1): JSON lines on stderr (`start`, `warning`, `error{code}`, `stop`), PCM16
//! LE mono on stdout at `--sample-rate/--chunk-ms`. Scenario via flags or `MT_FAKE_SCRIPT_AUDIO_TAP`; time scaled by
//! `MT_FAKE_TIME_SCALE`.
//!
//! Without a script the fake prints `start` and streams `--source` until SIGTERM, then prints `stop` and exits 0
//! (the real helper's lifecycle). A script runs its steps in order and then continues streaming `--source`; the
//! `idle` step instead keeps the process alive without output until it is terminated.

#[path = "common.rs"]
mod common;

use std::io::Write;
use std::process::ExitCode;

use anyhow::Context;
use clap::Parser;

/// Environment variable naming the script (file path or inline JSON).
const ENV_SCRIPT: &str = "MT_FAKE_SCRIPT_AUDIO_TAP";

#[derive(Parser, Debug)]
#[command(name = "macos-audio-tap")]
struct Cli {
    #[arg(long, default_value_t = 16_000)]
    sample_rate: u32,
    #[arg(long, default_value_t = 100)]
    chunk_ms: u32,
    /// `sine:440 | wav:<path> | silence | script` (`script` is the same as `sine:440` plus the script)
    #[arg(long, default_value = "sine:440")]
    source: String,
}

/// Script steps: `start_after_ms`, `emit_chunks{n, rms}`, `stall_ms`, `error{code, fatal}`, `exit{code}`,
/// `ignore_sigterm`, plus `warning{code, reason}` and `idle`.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
enum Step {
    /// Print `start` after this delay.
    StartAfterMs { ms: u64 },
    /// `n` chunks of a 440 Hz sine with this RMS (0..1; 0 = digital silence), paced at `--chunk-ms`.
    EmitChunks { n: u32, rms: f32 },
    /// No output for this long (the watchdog's stall path).
    StallMs { ms: u64 },
    /// `{"type":"error","code":...}`; fatal errors exit 1 like the real helper.
    Error {
        code: String,
        #[serde(default)]
        fatal: bool,
    },
    /// `{"type":"warning","code":...,"reason":...}` (e.g. `device_invalidated`).
    Warning {
        code: String,
        #[serde(default)]
        reason: Option<String>,
    },
    /// Exit with this code without printing `stop` (a crash).
    Exit { code: i32 },
    /// SIGTERM is ignored from now on (the supervisor must escalate to SIGKILL).
    IgnoreSigterm,
    /// Stay alive with no output until terminated.
    Idle,
}

/// The PCM generator for `--source`.
enum Source {
    Sine { hz: f32, phase: f64 },
    Wav { samples: Vec<i16>, pos: usize },
    Silence,
}

impl Source {
    fn parse(spec: &str) -> anyhow::Result<Self> {
        if spec == "silence" {
            return Ok(Self::Silence);
        }
        if spec == "script" {
            return Ok(Self::Sine {
                hz: 440.0,
                phase: 0.0,
            });
        }
        if let Some(hz) = spec.strip_prefix("sine:") {
            let hz: f32 = hz.parse().with_context(|| format!("bad --source {spec}"))?;
            return Ok(Self::Sine { hz, phase: 0.0 });
        }
        if let Some(path) = spec.strip_prefix("wav:") {
            let mut r = hound::WavReader::open(path).with_context(|| format!("open {path}"))?;
            let channels = usize::from(r.spec().channels.max(1));
            let raw: Vec<i16> = r
                .samples::<i16>()
                .collect::<Result<_, _>>()
                .with_context(|| format!("read {path}"))?;
            let samples: Vec<i16> = raw
                .chunks(channels)
                .map(|f| (f.iter().map(|s| i32::from(*s)).sum::<i32>() / f.len() as i32) as i16)
                .collect();
            anyhow::ensure!(!samples.is_empty(), "{path} has no samples");
            return Ok(Self::Wav { samples, pos: 0 });
        }
        anyhow::bail!("unknown --source {spec}")
    }

    fn next_chunk(&mut self, n: usize, rate: u32) -> Vec<i16> {
        match self {
            Self::Silence => vec![0; n],
            Self::Sine { hz, phase } => sine(n, rate, *hz, 0.1, phase),
            Self::Wav { samples, pos } => {
                let out = (0..n)
                    .map(|i| samples[(*pos + i) % samples.len()])
                    .collect();
                *pos = (*pos + n) % samples.len();
                out
            }
        }
    }
}

/// `n` samples of a sine with the given RMS (amplitude = rms·√2), continuing `phase`.
fn sine(n: usize, rate: u32, hz: f32, rms: f32, phase: &mut f64) -> Vec<i16> {
    let amp = f64::from(rms.clamp(0.0, 0.7)) * std::f64::consts::SQRT_2 * f64::from(i16::MAX);
    let step = 2.0 * std::f64::consts::PI * f64::from(hz) / f64::from(rate.max(1));
    (0..n)
        .map(|_| {
            let v = (phase.sin() * amp).round() as i16;
            *phase = (*phase + step) % (2.0 * std::f64::consts::PI);
            v
        })
        .collect()
}

struct Tap {
    rate: u32,
    chunk_ms: u32,
    started: bool,
    next_chunk_at: std::time::Instant,
}

impl Tap {
    fn samples_per_chunk(&self) -> usize {
        (self.rate as usize * self.chunk_ms as usize / 1000).max(1)
    }

    fn start(&mut self) {
        if !self.started {
            self.started = true;
            common::err_line(&format!(
                r#"{{"type":"start","sampleRate":{},"channels":1,"bitsPerChannel":16}}"#,
                self.rate
            ));
            self.next_chunk_at = std::time::Instant::now();
        }
    }

    /// Writes one chunk at its scheduled time. Returns false when terminated or stdout closed.
    fn emit(&mut self, samples: &[i16]) -> bool {
        self.start();
        let wait = self
            .next_chunk_at
            .saturating_duration_since(std::time::Instant::now());
        if !common::sleep_interruptible(wait) {
            return false;
        }
        self.next_chunk_at += common::scaled(u64::from(self.chunk_ms));
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = std::io::stdout().lock();
        out.write_all(&bytes).and_then(|_| out.flush()).is_ok()
    }
}

fn graceful_stop() -> ExitCode {
    common::err_line(r#"{"type":"stop"}"#);
    ExitCode::SUCCESS
}

fn main() -> anyhow::Result<ExitCode> {
    let cli = Cli::parse();
    common::install_signal_handlers(false)?;
    let script: Option<Vec<Step>> = common::load_script(ENV_SCRIPT)?;
    let mut source = Source::parse(&cli.source)?;
    let mut tap = Tap {
        rate: cli.sample_rate,
        chunk_ms: cli.chunk_ms.max(1),
        started: false,
        next_chunk_at: std::time::Instant::now(),
    };
    let n = tap.samples_per_chunk();
    let mut phase = 0.0f64;

    for step in script.unwrap_or_default() {
        match step {
            Step::StartAfterMs { ms } => {
                if !common::sleep_interruptible(common::scaled(ms)) {
                    return Ok(ExitCode::SUCCESS);
                }
                tap.start();
            }
            Step::EmitChunks { n: count, rms } => {
                for _ in 0..count {
                    let chunk = sine(n, tap.rate, 440.0, rms, &mut phase);
                    if !tap.emit(&chunk) {
                        return Ok(graceful_stop());
                    }
                }
            }
            Step::StallMs { ms } => {
                if !common::sleep_interruptible(common::scaled(ms)) {
                    return Ok(graceful_stop());
                }
                tap.next_chunk_at = std::time::Instant::now();
            }
            Step::Error { code, fatal } => {
                common::err_line(&format!(
                    r#"{{"type":"error","code":"{code}","message":"fake {code}","operation":null,"status":null}}"#
                ));
                if fatal {
                    return Ok(ExitCode::from(1));
                }
            }
            Step::Warning { code, reason } => {
                let reason = reason
                    .map(|r| format!(r#""{r}""#))
                    .unwrap_or_else(|| "null".into());
                common::err_line(&format!(
                    r#"{{"type":"warning","code":"{code}","reason":{reason},"message":"fake {code}"}}"#
                ));
            }
            Step::Exit { code } => {
                return Ok(ExitCode::from(
                    u8::try_from(code.clamp(0, 255)).unwrap_or(1),
                ));
            }
            Step::IgnoreSigterm => common::ignore_sigterm_now()?,
            Step::Idle => {
                while common::sleep_interruptible(std::time::Duration::from_millis(100)) {}
                return Ok(graceful_stop());
            }
        }
    }

    // Stream --source until terminated.
    loop {
        let chunk = source.next_chunk(n, tap.rate);
        if !tap.emit(&chunk) {
            return Ok(graceful_stop());
        }
    }
}
