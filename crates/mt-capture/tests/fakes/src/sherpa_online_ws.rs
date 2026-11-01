//! Fake `sherpa-onnx-online-ws` (BACKEND-SPEC 7.1): binds `--port`, prints `Listening on: <port>` on stderr, accepts
//! WS connections, emits scripted result frames per N bytes received, answers `Done` with `Done!`.
//!
//! argv is parsed leniently so the real server's flags (6.2: `--tokens=… --num-threads=…`) are accepted. Fake knobs:
//! `--transcript=<file>` (one segment per line, or `{"text", "partial_steps"}` JSON lines; cycles when exhausted),
//! `--bytes-per-result=<n>` (default 32 000 = 0.5 s of f32 audio), `--never-done` (truncation path),
//! `--crash-after-ms=<n>` (scaled), `--refuse-port` (bind failure). `MT_FAKE_SHERPA_READY_DELAY_MS=<n>` (wall-clock
//! ms, not scaled) holds the server back that long before it listens, like a cold model load. Each result frame has the upstream
//! `OnlineRecognizerResult::AsJsonString` shape: `text, tokens, timestamps, ys_probs, lm_probs, context_scores,
//! segment, start_time, is_final`. Segment lines are shared across connections so two sources get different text.

#[path = "common.rs"]
mod common;

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Context;
use futures::{SinkExt, StreamExt};
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;

/// Flags that take a separate value when written as `--flag value`.
const VALUE_FLAGS: &[&str] = &["port", "transcript", "crash-after-ms", "bytes-per-result"];

/// Wall-clock delay before the server listens (a slow model load).
const ENV_READY_DELAY_MS: &str = "MT_FAKE_SHERPA_READY_DELAY_MS";

/// Bytes of f32 audio per second at 16 kHz.
const BYTES_PER_SECOND: f64 = 64_000.0;

struct Config {
    transcript: Vec<common::TranscriptLine>,
    bytes_per_result: usize,
    never_done: bool,
    cursor: AtomicUsize,
}

/// The segment being decoded on one connection.
struct Current {
    words: Vec<String>,
    revealed: usize,
    step: usize,
    start_time: f64,
}

struct Conn {
    cfg: Arc<Config>,
    total_bytes: usize,
    pending: usize,
    segment: u32,
    current: Option<Current>,
}

impl Conn {
    fn result(&self, cur: &Current, is_final: bool) -> String {
        let words = &cur.words[..cur.revealed];
        let tokens: Vec<String> = words.iter().map(|w| format!(" {w}")).collect();
        let timestamps: Vec<f64> = (0..words.len())
            .map(|i| (i as f64 * 0.32 * 100.0).round() / 100.0)
            .collect();
        json!({
            "text": tokens.concat(),
            "tokens": tokens,
            "timestamps": timestamps,
            "ys_probs": [],
            "lm_probs": [],
            "context_scores": [],
            "segment": self.segment,
            "start_time": (cur.start_time * 100.0).round() / 100.0,
            "is_final": is_final,
        })
        .to_string()
    }

    /// One decode tick: reveal more of the current segment (or start the next one).
    fn tick(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        let cur = match self.current.take() {
            Some(c) => c,
            None => {
                let i = self.cfg.cursor.fetch_add(1, Ordering::SeqCst) % self.cfg.transcript.len();
                let line = &self.cfg.transcript[i];
                let words: Vec<String> = line.text.split_whitespace().map(str::to_owned).collect();
                let steps = line.partial_steps.max(1);
                Current {
                    step: words.len().div_ceil(steps).max(1),
                    words,
                    revealed: 0,
                    start_time: (self.total_bytes - self.pending) as f64 / BYTES_PER_SECOND,
                }
            }
        };
        let mut cur = cur;
        cur.revealed = (cur.revealed + cur.step).min(cur.words.len());
        if cur.revealed >= cur.words.len() {
            out.push(self.result(&cur, true));
            self.segment += 1;
        } else {
            out.push(self.result(&cur, false));
            self.current = Some(cur);
        }
        out
    }

    fn on_audio(&mut self, n: usize) -> Vec<String> {
        self.total_bytes += n;
        self.pending += n;
        let mut out = Vec::new();
        while self.pending >= self.cfg.bytes_per_result {
            self.pending -= self.cfg.bytes_per_result;
            out.extend(self.tick());
        }
        out
    }

    /// `Done`: finalise the open segment.
    fn on_done(&mut self) -> Vec<String> {
        match self.current.take() {
            Some(mut cur) => {
                cur.revealed = cur.words.len();
                let r = self.result(&cur, true);
                self.segment += 1;
                vec![r]
            }
            None => Vec::new(),
        }
    }
}

async fn serve(stream: TcpStream, cfg: Arc<Config>) -> anyhow::Result<()> {
    let ws = tokio_tungstenite::accept_async(stream)
        .await
        .context("websocket handshake")?;
    let (mut tx, mut rx) = ws.split();
    let mut conn = Conn {
        cfg: cfg.clone(),
        total_bytes: 0,
        pending: 0,
        segment: 0,
        current: None,
    };
    while let Some(msg) = rx.next().await {
        let replies = match msg.context("websocket read")? {
            Message::Binary(b) => conn.on_audio(b.len()),
            Message::Text(t) if t.as_str() == "Done" => {
                let mut r = conn.on_done();
                for line in r.drain(..) {
                    tx.send(Message::text(line)).await?;
                }
                if !cfg.never_done {
                    tx.send(Message::text("Done!")).await?;
                }
                continue;
            }
            Message::Text(_) => Vec::new(),
            Message::Close(_) => break,
            _ => Vec::new(),
        };
        for line in replies {
            tx.send(Message::text(line)).await?;
        }
    }
    Ok(())
}

fn main() -> anyhow::Result<ExitCode> {
    let args = common::LenientArgs::from_env(VALUE_FLAGS);
    common::install_signal_handlers(false)?;
    let port: u16 = args.parsed("port")?.context("--port is required")?;
    let cfg = Arc::new(Config {
        transcript: common::load_transcript(args.value("transcript"))?,
        bytes_per_result: args
            .parsed::<usize>("bytes-per-result")?
            .unwrap_or(32_000)
            .max(1),
        never_done: args.flag("never-done"),
        cursor: AtomicUsize::new(0),
    });
    println!(
        "OnlineRecognizerConfig(feat_config=FeatureExtractorConfig(sampling_rate=16000, feature_dim=80), fake=true, args={:?})",
        std::env::args().skip(1).collect::<Vec<_>>()
    );
    if args.flag("refuse-port") {
        common::err_line(&format!(
            "online-websocket-server-impl.cc:Run:301 Failed to listen on port {port}: Address already in use"
        ));
        return Ok(ExitCode::from(1));
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("tokio runtime")?;
    let ready_delay_ms = std::env::var(ENV_READY_DELAY_MS)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0);
    rt.block_on(async move {
        if ready_delay_ms > 0 {
            common::err_line(&format!("fake: loading models for {ready_delay_ms} ms"));
            tokio::time::sleep(std::time::Duration::from_millis(ready_delay_ms)).await;
        }
        let listener = match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(l) => l,
            Err(e) => {
                common::err_line(&format!(
                    "online-websocket-server-impl.cc:Run:301 Failed to listen on port {port}: {e} (Address already in use)"
                ));
                return Ok(ExitCode::from(1));
            }
        };
        if let Some(ms) = args.parsed::<u64>("crash-after-ms")? {
            common::crash_after(ms, 134, "terminate called after throwing an instance of 'std::runtime_error'\n  what():  fake crash");
        }
        common::err_line("online-websocket-server.cc:main:87 Started!");
        common::err_line(&format!("online-websocket-server.cc:main:88 Listening on: {port}"));
        common::err_line("online-websocket-server.cc:main:89 Number of work threads: 2");
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = accepted.context("accept")?;
                    let cfg = cfg.clone();
                    tokio::spawn(async move {
                        if let Err(e) = serve(stream, cfg).await {
                            common::err_line(&format!("online-websocket-server-impl.cc:OnMessage:120 connection ended: {e}"));
                        }
                    });
                }
                _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => {
                    if common::terminated() {
                        return Ok(ExitCode::SUCCESS);
                    }
                }
            }
        }
    })
}
