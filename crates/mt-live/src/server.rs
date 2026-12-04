//! The loopback server: status, paged transcript (with long-poll), Server-Sent Events, WebSocket and cards.
//!
//! Every route but `/healthz` needs the token, as `Authorization: Bearer <token>` or `?token=<token>` (for
//! clients that cannot set headers). Requests whose `Host` is not this machine are refused, which stops a web
//! page from reaching the server through DNS rebinding; no CORS headers are sent, so browsers cannot read it.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use axum::{Json, Router};
use futures::{SinkExt, Stream, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::Error;
use crate::cards::NewCard;
use crate::event::render_text;
use crate::hub::{Hub, PAGE_MAX, Subscriber};

/// Longest a long-poll is held.
pub const WAIT_MAX_MS: u64 = 55_000;
const DEFAULT_LIMIT: usize = 200;
/// Largest request body (a card is a few kilobytes at most).
const BODY_MAX: usize = 64 * 1024;

#[derive(Clone)]
pub struct ServerState {
    pub hub: Arc<Hub>,
    pub token: Arc<str>,
    pub cancel: CancellationToken,
}

/// The router. `serve` binds it; tests can drive it directly.
pub fn router(state: ServerState) -> Router {
    let protected = Router::new()
        .route("/v1/status", get(status))
        .route("/v1/transcript", get(transcript))
        .route("/v1/events", get(events))
        .route("/v1/ws", get(ws))
        .route("/v1/cards", get(list_cards).post(post_card))
        .route("/v1/cards/{id}", delete(delete_card))
        // Short alias: "notify me" is how an agent author thinks of a card.
        .route("/v1/notify", axum::routing::post(post_card))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth));
    Router::new()
        .route(
            "/healthz",
            get(|| async { Json(json!({"ok": true, "app": "meetings-tracker"})) }),
        )
        .merge(protected)
        .fallback(|| async {
            err(
                StatusCode::NOT_FOUND,
                "not_found",
                "no such endpoint; see docs/LIVE-FEED.md",
            )
        })
        .layer(axum::extract::DefaultBodyLimit::max(BODY_MAX))
        .with_state(state)
}

/// Serves until `state.cancel` fires. Open streams end themselves on the same signal.
pub async fn serve(listener: tokio::net::TcpListener, state: ServerState) -> std::io::Result<()> {
    let cancel = state.cancel.clone();
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async move { cancel.cancelled().await })
        .await
}

fn err(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({"error": {"code": code, "message": message}})),
    )
        .into_response()
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, code) = match &self {
            Error::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid"),
            Error::RateLimited => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
            Error::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            Error::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        };
        err(status, code, &self.to_string())
    }
}

/// Compares without leaking where the first difference is.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn host_is_local(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':').map_or(host, |(h, _)| h)
    };
    matches!(name, "127.0.0.1" | "localhost" | "::1")
}

fn query_param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

async fn auth(State(s): State<ServerState>, req: Request, next: Next) -> Response {
    if !host_is_local(req.headers()) {
        return err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "this server only answers on localhost",
        );
    }
    let bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| {
            h.strip_prefix("Bearer ")
                .or_else(|| h.strip_prefix("bearer "))
        })
        .map(str::trim);
    let given = bearer.or_else(|| req.uri().query().and_then(|q| query_param(q, "token")));
    match given {
        Some(t) if same(t.as_bytes(), s.token.as_bytes()) => next.run(req).await,
        Some(_) => err(StatusCode::UNAUTHORIZED, "unauthorized", "wrong token"),
        None => err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "send the token from Meetings Tracker's settings as 'Authorization: Bearer <token>'",
        ),
    }
}

async fn status(State(s): State<ServerState>) -> Json<Value> {
    let mut v = s.hub.status();
    v["server"] = json!("meetings-tracker");
    v["version"] = json!(env!("CARGO_PKG_VERSION"));
    v["schema"] = json!(crate::SCHEMA_VERSION);
    Json(v)
}

#[derive(Debug, Default, Deserialize)]
struct ReadQuery {
    /// Cursor: return events after this sequence number.
    since: Option<u64>,
    /// Or: start at the live meeting's first segment at or after this offset.
    since_ms: Option<u64>,
    limit: Option<usize>,
    /// Hold the request this long for the next event when none is waiting.
    wait_ms: Option<u64>,
    /// Comma-separated event types to keep.
    types: Option<String>,
    /// `json` (default) or `text`.
    format: Option<String>,
    /// SSE and WebSocket: `0` leaves out partials and other unnumbered events.
    partials: Option<u8>,
}

impl ReadQuery {
    fn types(&self) -> Option<Vec<String>> {
        self.types.as_ref().map(|t| {
            t.split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
    }

    fn cursor(&self, hub: &Hub) -> Option<u64> {
        self.since
            .or_else(|| self.since_ms.map(|ms| hub.cursor_for_offset(ms)))
    }
}

async fn transcript(State(s): State<ServerState>, Query(q): Query<ReadQuery>) -> Response {
    let types = q.types();
    let cursor = q.cursor(&s.hub).unwrap_or(0);
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, PAGE_MAX);
    let wait = Duration::from_millis(q.wait_ms.unwrap_or(0).min(WAIT_MAX_MS));
    let page = if wait.is_zero() {
        s.hub.since(cursor, limit, types.as_deref())
    } else {
        tokio::select! {
            p = s.hub.wait_since(cursor, limit, types.as_deref(), wait) => p,
            () = s.cancel.cancelled() => s.hub.since(cursor, limit, types.as_deref()),
        }
    };
    if q.format.as_deref() == Some("text") {
        let body = render_text(page.events.iter().map(Arc::as_ref));
        return (
            [
                (header::CONTENT_TYPE, "text/plain; charset=utf-8".to_owned()),
                (
                    header::HeaderName::from_static("x-cursor"),
                    page.cursor.to_string(),
                ),
                (
                    header::HeaderName::from_static("x-epoch"),
                    page.epoch.clone(),
                ),
            ],
            body,
        )
            .into_response();
    }
    Json(page).into_response()
}

fn wants_ephemeral(q: &ReadQuery) -> bool {
    q.partials != Some(0)
}

async fn events(
    State(s): State<ServerState>,
    Query(q): Query<ReadQuery>,
    headers: HeaderMap,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    // A reconnecting EventSource sends the last id it saw; that wins over the query.
    let last_id = headers
        .get("last-event-id")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.trim().parse::<u64>().ok());
    let since = last_id.or_else(|| q.cursor(&s.hub));
    let types = q.types();
    let sub = Subscriber::new(&s.hub, since, wants_ephemeral(&q));
    let guard = s.hub.client_guard();
    let hello = s.hub.hello();
    let first = futures::stream::once(async move {
        Ok(Event::default()
            .event(hello.kind.clone())
            .data(hello.to_json()))
    });
    let rest = futures::stream::unfold(
        (sub, s.cancel.clone(), types, guard),
        |(mut sub, cancel, types, guard)| async move {
            loop {
                let e = tokio::select! {
                    e = sub.next() => e,
                    () = cancel.cancelled() => return None,
                };
                if types
                    .as_ref()
                    .is_some_and(|t| !t.iter().any(|k| *k == e.kind))
                {
                    continue;
                }
                let mut ev = Event::default().event(e.kind.clone()).data(e.to_json());
                if let Some(seq) = e.seq {
                    ev = ev.id(seq.to_string());
                }
                return Some((Ok(ev), (sub, cancel, types, guard)));
            }
        },
    );
    Sse::new(first.chain(rest)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    )
}

async fn ws(
    State(s): State<ServerState>,
    Query(q): Query<ReadQuery>,
    up: WebSocketUpgrade,
) -> Response {
    up.max_message_size(BODY_MAX)
        .on_upgrade(move |socket| ws_session(socket, s, q))
}

/// What a WebSocket client may send.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Inbound {
    Ping {
        #[serde(default)]
        r#ref: Option<Value>,
    },
    Card {
        #[serde(default)]
        r#ref: Option<Value>,
        #[serde(flatten)]
        card: NewCard,
    },
    DismissCard {
        #[serde(default)]
        r#ref: Option<Value>,
        id: String,
    },
}

fn handle_inbound(hub: &Hub, text: &str) -> Value {
    match serde_json::from_str::<Inbound>(text) {
        Ok(Inbound::Ping { r#ref }) => json!({"type": "pong", "ref": r#ref}),
        Ok(Inbound::Card { r#ref, card }) => match hub.post_card(card) {
            Ok(c) => json!({"type": "ack", "ref": r#ref, "card": c}),
            Err(e) => json!({"type": "error", "ref": r#ref, "message": e.to_string()}),
        },
        Ok(Inbound::DismissCard { r#ref, id }) => match hub.dismiss_card(&id, "agent") {
            Ok(()) => json!({"type": "ack", "ref": r#ref}),
            Err(e) => json!({"type": "error", "ref": r#ref, "message": e.to_string()}),
        },
        Err(e) => json!({"type": "error", "message": format!("could not read that message: {e}")}),
    }
}

async fn ws_session(socket: WebSocket, s: ServerState, q: ReadQuery) {
    let _guard = s.hub.client_guard();
    let types = q.types();
    let mut sub = Subscriber::new(&s.hub, q.cursor(&s.hub), wants_ephemeral(&q));
    let (mut tx, mut rx) = socket.split();
    if tx
        .send(Message::Text(s.hub.hello().to_json().into()))
        .await
        .is_err()
    {
        return;
    }
    let mut ping = tokio::time::interval(Duration::from_secs(20));
    ping.tick().await;
    loop {
        tokio::select! {
            () = s.cancel.cancelled() => {
                let _ = tx.send(Message::Close(None)).await;
                return;
            }
            e = sub.next() => {
                if types.as_ref().is_some_and(|t| !t.iter().any(|k| *k == e.kind)) {
                    continue;
                }
                if tx.send(Message::Text(e.to_json().into())).await.is_err() {
                    return;
                }
            }
            _ = ping.tick() => {
                if tx.send(Message::Ping(Default::default())).await.is_err() {
                    return;
                }
            }
            msg = rx.next() => match msg {
                Some(Ok(Message::Text(t))) => {
                    let reply = handle_inbound(&s.hub, t.as_str());
                    if tx.send(Message::Text(reply.to_string().into())).await.is_err() {
                        return;
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
        }
    }
}

async fn list_cards(State(s): State<ServerState>) -> Json<Value> {
    Json(json!({"cards": s.hub.cards()}))
}

async fn post_card(State(s): State<ServerState>, body: axum::body::Bytes) -> Response {
    // Parsed by hand so a malformed body gets the same error shape as everything else.
    let new: NewCard = match serde_json::from_slice(&body) {
        Ok(c) => c,
        Err(e) => return Error::Invalid(format!("body is not a card: {e}")).into_response(),
    };
    match s.hub.post_card(new) {
        Ok(c) => (StatusCode::CREATED, Json(json!({"card": c}))).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn delete_card(State(s): State<ServerState>, Path(id): Path<String>) -> Response {
    match s.hub.dismiss_card(&id, "agent") {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => e.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_check() {
        let mut h = HeaderMap::new();
        for (host, ok) in [
            ("127.0.0.1:47821", true),
            ("localhost:47821", true),
            ("localhost", true),
            ("[::1]:47821", true),
            ("evil.example:47821", false),
            ("127.0.0.1.evil.example", false),
        ] {
            h.insert(header::HOST, host.parse().unwrap());
            assert_eq!(host_is_local(&h), ok, "{host}");
        }
        assert!(!host_is_local(&HeaderMap::new()));
    }

    #[test]
    fn token_compare() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"abcd"));
    }

    #[test]
    fn query_token() {
        assert_eq!(query_param("since=3&token=xyz", "token"), Some("xyz"));
        assert_eq!(query_param("since=3", "token"), None);
    }
}
