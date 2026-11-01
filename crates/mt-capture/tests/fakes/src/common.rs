//! Shared helpers for the fake sidecars (BACKEND-SPEC 7.1): time scaling, scripts, signals, line output.
//!
//! Included by every fake binary with `#[path = "common.rs"] mod common;` so each binary stays a single target.
// Each fake binary uses a different subset of these helpers.
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;

/// `MT_FAKE_TIME_SCALE` (default 1.0): every scripted delay is multiplied by it.
pub const ENV_TIME_SCALE: &str = "MT_FAKE_TIME_SCALE";

/// Time scale from the environment, clamped to a sane range.
pub fn time_scale() -> f64 {
    std::env::var(ENV_TIME_SCALE)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| v.clamp(0.0001, 100.0))
        .unwrap_or(1.0)
}

/// A scripted duration in wall time.
pub fn scaled(ms: u64) -> Duration {
    Duration::from_secs_f64(ms as f64 / 1000.0 * time_scale())
}

/// Wall-clock epoch milliseconds.
pub fn epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

static TERMINATE: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_: nix::libc::c_int) {
    TERMINATE.store(true, Ordering::SeqCst);
}

/// Installs SIGTERM/SIGINT handlers that set a flag (or ignores SIGTERM entirely).
pub fn install_signal_handlers(ignore_sigterm: bool) -> anyhow::Result<()> {
    use nix::sys::signal::{SigHandler, Signal, signal};
    // SAFETY: the handler only stores into an atomic, which is async-signal-safe.
    unsafe {
        if ignore_sigterm {
            signal(Signal::SIGTERM, SigHandler::SigIgn).context("ignore SIGTERM")?;
        } else {
            signal(Signal::SIGTERM, SigHandler::Handler(on_term)).context("SIGTERM handler")?;
        }
        signal(Signal::SIGINT, SigHandler::Handler(on_term)).context("SIGINT handler")?;
    }
    Ok(())
}

/// Ignores SIGTERM from now on (script step `ignore_sigterm`).
pub fn ignore_sigterm_now() -> anyhow::Result<()> {
    use nix::sys::signal::{SigHandler, Signal, signal};
    // SAFETY: SigIgn installs no code.
    unsafe { signal(Signal::SIGTERM, SigHandler::SigIgn).context("ignore SIGTERM")? };
    Ok(())
}

/// True once SIGTERM/SIGINT arrived.
pub fn terminated() -> bool {
    TERMINATE.load(Ordering::SeqCst)
}

/// Sleeps in small steps so a termination signal is noticed promptly. Returns false when terminated.
pub fn sleep_interruptible(d: Duration) -> bool {
    let end = Instant::now() + d;
    loop {
        if terminated() {
            return false;
        }
        let now = Instant::now();
        if now >= end {
            return true;
        }
        std::thread::sleep((end - now).min(Duration::from_millis(10)));
    }
}

/// Sleeps until `start + scaled(at_ms)`. Returns false when terminated.
pub fn sleep_until_scaled(start: Instant, at_ms: u64) -> bool {
    let target = start + scaled(at_ms);
    sleep_interruptible(target.saturating_duration_since(Instant::now()))
}

/// Writes one line to stderr atomically (one `write_all` of the line plus `\n`).
pub fn err_line(line: &str) {
    let mut buf = Vec::with_capacity(line.len() + 1);
    buf.extend_from_slice(line.as_bytes());
    buf.push(b'\n');
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(&buf);
    let _ = e.flush();
}

/// Writes one line to stdout atomically. Returns false when the pipe is closed.
pub fn out_line(line: &str) -> bool {
    let mut buf = Vec::with_capacity(line.len() + 1);
    buf.extend_from_slice(line.as_bytes());
    buf.push(b'\n');
    let mut o = std::io::stdout().lock();
    o.write_all(&buf).and_then(|_| o.flush()).is_ok()
}

/// Loads the script for this run.
///
/// `env_var` names a JSON file (or contains inline JSON starting with `[` or `{`). The file is either an array of
/// steps used on every run, or `{"runs": [[...], [...]]}` where run *n* (counted in `<file>.run-count`, so a
/// restarted fake continues the scenario) uses `runs[min(n, len - 1)]`.
pub fn load_script<T: serde::de::DeserializeOwned>(
    env_var: &str,
) -> anyhow::Result<Option<Vec<T>>> {
    let Ok(spec) = std::env::var(env_var) else {
        return Ok(None);
    };
    let spec = spec.trim();
    if spec.is_empty() {
        return Ok(None);
    }
    let (text, path) = if spec.starts_with('[') || spec.starts_with('{') {
        (spec.to_owned(), None)
    } else {
        let p = PathBuf::from(spec);
        let t =
            std::fs::read_to_string(&p).with_context(|| format!("read script {}", p.display()))?;
        (t, Some(p))
    };
    let value: serde_json::Value = serde_json::from_str(&text).context("parse script JSON")?;
    let steps = match value {
        serde_json::Value::Array(_) => value,
        serde_json::Value::Object(mut obj) => {
            let runs = obj
                .remove("runs")
                .and_then(|r| match r {
                    serde_json::Value::Array(a) => Some(a),
                    _ => None,
                })
                .context("script object needs a \"runs\" array")?;
            anyhow::ensure!(!runs.is_empty(), "script \"runs\" is empty");
            let n = match &path {
                Some(p) => next_run_index(p)?,
                None => 0,
            };
            runs[n.min(runs.len() - 1)].clone()
        }
        _ => anyhow::bail!("script must be an array or an object with \"runs\""),
    };
    Ok(Some(serde_json::from_value(steps).context("script steps")?))
}

/// Increments and returns the zero-based run counter stored next to the script.
fn next_run_index(script: &Path) -> anyhow::Result<usize> {
    let mut counter = script.as_os_str().to_owned();
    counter.push(".run-count");
    let counter = PathBuf::from(counter);
    let n = std::fs::read_to_string(&counter)
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0);
    std::fs::write(&counter, format!("{}", n + 1))
        .with_context(|| format!("write {}", counter.display()))?;
    Ok(n)
}

/// Spawns a thread that reads stdin lines and hands them to `f`; `f(None)` is called once at EOF.
pub fn stdin_lines(mut f: impl FnMut(Option<String>) + Send + 'static) {
    std::thread::spawn(move || {
        use std::io::BufRead;
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(l) => f(Some(l)),
                Err(_) => break,
            }
        }
        f(None);
    });
}

/// Lenient argv of the sherpa-style fakes: `--key=value`, `--key value` (for `value_flags`), bare `--flag`, and
/// positionals. Unknown flags are accepted so the real binaries' full argv (BACKEND-SPEC 6.2) parses.
#[derive(Debug, Default)]
pub struct LenientArgs {
    /// Flag name (without dashes) → value (`None` for a bare flag). Later occurrences win.
    pub flags: std::collections::HashMap<String, Option<String>>,
    /// Non-flag arguments in order.
    pub positional: Vec<String>,
}

impl LenientArgs {
    /// Parses `std::env::args()` (minus the program name).
    pub fn from_env(value_flags: &[&str]) -> Self {
        Self::parse(std::env::args().skip(1), value_flags)
    }

    /// Parses an argument list.
    pub fn parse(args: impl IntoIterator<Item = String>, value_flags: &[&str]) -> Self {
        let mut out = Self::default();
        let mut it = args.into_iter().peekable();
        while let Some(arg) = it.next() {
            let Some(flag) = arg.strip_prefix("--") else {
                out.positional.push(arg);
                continue;
            };
            match flag.split_once('=') {
                Some((k, v)) => {
                    out.flags.insert(k.to_owned(), Some(v.to_owned()));
                }
                None if value_flags.contains(&flag) => {
                    let v = it.next_if(|n| !n.starts_with("--"));
                    out.flags.insert(flag.to_owned(), v);
                }
                None => {
                    out.flags.insert(flag.to_owned(), None);
                }
            }
        }
        out
    }

    /// The value of `--name`, if given with a value.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.flags.get(name).and_then(|v| v.as_deref())
    }

    /// `--name` parsed as `T`.
    pub fn parsed<T: std::str::FromStr>(&self, name: &str) -> anyhow::Result<Option<T>> {
        match self.value(name) {
            None => Ok(None),
            Some(v) => v
                .parse::<T>()
                .map(Some)
                .map_err(|_| anyhow::anyhow!("--{name}: cannot parse {v:?}")),
        }
    }

    /// `--name` present as a bare flag or with a truthy value.
    pub fn flag(&self, name: &str) -> bool {
        match self.flags.get(name) {
            None => false,
            Some(None) => true,
            Some(Some(v)) => !matches!(v.as_str(), "false" | "0" | "no"),
        }
    }
}

/// Lines of a scripted transcript: plain text per line, or `{"text": ..., "partial_steps": N}` per line.
#[derive(Debug, Clone)]
pub struct TranscriptLine {
    /// Segment text.
    pub text: String,
    /// Number of partial results before the final one.
    pub partial_steps: usize,
}

/// Built-in transcript used when `--transcript` is absent.
pub const DEFAULT_TRANSCRIPT: &[&str] = &[
    "good morning everyone thanks for joining",
    "let us start with the launch plan for next quarter",
    "the beta goes out to fifty customers in two weeks",
    "marketing needs the final copy by friday",
    "any questions before we move on",
    "i think the timeline works for engineering",
    "we still need sign off from legal on the terms",
    "great let us review the numbers next",
];

/// Loads a transcript file (or the built-in one).
pub fn load_transcript(path: Option<&str>) -> anyhow::Result<Vec<TranscriptLine>> {
    let raw: Vec<String> = match path {
        Some(p) => std::fs::read_to_string(p)
            .with_context(|| format!("read transcript {p}"))?
            .lines()
            .map(str::to_owned)
            .collect(),
        None => DEFAULT_TRANSCRIPT.iter().map(|s| (*s).to_owned()).collect(),
    };
    let mut out = Vec::new();
    for line in raw {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('{') {
            #[derive(serde::Deserialize)]
            struct J {
                text: String,
                #[serde(default)]
                partial_steps: Option<usize>,
            }
            let j: J =
                serde_json::from_str(line).with_context(|| format!("transcript line {line}"))?;
            let words = j.text.split_whitespace().count();
            out.push(TranscriptLine {
                partial_steps: j.partial_steps.unwrap_or(words.min(3)),
                text: j.text,
            });
        } else {
            let words = line.split_whitespace().count();
            out.push(TranscriptLine {
                text: line.to_owned(),
                partial_steps: words.min(3),
            });
        }
    }
    anyhow::ensure!(!out.is_empty(), "transcript is empty");
    Ok(out)
}

/// Spawns a thread that exits the process with `code` after `ms` (scaled), printing `what` on stderr.
pub fn crash_after(ms: u64, code: i32, what: &'static str) {
    std::thread::spawn(move || {
        std::thread::sleep(scaled(ms));
        err_line(what);
        std::process::exit(code);
    });
}
