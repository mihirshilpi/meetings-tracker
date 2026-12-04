//! The live tools end to end: the real `meetings-mcp` process over stdio, talking to a real live feed server.

use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use mt_live::LiveFeed;
use mt_live::hub::app_events as ev;
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_meetings-mcp");

async fn spawn(support: &Utf8Path) -> RunningService<RoleClient, ()> {
    let transport = TokioChildProcess::new(tokio::process::Command::new(BIN).configure(|cmd| {
        cmd.arg("--root")
            .arg(support.as_str())
            .env("MT_SUPPORT_DIR", support.as_str())
            .env("RUST_LOG", "warn")
            .kill_on_drop(true);
    }))
    .expect("spawn");
    ().serve(transport).await.expect("initialize")
}

async fn call(
    client: &RunningService<RoleClient, ()>,
    name: &'static str,
    args: Value,
) -> CallToolResult {
    let mut p = CallToolRequestParams::new(name);
    if let Value::Object(map) = args {
        p = p.with_arguments(map);
    }
    client.call_tool(p).await.expect("call_tool")
}

fn text(r: &CallToolResult) -> String {
    r.content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn support() -> (tempfile::TempDir, Utf8PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8Path::from_path(dir.path()).expect("utf8").to_owned();
    (dir, root)
}

#[tokio::test]
async fn with_the_feed_off_the_tools_say_how_to_turn_it_on() {
    let (_d, root) = support();
    let client = spawn(&root).await;
    for (name, args) in [
        ("get_live_status", json!({})),
        ("get_live_transcript", json!({})),
        ("show_card", json!({"title": "x"})),
    ] {
        let r = call(&client, name, args).await;
        assert_eq!(r.is_error, Some(true), "{name}");
        assert!(
            text(&r).contains("Settings > Live Feed"),
            "{name}: {}",
            text(&r)
        );
    }
    client.cancel().await.expect("shutdown");
}

#[tokio::test]
async fn follows_a_meeting_and_shows_a_card() {
    let (_d, root) = support();
    let feed = LiveFeed::new_for_tests(root.join("live").into_std_path_buf());
    let mut cfg = feed.config();
    cfg.enabled = true;
    cfg.port = 0;
    assert!(feed.apply(cfg).await.expect("apply").running);
    let hub = feed.hub().clone();
    let say = |n: u64, key: &str, name: Option<&str>, text: &str| {
        hub.ingest(
            ev::FEED_SEGMENT,
            &json!({"meeting_id": "m1", "id": format!("s-{n}"), "offset_ms": n * 1000, "duration_ms": 900,
                    "source": if key == "me" { "mic" } else { "system" }, "speaker_key": key, "speaker": name, "text": text}),
        );
    };

    let client = spawn(&root).await;
    let r = call(&client, "get_live_status", json!({})).await;
    let v: Value = serde_json::from_str(&text(&r)).expect("json");
    assert_eq!(v["live"], false);
    assert_eq!(v["meeting"], Value::Null);

    hub.ingest(
        ev::CALL_DETECTED,
        &json!({"call_id": "c", "title": "Weekly sync"}),
    );
    hub.ingest(
        ev::RECORDING_STARTED,
        &json!({"meeting_id": "m1", "started_at": "2026-12-03T10:00:00Z", "app": "teams", "call_id": "c"}),
    );
    say(12, "s1", Some("Priya"), "Can we ship on Friday?");
    say(15, "me", None, "Only if QA signs off.");

    let r = call(&client, "get_live_status", json!({})).await;
    let v: Value = serde_json::from_str(&text(&r)).expect("json");
    assert_eq!(v["live"], true);
    assert_eq!(v["meeting"]["title"], "Weekly sync");
    assert_eq!(v["cursor"], 3);

    let r = call(&client, "get_live_transcript", json!({})).await;
    assert_eq!(
        text(&r),
        "--- meeting started: Weekly sync ---\n[00:12] Priya: Can we ship on Friday?\n[00:15] Me: Only if QA signs off.\ncursor=3"
    );

    // Nothing new: returns at once without wait_s, and waits for speech with it.
    let r = call(&client, "get_live_transcript", json!({"since": 3})).await;
    assert!(text(&r).starts_with("(Nothing new."), "{}", text(&r));
    let hub2 = hub.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        hub2.ingest(
            ev::FEED_SEGMENT,
            &json!({"meeting_id": "m1", "id": "s-20", "offset_ms": 20_000, "duration_ms": 900, "source": "system",
                    "speaker_key": "s1", "speaker": "Priya", "text": "What was Q3 revenue?"}),
        );
    });
    let t = std::time::Instant::now();
    let r = call(
        &client,
        "get_live_transcript",
        json!({"since": 3, "wait_s": 20}),
    )
    .await;
    assert!(t.elapsed() < Duration::from_secs(10));
    assert_eq!(text(&r), "[00:20] Priya: What was Q3 revenue?\ncursor=4");

    let r = call(
        &client,
        "get_live_transcript",
        json!({"since_ms": 15_000, "format": "json"}),
    )
    .await;
    let page = r.structured_content.expect("structured");
    assert_eq!(page["events"].as_array().map(Vec::len), Some(2));
    assert_eq!(page["events"][0]["data"]["is_me"], true);

    let r = call(
        &client,
        "get_live_transcript",
        json!({"since": 1, "since_ms": 1}),
    )
    .await;
    assert_eq!(r.is_error, Some(true));
    let r = call(&client, "get_live_transcript", json!({"format": "xml"})).await;
    assert_eq!(r.is_error, Some(true));

    let r = call(
        &client,
        "show_card",
        json!({"title": "Q3 revenue was $4.2M", "kind": "answer", "body": "From the October board deck.", "ttl_s": 60, "segment_id": "s-20"}),
    )
    .await;
    assert_ne!(r.is_error, Some(true), "{}", text(&r));
    let cards = hub.cards();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].title, "Q3 revenue was $4.2M");
    assert_eq!(cards[0].source.as_deref(), Some("Claude"));
    assert_eq!(cards[0].meeting_id.as_deref(), Some("m1"));
    assert!(text(&r).contains(&cards[0].id));

    let r = call(
        &client,
        "show_card",
        json!({"title": "x", "url": "file:///etc/passwd"}),
    )
    .await;
    assert_eq!(r.is_error, Some(true));
    assert!(text(&r).contains("http"), "{}", text(&r));
    let r = call(
        &client,
        "show_card",
        json!({"title": "x", "kind": "banner"}),
    )
    .await;
    assert_eq!(r.is_error, Some(true));

    client.cancel().await.expect("shutdown");
}
