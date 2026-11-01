//! Fake `macos-screen-keyframes` (BACKEND-SPEC 7.1): NDJSON on stderr (`ready`, `frame{...}`, `presenting_mode`,
//! `error`), writes real JPEGs (`image` crate) named `frame-<offset9>.jpg` into `--output-dir`; honours stdin
//! `presenting`, `snapshot`, EOF. Script in `MT_FAKE_SCRIPT_SCREEN_KEYFRAMES`.
//!
//! Offsets are meeting-clock milliseconds (`now - --start-epoch-ms`), like the real helper. Without a script the fake
//! writes a `first` frame right after `ready` and then a `change` frame every `--interval-ms` (scaled). With a script
//! only the scripted frames are written (plus `manual` frames for `snapshot`). EOF on stdin and SIGTERM exit 0.

#[path = "common.rs"]
mod common;

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::Context;
use clap::Parser;

/// Environment variable naming the script (file path or inline JSON).
const ENV_SCRIPT: &str = "MT_FAKE_SCRIPT_SCREEN_KEYFRAMES";

/// Pixel size of the fake frames.
const WIDTH: u32 = 320;
const HEIGHT: u32 = 200;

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

/// Script: `frame{at_ms, source, reason, title}`, `crash{at_ms}`, `ready_delay_ms`, plus `error{at_ms, code}`.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
enum Step {
    /// Write one frame.
    Frame {
        at_ms: u64,
        #[serde(default = "default_source")]
        source: String,
        #[serde(default = "default_reason")]
        reason: String,
        #[serde(default)]
        title: Option<String>,
    },
    /// Exit 1 abruptly.
    Crash { at_ms: u64 },
    /// Delay before `ready` (must come first).
    ReadyDelayMs { ms: u64 },
    /// Print an error event (e.g. `permission_denied`).
    Error { at_ms: u64, code: String },
}

fn default_source() -> String {
    "teams_window".into()
}

fn default_reason() -> String {
    "change".into()
}

/// Writes frames; shared between the main timeline and the stdin thread.
struct Writer {
    dir: std::path::PathBuf,
    start_epoch_ms: i64,
    last_offset: Option<u64>,
    presenting: String,
    written: u32,
}

impl Writer {
    fn source_for_mode(&self) -> &'static str {
        if self.presenting == "on" {
            "display"
        } else {
            "teams_window"
        }
    }

    /// Writes `frame-<offset>.jpg` atomically and prints the `frame` event.
    fn frame(&mut self, source: &str, reason: &str) -> anyhow::Result<()> {
        let now = common::epoch_ms();
        let mut offset = u64::try_from(now - self.start_epoch_ms).unwrap_or(0);
        if let Some(last) = self.last_offset
            && offset <= last
        {
            offset = last + 1;
        }
        self.last_offset = Some(offset);
        let name = mt_core::store::layout::frame_file_name(offset);
        let path = self.dir.join(&name);
        let tmp = self.dir.join(format!(".tmp-{name}"));
        let img = render(offset, self.written);
        img.save_with_format(&tmp, image::ImageFormat::Jpeg)
            .with_context(|| format!("write {}", tmp.display()))?;
        std::fs::rename(&tmp, &path).with_context(|| format!("rename to {}", path.display()))?;
        self.written += 1;
        let line = serde_json::json!({
            "type": "frame",
            "path": path.to_string_lossy(),
            "offsetMs": offset,
            "source": source,
            "reason": reason,
            "changeScore": if reason == "first" { 1.0 } else { 0.25 },
            "width": WIDTH,
            "height": HEIGHT,
        });
        common::err_line(&line.to_string());
        Ok(())
    }
}

/// A solid colour derived from the frame index with a bar pattern encoding the offset's digits.
fn render(offset: u64, index: u32) -> image::RgbImage {
    let palette = [
        [40u8, 90, 160],
        [160, 60, 50],
        [60, 140, 80],
        [150, 130, 40],
        [100, 60, 140],
    ];
    let base = palette[index as usize % palette.len()];
    let digits: Vec<u8> = format!("{offset:09}").bytes().map(|b| b - b'0').collect();
    image::RgbImage::from_fn(WIDTH, HEIGHT, |x, y| {
        let col = (x * digits.len() as u32 / WIDTH) as usize;
        let bar_h = u32::from(digits[col]) * HEIGHT / 10;
        if y >= HEIGHT - bar_h {
            image::Rgb([230, 230, 230])
        } else {
            image::Rgb(base)
        }
    })
}

fn main() -> anyhow::Result<ExitCode> {
    let cli = Cli::parse();
    common::install_signal_handlers(false)?;
    let steps: Option<Vec<Step>> = common::load_script(ENV_SCRIPT)?;
    let dir = std::path::PathBuf::from(&cli.output_dir);
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let t0 = Instant::now();
    let writer = Arc::new(Mutex::new(Writer {
        dir,
        start_epoch_ms: cli.start_epoch_ms,
        last_offset: None,
        presenting: "auto".into(),
        written: 0,
    }));
    let eof = Arc::new(AtomicBool::new(false));

    if let Some(Step::ReadyDelayMs { ms }) = steps.as_ref().and_then(|s| s.first())
        && !common::sleep_interruptible(common::scaled(*ms))
    {
        return Ok(ExitCode::SUCCESS);
    }
    common::err_line(
        &serde_json::json!({"type": "ready", "outputDir": cli.output_dir}).to_string(),
    );

    {
        let writer = writer.clone();
        let eof = eof.clone();
        common::stdin_lines(move |line| {
            let Some(line) = line else {
                eof.store(true, Ordering::SeqCst);
                return;
            };
            let mut w = match writer.lock() {
                Ok(w) => w,
                Err(p) => p.into_inner(),
            };
            let cmd = line.trim();
            if let Some(mode) = cmd.strip_prefix("presenting ") {
                let mode = mode.trim();
                if matches!(mode, "on" | "off" | "auto") {
                    w.presenting = mode.to_owned();
                    common::err_line(
                        &serde_json::json!({"type": "presenting_mode", "mode": mode}).to_string(),
                    );
                }
            } else if cmd == "snapshot" {
                let source = w.source_for_mode();
                if let Err(e) = w.frame(source, "manual") {
                    common::err_line(&serde_json::json!({"type": "error", "code": "write_failed", "message": e.to_string()}).to_string());
                }
            }
        });
    }

    let alive = |eof: &AtomicBool| !eof.load(Ordering::SeqCst) && !common::terminated();
    let write = |source: &str, reason: &str| {
        let mut w = match writer.lock() {
            Ok(w) => w,
            Err(p) => p.into_inner(),
        };
        if let Err(e) = w.frame(source, reason) {
            common::err_line(&serde_json::json!({"type": "error", "code": "write_failed", "message": e.to_string()}).to_string());
        }
    };

    match steps {
        Some(steps) => {
            for step in steps {
                let at = match &step {
                    Step::Frame { at_ms, .. }
                    | Step::Crash { at_ms }
                    | Step::Error { at_ms, .. } => *at_ms,
                    Step::ReadyDelayMs { .. } => continue,
                };
                while alive(&eof) && t0.elapsed() < common::scaled(at) {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                if !alive(&eof) {
                    return Ok(ExitCode::SUCCESS);
                }
                match step {
                    Step::Frame {
                        source,
                        reason,
                        title,
                        ..
                    } => {
                        if let Some(t) = title {
                            common::err_line(&format!("[keyframes] window title: {t}"));
                        }
                        write(&source, &reason);
                    }
                    Step::Crash { .. } => {
                        common::err_line("[keyframes] fake crash");
                        return Ok(ExitCode::from(1));
                    }
                    Step::Error { code, .. } => {
                        common::err_line(&serde_json::json!({"type": "error", "code": code, "message": format!("fake {code}")}).to_string());
                    }
                    Step::ReadyDelayMs { .. } => {}
                }
            }
        }
        None => {
            write("teams_window", "first");
            let interval = common::scaled(u64::from(cli.interval_ms.max(1)));
            let mut next = Instant::now() + interval;
            while alive(&eof) {
                if Instant::now() >= next {
                    let source = match writer.lock() {
                        Ok(w) => w.source_for_mode(),
                        Err(p) => p.into_inner().source_for_mode(),
                    };
                    write(source, "change");
                    next += interval;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            return Ok(ExitCode::SUCCESS);
        }
    }
    while alive(&eof) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(ExitCode::SUCCESS)
}
