//! A stand-in for the app: runs the live feed server and plays a scripted meeting through it, so an agent can be
//! built and tested without sitting in a call.
//!
//!     cargo run -p mt-live --example simulate
//!     cargo run -p mt-live --example simulate -- --port 47900 --speed 3 --once
//!
//! It prints the address and token, then loops the script. Cards the agent posts are printed as they arrive.

use std::time::Duration;

use mt_live::hub::app_events as ev;
use mt_live::{LiveFeed, Subscriber, kinds};
use serde_json::json;

const SCRIPT: &[(&str, &str, &str)] = &[
    (
        "s1",
        "Priya Raman",
        "Thanks for joining. Let's start with the launch date.",
    ),
    ("me", "", "Sure. Are we still aiming for the fourteenth?"),
    (
        "s2",
        "Dana Okafor",
        "That depends on QA. What was the pass rate on the last run?",
    ),
    (
        "s1",
        "Priya Raman",
        "I think it was ninety four percent, but can someone pull up the report?",
    ),
    (
        "me",
        "",
        "I'll find it. Dana, do you remember who owns the billing migration?",
    ),
    (
        "s2",
        "Dana Okafor",
        "Marcus does. He said he'd send the runbook by Thursday.",
    ),
    (
        "s1",
        "Priya Raman",
        "Okay. Action item for me, I will confirm the date with legal tomorrow.",
    ),
    (
        "s2",
        "Dana Okafor",
        "One more thing. What is our refund policy for annual plans?",
    ),
    ("me", "", "Good question, let me check."),
];

fn arg(name: &str) -> Option<String> {
    let mut it = std::env::args();
    while let Some(a) = it.next() {
        if a == name {
            return it.next();
        }
    }
    None
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let once = std::env::args().any(|a| a == "--once");
    let speed: f64 = arg("--speed").and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let dir = match arg("--dir") {
        Some(d) => std::path::PathBuf::from(d),
        None => std::env::temp_dir().join("meetings-tracker-live-sim"),
    };
    let feed = LiveFeed::new(&dir);
    let mut cfg = feed.config();
    cfg.enabled = true;
    if let Some(p) = arg("--port").and_then(|p| p.parse().ok()) {
        cfg.port = p;
    }
    if let Some(t) = arg("--token") {
        cfg.token = t;
    }
    cfg.webhook_url = arg("--webhook");
    let status = feed.apply(cfg).await?;
    if let Some(e) = &status.error {
        anyhow::bail!("{e}");
    }
    println!("Live feed simulator");
    println!("  base url  {}", status.base_url);
    println!("  websocket {}", status.ws_url);
    println!("  events    {}", status.sse_url);
    println!("  jsonl     {}", status.jsonl_path);
    println!("  token     {}", feed.config().token);
    println!("  endpoint  {}", status.endpoint_path);
    println!();

    // Show what agents send back.
    let mut sub = Subscriber::new(feed.hub(), None, false);
    tokio::spawn(async move {
        loop {
            let e = sub.next().await;
            match e.kind.as_str() {
                kinds::CARD => println!(
                    "  [card from {}] {}{}",
                    e.data["source"].as_str().unwrap_or("agent"),
                    e.data["title"].as_str().unwrap_or(""),
                    e.data["body"]
                        .as_str()
                        .map(|b| format!("\n      {b}"))
                        .unwrap_or_default()
                ),
                kinds::CARD_DISMISSED => {
                    println!("  [card {} dismissed by {}]", e.data["id"], e.data["by"])
                }
                _ => {}
            }
        }
    });

    let pause = |ms: u64| tokio::time::sleep(Duration::from_millis((ms as f64 / speed) as u64));
    let hub = feed.hub().clone();
    let mut round = 0u32;
    loop {
        round += 1;
        let id = format!("sim-{round:04}");
        let started = chrono::Utc::now();
        hub.ingest(
            ev::CALL_DETECTED,
            &json!({"call_id": id, "title": "Launch readiness (simulated)"}),
        );
        hub.ingest(
            ev::RECORDING_STARTED,
            &json!({"meeting_id": id, "started_at": started, "app": "teams", "call_id": id}),
        );
        println!("meeting {id} started");
        let mut n = 0u32;
        for (key, name, text) in SCRIPT {
            pause(900).await;
            let source = if *key == "me" { "mic" } else { "system" };
            let begin = (chrono::Utc::now() - started).num_milliseconds().max(0) as u64;
            // Words arrive a few at a time, then the finished line.
            let words: Vec<&str> = text.split(' ').collect();
            for end in (3..words.len()).step_by(3) {
                hub.ingest(
                    ev::TRANSCRIPT_PARTIAL,
                    &json!({"meeting_id": id, "source": source, "speaker_key": key, "text": words[..end].join(" ")}),
                );
                pause(450).await;
            }
            n += 1;
            let now = (chrono::Utc::now() - started).num_milliseconds().max(0) as u64;
            hub.ingest(
                ev::FEED_SEGMENT,
                &json!({
                    "meeting_id": id, "id": format!("s-{n:06}"), "offset_ms": begin, "duration_ms": now - begin,
                    "source": source, "speaker_key": key,
                    "speaker": if name.is_empty() { None } else { Some(name) },
                    "speaker_source": if *key == "me" { "mic" } else { "ax" },
                    "text": text, "truncated": false,
                }),
            );
            println!("  {}: {text}", if name.is_empty() { "Me" } else { name });
        }
        pause(1500).await;
        let dur = (chrono::Utc::now() - started).num_milliseconds();
        hub.ingest(
            ev::RECORDING_FINISHED,
            &json!({"meeting_id": id, "ended_at": chrono::Utc::now(), "duration_ms": dur}),
        );
        println!("meeting {id} ended\n");
        if once {
            pause(1500).await;
            feed.shutdown().await;
            return Ok(());
        }
        pause(4000).await;
    }
}
