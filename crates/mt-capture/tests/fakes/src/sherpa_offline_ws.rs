//! Fake `sherpa-onnx-ws` (offline variant, BACKEND-SPEC 7.1): one result per connection, then close.
//!
//! Wire format of the real offline server: the client sends binary frames forming
//! `[i32 LE sample_rate][i32 LE num_bytes][f32 LE samples]` (possibly split), the server answers with one JSON text
//! frame, the client sends `Done` and both close. An all-zero request (the warm-up) yields `text: ""`; otherwise the
//! next transcript line (shared across connections, cycling). argv is lenient like the online fake; knobs:
//! `--transcript=<file>`, `--crash-after-ms=<n>`, `--refuse-port`.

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
const VALUE_FLAGS: &[&str] = &["port", "transcript", "crash-after-ms"];

struct Config {
    transcript: Vec<common::TranscriptLine>,
    cursor: AtomicUsize,
}

fn result_json(cfg: &Config, audio: &[u8]) -> String {
    let silent = audio
        .as_chunks::<4>()
        .0
        .iter()
        .all(|b| f32::from_le_bytes(*b).abs() < 1e-4);
    let text = if silent {
        String::new()
    } else {
        let i = cfg.cursor.fetch_add(1, Ordering::SeqCst) % cfg.transcript.len();
        cfg.transcript[i].text.clone()
    };
    let tokens: Vec<String> = text.split_whitespace().map(|w| format!(" {w}")).collect();
    let timestamps: Vec<f64> = (0..tokens.len())
        .map(|i| (i as f64 * 0.32 * 100.0).round() / 100.0)
        .collect();
    json!({
        "lang": "",
        "emotion": "",
        "event": "",
        "text": tokens.concat(),
        "timestamps": timestamps,
        "tokens": tokens,
        "words": [],
    })
    .to_string()
}

async fn serve(stream: TcpStream, cfg: Arc<Config>) -> anyhow::Result<()> {
    let ws = tokio_tungstenite::accept_async(stream)
        .await
        .context("websocket handshake")?;
    let (mut tx, mut rx) = ws.split();
    let mut buf: Vec<u8> = Vec::new();
    let mut answered = false;
    while let Some(msg) = rx.next().await {
        match msg.context("websocket read")? {
            Message::Binary(b) if !answered => {
                buf.extend_from_slice(&b);
                if buf.len() >= 8 {
                    let rate = i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                    let n = usize::try_from(i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]))
                        .unwrap_or(0);
                    if buf.len() >= 8 + n {
                        if rate != 16_000 {
                            common::err_line(&format!(
                                "offline-websocket-server-impl.cc:Decode:80 unexpected sample rate {rate}"
                            ));
                        }
                        tx.send(Message::text(result_json(&cfg, &buf[8..8 + n])))
                            .await?;
                        answered = true;
                    }
                }
            }
            Message::Text(t) if t.as_str() == "Done" => {
                let _ = tx.send(Message::Close(None)).await;
                break;
            }
            Message::Close(_) => break,
            _ => {}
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
        cursor: AtomicUsize::new(0),
    });
    println!(
        "OfflineRecognizerConfig(feat_config=FeatureExtractorConfig(sampling_rate=16000, feature_dim=80), fake=true, args={:?})",
        std::env::args().skip(1).collect::<Vec<_>>()
    );
    if args.flag("refuse-port") {
        common::err_line(&format!(
            "offline-websocket-server-impl.cc:Run:290 Failed to listen on port {port}: Address already in use"
        ));
        return Ok(ExitCode::from(1));
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("tokio runtime")?;
    rt.block_on(async move {
        let listener = match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(l) => l,
            Err(e) => {
                common::err_line(&format!(
                    "offline-websocket-server-impl.cc:Run:290 Failed to listen on port {port}: {e} (Address already in use)"
                ));
                return Ok(ExitCode::from(1));
            }
        };
        if let Some(ms) = args.parsed::<u64>("crash-after-ms")? {
            common::crash_after(ms, 134, "terminate called after throwing an instance of 'std::runtime_error'\n  what():  fake crash");
        }
        common::err_line("offline-websocket-server.cc:main:75 Started!");
        common::err_line(&format!("offline-websocket-server.cc:main:76 Listening on: {port}"));
        common::err_line("offline-websocket-server.cc:main:77 Number of work threads: 3");
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = accepted.context("accept")?;
                    let cfg = cfg.clone();
                    tokio::spawn(async move {
                        if let Err(e) = serve(stream, cfg).await {
                            common::err_line(&format!("offline-websocket-server-impl.cc:OnMessage:110 connection ended: {e}"));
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
