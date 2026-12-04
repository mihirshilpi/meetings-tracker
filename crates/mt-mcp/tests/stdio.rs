//! End-to-end tests of the `meetings-mcp` binary over stdio (BACKEND-SPEC 7.2 `mt-mcp` rows `check` and `schema`):
//! the real process, the real rmcp client, a fixture storage root from `mt_core::fixture_builder`.

use std::process::{Command, Stdio};

use camino::{Utf8Path, Utf8PathBuf};
use mt_core::fixture_builder::{FIXTURE_ID, build_fixture_root};
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, ReadResourceRequestParams, ResourceContents};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};

const BIN: &str = env!("CARGO_BIN_EXE_meetings-mcp");
const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/tools-list.json");

fn fixture() -> (tempfile::TempDir, Utf8PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8Path::from_path(dir.path()).expect("utf8").to_owned();
    build_fixture_root(&root).expect("fixture root");
    (dir, root)
}

/// Runs the binary synchronously with a hermetic support dir (logs stay in the temp dir).
fn run(args: &[&str], support: &Utf8Path) -> std::process::Output {
    Command::new(BIN)
        .args(args)
        .env("MT_SUPPORT_DIR", support.as_str())
        .env_remove("MT_STORAGE_ROOT")
        .env("RUST_LOG", "warn")
        .stdin(Stdio::null())
        .output()
        .expect("run meetings-mcp")
}

fn one_json_line(out: &std::process::Output) -> serde_json::Value {
    let stdout = String::from_utf8(out.stdout.clone()).expect("utf8 stdout");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "exactly one stdout line, got {stdout:?}");
    serde_json::from_str(lines[0]).expect("stdout is JSON")
}

#[test]
fn check_on_a_good_root() {
    let (_d, root) = fixture();
    let out = run(&["--root", root.as_str(), "--check"], &root);
    assert_eq!(out.status.code(), Some(0));
    let v = one_json_line(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["meetings"], 1);
    assert_eq!(v["root"], root.as_str());
}

#[test]
fn check_on_a_missing_root_reports_ok_false_and_exits_0() {
    let (_d, root) = fixture();
    let missing = root.join("does-not-exist");
    let out = run(&["--check", &format!("--root={missing}")], &root);
    assert_eq!(out.status.code(), Some(0));
    let v = one_json_line(&out);
    assert_eq!(v["ok"], false);
    assert!(
        v["error"]
            .as_str()
            .is_some_and(|e| e.contains("does not exist")),
        "{v}"
    );
}

#[test]
fn check_uses_the_storage_root_env_var() {
    let (_d, root) = fixture();
    let out = Command::new(BIN)
        .arg("--check")
        .env("MT_SUPPORT_DIR", root.as_str())
        .env("MT_STORAGE_ROOT", root.as_str())
        .env("RUST_LOG", "warn")
        .output()
        .expect("run");
    let v = one_json_line(&out);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["meetings"], 1);
}

#[test]
fn usage_errors_exit_2_and_version_prints() {
    let (_d, root) = fixture();
    let out = run(&["--root"], &root);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "nothing on stdout");
    let out = run(&["--bogus"], &root);
    assert_eq!(out.status.code(), Some(2));
    let out = run(&["--version"], &root);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        env!("CARGO_PKG_VERSION")
    );
}

#[tokio::test]
async fn serves_tools_and_resources_over_stdio() {
    let (_d, root) = fixture();
    let support = root.clone();
    let transport = TokioChildProcess::new(tokio::process::Command::new(BIN).configure(|cmd| {
        cmd.arg("--root")
            .arg(root.as_str())
            .env("MT_SUPPORT_DIR", support.as_str())
            .env("RUST_LOG", "warn")
            .kill_on_drop(true);
    }))
    .expect("spawn");
    let client = ().serve(transport).await.expect("initialize");

    let info = client.peer_info().expect("server info");
    let info = serde_json::to_value(info).expect("json");
    assert_eq!(info["serverInfo"]["name"], "meetings-mcp");

    // schema: tools/list on the wire equals the golden snapshot.
    let mut tools = client.list_all_tools().await.expect("tools/list");
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    let actual = serde_json::to_value(&tools).expect("json");
    let golden: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(GOLDEN).expect("golden"))
            .expect("golden json");
    assert_eq!(
        actual, golden,
        "wire tools/list differs from tests/golden/tools-list.json"
    );

    let call = |name: &'static str, args: serde_json::Value| {
        let params = CallToolRequestParams::new(name)
            .with_arguments(args.as_object().cloned().unwrap_or_default());
        client.call_tool(params)
    };

    let r = call("list_meetings", serde_json::json!({}))
        .await
        .expect("list_meetings");
    assert_ne!(r.is_error, Some(true));
    let list = r.structured_content.expect("structured");
    assert_eq!(list["items"][0]["id"], FIXTURE_ID);
    assert_eq!(list["total"], 1);
    assert!(list["next_cursor"].is_null());

    let r = call("get_meeting", serde_json::json!({ "id": FIXTURE_ID }))
        .await
        .expect("get_meeting");
    let md = r.content[0].as_text().expect("text").text.clone();
    assert!(md.starts_with("# Q4 planning sync"), "{md}");

    let r = call(
        "search_transcripts",
        serde_json::json!({ "query": "load test", "limit": 3 }),
    )
    .await
    .expect("search");
    let hits = r.structured_content.expect("structured");
    assert!(
        hits["items"]
            .as_array()
            .is_some_and(|a| !a.is_empty() && a.len() <= 3),
        "{hits}"
    );

    let r = call(
        "get_frame",
        serde_json::json!({ "id": FIXTURE_ID, "frame": 0 }),
    )
    .await
    .expect("get_frame");
    let image = r
        .content
        .iter()
        .find_map(|c| c.as_image())
        .expect("image content");
    assert_eq!(image.mime_type, "image/jpeg");

    // Unknown ids are tool errors, not protocol errors or crashes.
    let r = call(
        "get_meeting",
        serde_json::json!({ "id": "2020-01-01T00-00-00Z-zzzzzz" }),
    )
    .await
    .expect("tool error result");
    assert_eq!(r.is_error, Some(true));
    let r = call("get_frames", serde_json::json!({ "id": "nope" }))
        .await
        .expect("tool error result");
    assert_eq!(r.is_error, Some(true));
    // Malformed arguments (missing `frame`) are rejected without killing the server.
    if let Ok(r) = call("get_frame", serde_json::json!({ "id": FIXTURE_ID })).await {
        assert_eq!(r.is_error, Some(true), "{r:?}");
    }

    let resources = client.list_all_resources().await.expect("resources/list");
    assert_eq!(resources.len(), 3);
    assert_eq!(resources[0].uri, "meeting://latest/transcript.md");
    let read = client
        .read_resource(ReadResourceRequestParams::new(resources[2].uri.clone()))
        .await
        .expect("resources/read");
    assert!(
        matches!(&read.contents[0], ResourceContents::TextResourceContents { text, .. } if text.starts_with("# Q4"))
    );
    let templates = client
        .list_all_resource_templates()
        .await
        .expect("templates");
    assert_eq!(templates.len(), 4);
    let err = client
        .read_resource(ReadResourceRequestParams::new(format!(
            "meeting://{FIXTURE_ID}/frames/42.jpg"
        )))
        .await;
    assert!(err.is_err(), "out-of-range frame is a resource error");

    // The newer tools, prompts and completion on the wire.
    let r = call(
        "find_mentions",
        serde_json::json!({ "meeting_id": FIXTURE_ID, "kinds": ["deadline"], "speaker": "tom" }),
    )
    .await
    .expect("find_mentions");
    let mentions = r.structured_content.expect("structured");
    assert_eq!(
        mentions["items"][0]["text"],
        "They promised comments by Friday."
    );
    let r = call(
        "get_transcript_context",
        serde_json::json!({ "id": FIXTURE_ID, "offset_ms": 82000, "before_s": 5, "after_s": 5 }),
    )
    .await
    .expect("context");
    assert!(
        r.content[0]
            .as_text()
            .is_some_and(|t| t.text.contains("They promised comments by Friday."))
    );
    let r = call("get_status", serde_json::json!({}))
        .await
        .expect("get_status");
    assert_eq!(r.structured_content.expect("structured")["meetings"], 1);
    let r = call("list_speakers", serde_json::json!({ "query": "priya" }))
        .await
        .expect("list_speakers");
    assert_eq!(r.structured_content.expect("structured")["total"], 1);
    let r = call(
        "get_recent_activity",
        serde_json::json!({ "since": "2026-10-31" }),
    )
    .await
    .expect("activity");
    assert_eq!(
        r.structured_content.expect("structured")["finished"][0]["id"],
        FIXTURE_ID
    );
    let r = call(
        "get_frames",
        serde_json::json!({ "id": FIXTURE_ID, "previews": true, "limit": 2 }),
    )
    .await
    .expect("previews");
    assert_eq!(
        r.content.iter().filter(|c| c.as_image().is_some()).count(),
        2
    );
    assert!(r.structured_content.expect("structured")["next_cursor"].is_string());

    let prompts = client.list_all_prompts().await.expect("prompts/list");
    assert_eq!(prompts.len(), 5);
    let prompt = client
        .get_prompt(rmcp::model::GetPromptRequestParams::new("action_items"))
        .await
        .expect("prompts/get");
    assert_eq!(prompt.messages.len(), 2);
    let done = client
        .complete(rmcp::model::CompleteRequestParams::new(
            rmcp::model::Reference::for_prompt("prepare_for_meeting"),
            rmcp::model::ArgumentInfo::new("person", "pri"),
        ))
        .await
        .expect("completion/complete");
    assert_eq!(done.completion.values, ["Priya Natarajan"]);
    let caps = serde_json::to_value(client.peer_info().expect("info")).expect("json");
    assert_eq!(caps["capabilities"]["resources"]["listChanged"], true);
    assert!(caps["capabilities"]["prompts"].is_object());
    assert!(caps["capabilities"]["completions"].is_object());

    // Still alive after the errors.
    let r = call("get_frames", serde_json::json!({ "id": FIXTURE_ID }))
        .await
        .expect("get_frames");
    assert_eq!(
        r.structured_content
            .and_then(|v| v["items"].as_array().map(Vec::len)),
        Some(5)
    );

    client.cancel().await.expect("shutdown");
}
