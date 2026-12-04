//! End-to-end over real loopback sockets: auth, paging, long-poll, SSE, WebSocket, cards, JSONL, webhook.

use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use mt_live::client::{Client, Read};
use mt_live::hub::app_events as ev;
use mt_live::{LiveConfig, LiveFeed, NewCard, kinds};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

struct Fixture {
    _dir: tempfile::TempDir,
    feed: Arc<LiveFeed>,
    base: String,
    token: String,
    http: reqwest::Client,
}

async fn fixture(edit: impl FnOnce(&mut LiveConfig)) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let feed = LiveFeed::new_for_tests(dir.path().join("live"));
    let mut cfg = feed.config();
    cfg.enabled = true;
    cfg.port = 0;
    edit(&mut cfg);
    let status = feed.apply(cfg).await.unwrap();
    assert!(status.running, "{:?}", status.error);
    Fixture {
        base: status.base_url,
        token: feed.config().token,
        feed,
        _dir: dir,
        http: reqwest::Client::builder().no_proxy().build().unwrap(),
    }
}

fn start(f: &Fixture) {
    f.feed.hub().ingest(
        ev::RECORDING_STARTED,
        &json!({"meeting_id": "m1", "started_at": "2026-12-03T10:00:00Z", "app": "teams"}),
    );
}

fn say(f: &Fixture, n: u64, who: &str, text: &str) {
    f.feed.hub().ingest(
        ev::FEED_SEGMENT,
        &json!({
            "meeting_id": "m1", "id": format!("s-{n}"), "offset_ms": n * 1000, "duration_ms": 900,
            "source": "system", "speaker_key": if who == "Dana" { "s2" } else { "s1" }, "speaker": who, "text": text,
        }),
    );
}

impl Fixture {
    async fn get(&self, path: &str) -> (u16, Value) {
        let r = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        (status, r.json().await.unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn the_token_is_required_everywhere_but_health() {
    let f = fixture(|_| {}).await;
    let r = f
        .http
        .get(format!("{}/healthz", f.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    for path in [
        "/v1/status",
        "/v1/transcript",
        "/v1/events",
        "/v1/ws",
        "/v1/cards",
    ] {
        let r = f
            .http
            .get(format!("{}{path}", f.base))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "{path}");
        let r = f
            .http
            .get(format!("{}{path}", f.base))
            .bearer_auth("mt_wrong")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "{path}");
    }
    let r = f
        .http
        .post(format!("{}/v1/cards", f.base))
        .json(&json!({"title": "x"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    // The token also works as a query parameter, for clients that cannot set headers.
    let r = f
        .http
        .get(format!("{}/v1/status?token={}", f.base, f.token))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    // A request that names another host is refused even with the token (DNS rebinding).
    let r = f
        .http
        .get(format!("{}/v1/status", f.base))
        .bearer_auth(&f.token)
        .header("host", "evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert!(r.headers().get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn status_transcript_paging_and_text() {
    let f = fixture(|_| {}).await;
    start(&f);
    say(&f, 1, "Priya", "can we ship on Friday");
    say(&f, 2, "Dana", "only if QA signs off");

    let (code, st) = f.get("/v1/status").await;
    assert_eq!(code, 200);
    assert_eq!(st["meeting"]["id"], "m1");
    assert_eq!(st["meeting"]["state"], "recording");
    assert_eq!(st["cursor"], 3);

    let (_, page) = f.get("/v1/transcript?since=0&limit=2").await;
    assert_eq!(page["events"].as_array().unwrap().len(), 2);
    assert_eq!(page["more"], true);
    let (_, page) = f
        .get(&format!(
            "/v1/transcript?since={}&types=segment",
            page["cursor"]
        ))
        .await;
    assert_eq!(page["events"][0]["data"]["text"], "only if QA signs off");
    assert_eq!(page["events"][0]["data"]["speaker_label"], "Dana");
    assert_eq!(page["cursor"], 3);

    let (_, page) = f.get("/v1/transcript?since_ms=2000").await;
    assert_eq!(page["events"].as_array().unwrap().len(), 1);

    let r = f
        .http
        .get(format!("{}/v1/transcript?format=text", f.base))
        .bearer_auth(&f.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.headers()["x-cursor"], "3");
    let text = r.text().await.unwrap();
    assert!(
        text.contains("[00:01] Priya: can we ship on Friday\n[00:02] Dana: only if QA signs off\n"),
        "{text}"
    );
}

#[tokio::test]
async fn long_poll_wakes_on_speech() {
    let f = fixture(|_| {}).await;
    start(&f);
    let feed = f.feed.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        feed.hub().ingest(
            ev::FEED_SEGMENT,
            &json!({"meeting_id": "m1", "id": "s-9", "offset_ms": 0, "duration_ms": 1, "source": "mic", "speaker_key": "me", "text": "now"}),
        );
    });
    let t = std::time::Instant::now();
    let (_, page) = f.get("/v1/transcript?since=1&wait_ms=10000").await;
    assert!(t.elapsed() < Duration::from_secs(5));
    assert_eq!(page["events"][0]["data"]["text"], "now");
    assert_eq!(page["events"][0]["data"]["is_me"], true);
}

/// Reads SSE frames off a response until `n` events with an `event:` line have arrived.
async fn read_sse(resp: reqwest::Response, n: usize) -> Vec<(String, Option<String>, Value)> {
    let mut resp = resp;
    let mut buf = String::new();
    let mut out = Vec::new();
    while out.len() < n {
        let chunk = tokio::time::timeout(Duration::from_secs(5), resp.chunk())
            .await
            .expect("sse timed out")
            .unwrap()
            .expect("sse ended");
        buf.push_str(std::str::from_utf8(&chunk).unwrap());
        while let Some(end) = buf.find("\n\n") {
            let frame: String = buf.drain(..end + 2).collect();
            let (mut event, mut id, mut data) = (None, None, None);
            for l in frame.lines() {
                if let Some(v) = l.strip_prefix("event: ") {
                    event = Some(v.to_owned());
                } else if let Some(v) = l.strip_prefix("id: ") {
                    id = Some(v.to_owned());
                } else if let Some(v) = l.strip_prefix("data: ") {
                    data = Some(serde_json::from_str(v).unwrap());
                }
            }
            if let (Some(e), Some(d)) = (event, data) {
                out.push((e, id, d));
            }
        }
    }
    out
}

#[tokio::test]
async fn sse_replays_then_streams_and_resumes_by_last_event_id() {
    let f = fixture(|_| {}).await;
    start(&f);
    say(&f, 1, "Priya", "one");
    let resp = f
        .http
        .get(format!("{}/v1/events?since=0", f.base))
        .bearer_auth(&f.token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.headers()["content-type"], "text/event-stream");
    let feed = f.feed.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        feed.hub().ingest(
            ev::TRANSCRIPT_PARTIAL,
            &json!({"meeting_id": "m1", "source": "system", "speaker_key": "s1", "text": "tw"}),
        );
        feed.hub().ingest(
            ev::FEED_SEGMENT,
            &json!({"meeting_id": "m1", "id": "s-2", "offset_ms": 2000, "duration_ms": 1, "source": "system", "speaker_key": "s1", "text": "two"}),
        );
    });
    let got = read_sse(resp, 5).await;
    let names: Vec<_> = got.iter().map(|g| g.0.as_str()).collect();
    assert_eq!(
        names,
        [
            kinds::HELLO,
            kinds::MEETING_STARTED,
            kinds::SEGMENT,
            kinds::PARTIAL,
            kinds::SEGMENT
        ]
    );
    assert_eq!(got[0].2["data"]["status"]["meeting"]["id"], "m1");
    assert_eq!(got[2].1.as_deref(), Some("2"));
    assert_eq!(
        got[3].1, None,
        "partials carry no id, so a reconnect does not replay from them"
    );
    assert_eq!(got[3].2["data"]["speaker_label"], "Priya");
    assert_eq!(got[4].2["data"]["text"], "two");

    // Reconnect the way EventSource does.
    let resp = f
        .http
        .get(format!("{}/v1/events?partials=0", f.base))
        .bearer_auth(&f.token)
        .header("last-event-id", "2")
        .send()
        .await
        .unwrap();
    let got = read_sse(resp, 2).await;
    assert_eq!(got[1].1.as_deref(), Some("3"));
}

#[tokio::test]
async fn websocket_streams_and_takes_cards() {
    let f = fixture(|_| {}).await;
    start(&f);
    let url = format!(
        "{}/v1/ws?since=0&token={}",
        f.base.replace("http", "ws"),
        f.token
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();

    async fn next(
        ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    ) -> Value {
        loop {
            let m = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("ws timed out")
                .unwrap()
                .unwrap();
            if let Message::Text(t) = m {
                return serde_json::from_str(t.as_str()).unwrap();
            }
        }
    }

    assert_eq!(next(&mut ws).await["type"], kinds::HELLO);
    assert_eq!(next(&mut ws).await["type"], kinds::MEETING_STARTED);
    assert_eq!(f.feed.status().clients, 1);
    say(&f, 1, "Priya", "what was Q3 revenue");
    let seg = next(&mut ws).await;
    assert_eq!(seg["data"]["text"], "what was Q3 revenue");
    assert_eq!(seg["seq"], 2);

    ws.send(Message::Text(
        json!({"type": "card", "ref": 7, "title": "Q3 revenue: $4.2M", "kind": "answer", "source": "Hermes", "segment_id": "s-1"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    // The card event and the ack arrive in either order.
    let (a, b) = (next(&mut ws).await, next(&mut ws).await);
    let (ack, card) = if a["type"] == "ack" { (a, b) } else { (b, a) };
    assert_eq!(ack["ref"], 7);
    assert_eq!(card["type"], kinds::CARD);
    assert_eq!(card["data"]["title"], "Q3 revenue: $4.2M");
    assert_eq!(card["data"]["kind"], "answer");
    assert_eq!(card["meeting_id"], "m1");

    ws.send(Message::Text(
        json!({"type": "card", "title": ""}).to_string().into(),
    ))
    .await
    .unwrap();
    assert_eq!(next(&mut ws).await["type"], "error");
    ws.send(Message::Text("not json".into())).await.unwrap();
    assert_eq!(next(&mut ws).await["type"], "error");
    ws.send(Message::Text(
        json!({"type": "ping", "ref": "a"}).to_string().into(),
    ))
    .await
    .unwrap();
    assert_eq!(next(&mut ws).await, json!({"type": "pong", "ref": "a"}));

    // The user presses dismiss in the app: the agent hears about it.
    let id = ack["card"]["id"].as_str().unwrap().to_owned();
    f.feed.hub().dismiss_card(&id, "user").unwrap();
    let gone = next(&mut ws).await;
    assert_eq!(gone["type"], kinds::CARD_DISMISSED);
    assert_eq!(gone["data"]["by"], "user");

    // Without the token there is no upgrade.
    let bad = format!("{}/v1/ws", f.base.replace("http", "ws"));
    assert!(tokio_tungstenite::connect_async(bad).await.is_err());
}

#[tokio::test]
async fn cards_over_http_and_the_client() {
    let f = fixture(|_| {}).await;
    let post = |body: Value| {
        let (http, base, token) = (f.http.clone(), f.base.clone(), f.token.clone());
        async move {
            let r = http
                .post(format!("{base}/v1/notify"))
                .bearer_auth(token)
                .json(&body)
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }
    };
    let (code, v) =
        post(json!({"title": "Heads up", "body": "Dana asked for the deck", "ttl_s": 30})).await;
    assert_eq!(code, 201);
    let id = v["card"]["id"].as_str().unwrap().to_owned();
    assert!(v["card"]["expires_at"].is_string());
    let (code, v) = post(json!({"title": "x", "url": "file:///etc/passwd"})).await;
    assert_eq!((code, v["error"]["code"].as_str()), (400, Some("invalid")));
    let (code, _) = post(json!({"nope": 1})).await;
    assert_eq!(code, 400);
    let r = f
        .http
        .post(format!("{}/v1/cards", f.base))
        .bearer_auth(&f.token)
        .body(vec![b'x'; 200_000])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 413);

    let (_, v) = f.get("/v1/cards").await;
    assert_eq!(v["cards"].as_array().unwrap().len(), 1);

    let client = Client::discover(f.feed.dir()).unwrap();
    assert_eq!(client.status().await.unwrap()["enabled"], true);
    let c = client
        .post_card(&NewCard {
            title: "From MCP".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    client.dismiss_card(&c.id).await.unwrap();
    client.dismiss_card(&id).await.unwrap();
    assert!(matches!(
        client.dismiss_card(&id).await,
        Err(mt_live::Error::NotFound)
    ));
    let page = client
        .transcript(&Read {
            since: Some(0),
            types: Some("card,card_dismissed".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(page["events"].as_array().unwrap().len(), 4);
    assert!(matches!(
        client
            .post_card(&NewCard {
                title: " ".into(),
                ..Default::default()
            })
            .await,
        Err(mt_live::Error::Invalid(_))
    ));
}

#[tokio::test]
async fn jsonl_follows_the_meeting_and_files_are_private() {
    let f = fixture(|_| {}).await;
    let path = f.feed.dir().join("feed.jsonl");
    f.feed.hub().ingest(
        ev::RECORDING_STARTED,
        &json!({"meeting_id": "m0", "started_at": "2026-12-03T09:00:00Z"}),
    );
    start(&f);
    say(&f, 1, "Priya", "one");
    say(&f, 2, "Priya", "two");
    let mut lines = Vec::new();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        lines = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect();
        if lines.len() == 3 {
            break;
        }
    }
    assert_eq!(lines.len(), 3, "the file restarts at each meeting");
    assert_eq!(lines[0]["type"], kinds::MEETING_STARTED);
    assert_eq!(lines[0]["meeting_id"], "m1");
    assert_eq!(lines[2]["data"]["text"], "two");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in ["feed.jsonl", "endpoint.json", "config.json"] {
            let mode = std::fs::metadata(f.feed.dir().join(name))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }
    let endpoint: Value =
        serde_json::from_slice(&std::fs::read(f.feed.dir().join("endpoint.json")).unwrap())
            .unwrap();
    assert_eq!(endpoint["token"], f.token.as_str());
    assert_eq!(endpoint["base_url"], f.base.as_str());

    // Switching the feed off closes the port and removes what it wrote.
    let mut cfg = f.feed.config();
    cfg.enabled = false;
    let st = f.feed.apply(cfg).await.unwrap();
    assert!(!st.running);
    assert!(!path.exists());
    assert!(!f.feed.dir().join("endpoint.json").exists());
    assert!(
        f.http
            .get(format!("{}/healthz", f.base))
            .send()
            .await
            .is_err()
    );
    assert!(matches!(
        Client::discover(f.feed.dir()),
        Err(mt_live::Error::Unavailable)
    ));
}

#[tokio::test]
async fn webhook_gets_signed_batches_in_order() {
    use axum::http::HeaderMap;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(HeaderMap, Vec<u8>)>();
    let app = axum::Router::new().route(
        "/hook",
        axum::routing::post(move |headers: HeaderMap, body: axum::body::Bytes| {
            let tx = tx.clone();
            async move {
                tx.send((headers, body.to_vec())).unwrap();
                "ok"
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook = format!("http://{}/hook", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let f = fixture(|c| c.webhook_url = Some(hook)).await;
    start(&f);
    for i in 1..=3 {
        say(&f, i, "Priya", &format!("line {i}"));
    }
    f.feed.hub().ingest(
        ev::TRANSCRIPT_PARTIAL,
        &json!({"meeting_id": "m1", "source": "system", "speaker_key": "s1", "text": "par"}),
    );

    let mut seqs = Vec::new();
    while seqs.len() < 4 {
        let (headers, body) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("no webhook")
            .unwrap();
        assert_eq!(
            headers["authorization"],
            format!("Bearer {}", f.token).as_str()
        );
        assert_eq!(
            headers[mt_live::sinks::SIGNATURE_HEADER],
            mt_live::sinks::sign(&f.token, &body).as_str()
        );
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["epoch"], f.feed.hub().epoch());
        for e in v["events"].as_array().unwrap() {
            assert_ne!(e["type"], kinds::PARTIAL, "only durable events are posted");
            seqs.push(e["seq"].as_u64().unwrap());
        }
    }
    assert_eq!(seqs, [1, 2, 3, 4]);
}

#[tokio::test]
async fn a_busy_port_is_reported_not_fatal() {
    let taken = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let dir = tempfile::tempdir().unwrap();
    let feed = LiveFeed::new_for_tests(dir.path().join("live"));
    let mut cfg = feed.config();
    cfg.enabled = true;
    cfg.port = port;
    let st = feed.apply(cfg).await.unwrap();
    assert!(st.enabled && !st.running);
    assert!(st.error.unwrap().contains(&port.to_string()));
    // Freed: applying again starts it, and the saved settings survive a relaunch.
    drop(taken);
    let st = feed.apply(feed.config()).await.unwrap();
    assert!(st.running);
    let token = feed.config().token;
    feed.shutdown().await;
    let again = LiveFeed::new_for_tests(dir.path().join("live"));
    assert_eq!(again.config().token, token);
    assert!(again.start().await.running);
    // A new token locks the old one out.
    let st = again.regenerate_token().await.unwrap();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let r = http
        .get(format!("{}/v1/status", st.base_url))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}
