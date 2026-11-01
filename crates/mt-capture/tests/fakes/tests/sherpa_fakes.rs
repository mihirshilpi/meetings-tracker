//! Protocol tests of the sherpa fakes (BACKEND-SPEC 7.1): readiness line, WebSocket wire format, `Done`/`Done!`,
//! diarizer output and failure knobs. The binaries are the ones cargo built for this package.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

const ONLINE: &str = env!("CARGO_BIN_EXE_sherpa-onnx-online-ws");
const OFFLINE: &str = env!("CARGO_BIN_EXE_sherpa-onnx-ws");
const DIARIZE: &str = env!("CARGO_BIN_EXE_sherpa-onnx-diarize");

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    l.local_addr().expect("addr").port()
}

fn fixture(name: &str) -> String {
    format!("{}/../fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

/// Kills the child on drop.
struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Spawns a server with the real argv shape and waits for `Listening on:` on stderr.
fn spawn_server(bin: &str, port: u16, extra: &[&str]) -> Proc {
    let mut child = Command::new(bin)
        .args([
            "--tokens=/m/tokens.txt",
            "--encoder=/m/encoder.int8.onnx",
            "--decoder=/m/decoder.int8.onnx",
            "--joiner=/m/joiner.int8.onnx",
            &format!("--port={port}"),
            "--num-threads=2",
            "--num-work-threads=2",
            "--enable-endpoint=true",
            "--rule1-min-trailing-silence=2.4",
        ])
        .args(extra)
        .env("MT_FAKE_TIME_SCALE", "0.05")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let stderr = child.stderr.take().expect("stderr");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let line = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("server never printed Listening on:");
        if let Some(rest) = line.split("Listening on:").nth(1) {
            assert_eq!(rest.trim(), port.to_string());
            break;
        }
    }
    Proc(child)
}

fn f32_frames(seconds: f32, amplitude: f32) -> Vec<Vec<u8>> {
    let n = (16_000.0 * seconds) as usize;
    let samples: Vec<u8> = (0..n)
        .flat_map(|i| (amplitude * (i as f32 * 0.17).sin()).to_le_bytes())
        .collect();
    samples.chunks(6_400).map(<[u8]>::to_vec).collect()
}

#[tokio::test]
async fn online_server_streams_results_and_answers_done() {
    let port = free_port();
    let _p = spawn_server(ONLINE, port, &["--bytes-per-result=16000"]);
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}"))
        .await
        .expect("connect");
    let (mut tx, mut rx) = ws.split();
    for f in f32_frames(4.0, 0.3) {
        tx.send(Message::binary(f)).await.expect("send");
    }
    tx.send(Message::text("Done")).await.expect("done");
    let mut results = Vec::new();
    let mut done = false;
    while let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(5), rx.next()).await {
        if let Message::Text(t) = msg {
            if t.as_str() == "Done!" {
                done = true;
                break;
            }
            let v: serde_json::Value = serde_json::from_str(t.as_str()).expect("json result");
            results.push(v);
        }
    }
    assert!(done, "no Done!");
    assert!(results.len() >= 4, "{results:?}");
    for key in [
        "text",
        "tokens",
        "timestamps",
        "segment",
        "start_time",
        "is_final",
    ] {
        assert!(results[0].get(key).is_some(), "missing {key}");
    }
    let finals: Vec<_> = results.iter().filter(|r| r["is_final"] == true).collect();
    assert!(!finals.is_empty());
    // Segments advance after each final; start_time is non-decreasing.
    let segs: Vec<u64> = finals
        .iter()
        .map(|r| r["segment"].as_u64().expect("segment"))
        .collect();
    assert!(segs.windows(2).all(|w| w[1] == w[0] + 1), "{segs:?}");
    let starts: Vec<f64> = results
        .iter()
        .map(|r| r["start_time"].as_f64().expect("start"))
        .collect();
    assert!(starts.windows(2).all(|w| w[1] >= w[0]), "{starts:?}");
    // The last message before Done! is final (Done flushes the open segment).
    assert_eq!(results.last().map(|r| r["is_final"] == true), Some(true));
}

#[tokio::test]
async fn online_server_never_done_truncation_path() {
    let port = free_port();
    let _p = spawn_server(ONLINE, port, &["--never-done"]);
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}"))
        .await
        .expect("connect");
    let (mut tx, mut rx) = ws.split();
    for f in f32_frames(1.0, 0.3) {
        tx.send(Message::binary(f)).await.expect("send");
    }
    tx.send(Message::text("Done")).await.expect("done");
    let mut saw_done = false;
    while let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_millis(800), rx.next()).await
    {
        if matches!(&msg, Message::Text(t) if t.as_str() == "Done!") {
            saw_done = true;
        }
    }
    assert!(!saw_done);
}

#[test]
fn online_server_refuse_port_fails_fast() {
    let out = Command::new(ONLINE)
        .args(["--port=6006", "--refuse-port", "--num-threads=2"])
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Failed to") && stderr.contains("Address already in use"),
        "{stderr}"
    );
}

#[tokio::test]
async fn offline_server_one_result_per_connection() {
    let port = free_port();
    let _p = spawn_server(OFFLINE, port, &["--model-type=nemo_transducer"]);
    for (amplitude, expect_text) in [(0.0f32, false), (0.3, true)] {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}"))
            .await
            .expect("connect");
        let (mut tx, mut rx) = ws.split();
        let audio: Vec<u8> = f32_frames(1.0, amplitude).concat();
        let mut req = Vec::new();
        req.extend_from_slice(&16_000i32.to_le_bytes());
        req.extend_from_slice(&(audio.len() as i32).to_le_bytes());
        req.extend_from_slice(&audio);
        for chunk in req.chunks(32_000) {
            tx.send(Message::binary(chunk.to_vec()))
                .await
                .expect("send");
        }
        let msg = tokio::time::timeout(Duration::from_secs(5), rx.next())
            .await
            .expect("result in time")
            .expect("message")
            .expect("ok");
        let Message::Text(t) = msg else {
            panic!("expected text, got {msg:?}")
        };
        let v: serde_json::Value = serde_json::from_str(t.as_str()).expect("json");
        let text = v["text"].as_str().expect("text");
        assert_eq!(!text.is_empty(), expect_text, "{v}");
        tx.send(Message::text("Done")).await.expect("done");
    }
}

fn diarize(args: &[&str]) -> std::process::Output {
    Command::new(DIARIZE)
        .args([
            "--segmentation.pyannote-model=/m/model.onnx",
            "--embedding.model=/m/emb.onnx",
            "--clustering.num-clusters=-1",
            "--clustering.cluster-threshold=0.55",
            "--min-duration-on=0.2",
            "--min-duration-off=0.5",
            "--num-threads=2",
        ])
        .args(args)
        .env("MT_FAKE_TIME_SCALE", "0.01")
        .output()
        .expect("run diarize")
}

fn segment_lines(stdout: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter(|l| l.contains(" -- ") && l.contains("speaker_"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn diarize_prints_scripted_segments_and_progress() {
    let script = format!("--script={}", fixture("diarize-10min.txt"));
    let out = diarize(&[&script, "/m/system.wav"]);
    assert_eq!(out.status.code(), Some(0));
    let lines = segment_lines(&out.stdout);
    let expected = std::fs::read_to_string(fixture("diarize-10min.txt")).expect("fixture");
    assert_eq!(
        lines.len(),
        expected.lines().filter(|l| !l.trim().is_empty()).count()
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("progress 100.00%"), "{stderr}");
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|l| l == "Started")
    );
}

#[test]
fn diarize_derives_alternating_speakers_from_the_wav() {
    let out = diarize(&[&fixture("speech-like-16k-30s.wav")]);
    assert_eq!(out.status.code(), Some(0));
    let lines = segment_lines(&out.stdout);
    assert_eq!(lines.len(), 6, "{lines:?}");
    assert!(lines[0].ends_with("speaker_00") && lines[1].ends_with("speaker_01"));
}

#[test]
fn diarize_exit_code_prints_no_segments() {
    let out = diarize(&["--exit-code", "3", "/m/system.wav"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(segment_lines(&out.stdout).is_empty());
}

#[test]
fn diarize_hang_keeps_running_until_killed() {
    let mut child = Command::new(DIARIZE)
        .args(["--hang", "/m/system.wav"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        child.try_wait().expect("try_wait").is_none(),
        "--hang exited"
    );
    child.kill().expect("kill");
    let _ = child.wait();
}
