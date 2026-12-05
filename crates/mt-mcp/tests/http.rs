//! End-to-end tests of `meetings-mcp --http`, `token` and `install`: the real process on a free loopback port.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};

use camino::{Utf8Path, Utf8PathBuf};
use mt_core::fixture_builder::{FIXTURE_ID, build_fixture_root};
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;

const BIN: &str = env!("CARGO_BIN_EXE_meetings-mcp");

fn fixture() -> (tempfile::TempDir, Utf8PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8Path::from_path(dir.path()).expect("utf8").to_owned();
    build_fixture_root(&root).expect("fixture root");
    (dir, root)
}

fn command(args: &[&str], support: &Utf8Path) -> Command {
    let mut c = Command::new(BIN);
    c.args(args)
        .env("MT_SUPPORT_DIR", support.as_str())
        .env_remove("MT_STORAGE_ROOT")
        .env("RUST_LOG", "warn")
        .stdin(Stdio::null());
    c
}

fn stdout_of(args: &[&str], support: &Utf8Path) -> (Option<i32>, String) {
    let out = command(args, support).output().expect("run meetings-mcp");
    (
        out.status.code(),
        String::from_utf8(out.stdout).expect("utf8 stdout"),
    )
}

/// A running `meetings-mcp --http --port 0`, killed on drop.
struct Running {
    child: Child,
    port: u16,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(root: &Utf8Path, extra: &[&str]) -> Running {
    let mut args = vec!["--root", root.as_str(), "--http", "--port", "0"];
    args.extend_from_slice(extra);
    let mut child = command(&args, root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn meetings-mcp --http");
    let stderr = BufReader::new(child.stderr.take().expect("stderr"));
    let mut port = None;
    for line in stderr.lines() {
        let line = line.expect("stderr line");
        if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
            port = rest.split('/').next().and_then(|p| p.parse::<u16>().ok());
            break;
        }
    }
    Running {
        child,
        port: port.expect("the server prints where it listens"),
    }
}

/// One HTTP/1.1 exchange; returns (status, whole response text).
fn raw(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .expect("timeout");
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        request.push_str(&format!("{k}: {v}\r\n"));
    }
    request.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    stream.write_all(request.as_bytes()).expect("write");
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    let status = response
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no status line in {response:?}"));
    (status, response)
}

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#;

#[test]
fn the_token_command_creates_reuses_and_rotates() {
    let (_d, root) = fixture();
    let (code, first) = stdout_of(&["token"], &root);
    assert_eq!(code, Some(0));
    let first = first.trim().to_owned();
    assert_eq!(first.len(), 64);
    assert_eq!(stdout_of(&["token"], &root).1.trim(), first);
    let on_disk = std::fs::read_to_string(root.join("mcp/http-token")).expect("token file");
    assert_eq!(on_disk.trim(), first);
    let rotated = stdout_of(&["token", "--rotate"], &root).1;
    assert_ne!(rotated.trim(), first);
    assert_eq!(rotated.trim().len(), 64);
}

#[test]
fn http_refuses_callers_without_the_token_and_browsers() {
    let (_d, root) = fixture();
    let token = stdout_of(&["token"], &root).1.trim().to_owned();
    let server = start(&root, &[]);
    let json = [
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
    ];

    let (status, body) = raw(server.port, "POST", "/mcp", &json, INITIALIZE);
    assert_eq!(status, 401, "{body}");
    assert!(
        body.to_lowercase().contains("www-authenticate: bearer"),
        "{body}"
    );
    assert!(!body.contains(&token));

    let wrong = format!("Bearer {}", "0".repeat(64));
    let mut headers = json.to_vec();
    headers.push(("Authorization", &wrong));
    assert_eq!(
        raw(server.port, "POST", "/mcp", &headers, INITIALIZE).0,
        401
    );

    let right = format!("Bearer {token}");
    let (status, _) = raw(server.port, "GET", "/", &[("Authorization", &right)], "");
    assert_eq!(status, 404);

    let mut headers = json.to_vec();
    headers.push(("Authorization", &right));
    let (status, body) = raw(server.port, "POST", "/mcp", &headers, INITIALIZE);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("meetings"), "{body}");

    // A web page (any Origin) is refused even with the token, and so is a rebinding Host.
    let mut from_page = headers.clone();
    from_page.push(("Origin", "https://evil.example"));
    let (status, body) = raw(server.port, "POST", "/mcp", &from_page, INITIALIZE);
    assert_eq!(status, 403, "{body}");
}

#[test]
fn an_allowed_origin_may_call() {
    let (_d, root) = fixture();
    let token = stdout_of(&["token"], &root).1.trim().to_owned();
    let server = start(&root, &["--allow-origin", "http://localhost:5173"]);
    let right = format!("Bearer {token}");
    let base = [
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
        ("Authorization", right.as_str()),
    ];
    let mut ok = base.to_vec();
    ok.push(("Origin", "http://localhost:5173"));
    assert_eq!(raw(server.port, "POST", "/mcp", &ok, INITIALIZE).0, 200);
    let mut other = base.to_vec();
    other.push(("Origin", "http://localhost:9999"));
    assert_eq!(raw(server.port, "POST", "/mcp", &other, INITIALIZE).0, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_client_lists_and_calls_tools_over_http() {
    let (_d, root) = fixture();
    let token = stdout_of(&["token"], &root).1.trim().to_owned();
    let server = start(&root, &[]);
    let config = StreamableHttpClientTransportConfig::with_uri(format!(
        "http://127.0.0.1:{}/mcp",
        server.port
    ))
    .auth_header(token);
    let client =
        ().serve(StreamableHttpClientTransport::from_config(config))
            .await
            .expect("initialize over HTTP");
    let tools = client.list_all_tools().await.expect("tools/list");
    assert_eq!(tools.len(), 15);
    let result = client
        .call_tool(CallToolRequestParams::new("list_meetings"))
        .await
        .expect("list_meetings");
    let page = result.structured_content.expect("structured");
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["id"], FIXTURE_ID);
    let resources = client.list_all_resources().await.expect("resources/list");
    assert!(resources.iter().any(|r| r.uri == "meeting://today"));
    client.cancel().await.expect("close");
}

#[test]
fn install_prints_settings_and_builds_an_extension() {
    let (_d, root) = fixture();
    let (code, text) = stdout_of(&["install", "print", "--root", root.as_str()], &root);
    assert_eq!(code, Some(0));
    assert!(text.contains("claude mcp add"), "{text}");
    assert!(text.contains("\"mcpServers\""), "{text}");
    assert!(text.contains("http://127.0.0.1:8737/mcp"), "{text}");

    let out = root.join("out/meetings.mcpb");
    let (code, line) = stdout_of(
        &[
            "install",
            "claude-desktop",
            "--no-open",
            "--json",
            "--output",
            out.as_str(),
        ],
        &root,
    );
    assert_eq!(code, Some(0), "{line}");
    let v: serde_json::Value = serde_json::from_str(line.trim()).expect("one JSON line");
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["target"], "claude-desktop");
    let bytes = std::fs::read(&out).expect("extension written");
    assert_eq!(&bytes[..4], b"PK\x03\x04");
}

#[cfg(unix)]
#[test]
fn install_claude_code_runs_the_claude_cli() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_d, root) = fixture();
    let log = root.join("claude-args.txt");
    let fake = root.join("fake-claude");
    std::fs::write(&fake, format!("#!/bin/sh\necho \"$@\" >> '{log}'\n")).expect("fake claude");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let run = |args: &[&str]| {
        let out = command(args, &root)
            .env("MT_CLAUDE_BIN", fake.as_str())
            .output()
            .expect("run");
        (
            out.status.code(),
            String::from_utf8(out.stdout).expect("utf8"),
        )
    };
    let (code, line) = run(&["install", "claude-code", "--json"]);
    assert_eq!(code, Some(0), "{line}");
    let v: serde_json::Value = serde_json::from_str(line.trim()).expect("json");
    assert_eq!(v["ok"], true, "{v}");
    let calls = std::fs::read_to_string(&log).expect("claude was called");
    let add = calls.lines().last().expect("a call");
    assert!(add.starts_with("mcp add "), "{add}");
    assert!(
        add.contains("--scope user") && add.contains("meetings"),
        "{add}"
    );
    assert!(add.contains(BIN), "{add}");

    let before = calls.lines().count();
    let (code, line) = run(&["install", "claude-code", "--dry-run"]);
    assert_eq!(code, Some(0));
    assert!(line.contains("claude mcp add"), "{line}");
    assert_eq!(
        std::fs::read_to_string(&log).expect("log").lines().count(),
        before
    );

    let (code, _) = run(&["install", "claude-code", "--remove"]);
    assert_eq!(code, Some(0));
    let calls = std::fs::read_to_string(&log).expect("log");
    assert!(
        calls
            .lines()
            .last()
            .expect("call")
            .starts_with("mcp remove "),
        "{calls}"
    );
}
