//! Outputs that push the feed somewhere without being asked: a JSONL file to tail and a webhook.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::Sha256;
use tokio_util::sync::CancellationToken;

use crate::config::open_private;
use crate::event::{LiveEvent, kinds};
use crate::hub::{Hub, Subscriber};

/// Appends every durable event to `path`, one JSON object per line. The file starts again at each meeting, so
/// it holds the live (or most recent) meeting and `tail -F` follows it across meetings.
///
/// `sub` is created by the caller before this task is spawned, so nothing published in between is lost.
pub async fn run_jsonl(mut sub: Subscriber, path: PathBuf, cancel: CancellationToken) {
    let mut file = match open_private(&path, false) {
        Ok(f) => Some(f),
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "live feed: cannot open the JSONL file");
            None
        }
    };
    loop {
        let e = tokio::select! {
            e = sub.next() => e,
            () = cancel.cancelled() => return,
        };
        if e.kind == kinds::MEETING_STARTED && e.data["resumed"] != json!(true) {
            file = open_private(&path, true).ok();
        } else if file.is_none() {
            file = open_private(&path, false).ok();
        }
        let Some(f) = file.as_mut() else { continue };
        let mut line = e.to_json();
        line.push('\n');
        if let Err(err) = f.write_all(line.as_bytes()) {
            tracing::warn!(error = %err, "live feed: JSONL write failed");
            file = None;
        }
    }
}

/// Events per webhook request, at most.
pub const WEBHOOK_BATCH_MAX: usize = 50;
/// How long events are gathered before a request goes out.
pub const WEBHOOK_LINGER: Duration = Duration::from_millis(400);
const WEBHOOK_TIMEOUT: Duration = Duration::from_secs(10);
const WEBHOOK_ATTEMPTS: u32 = 4;
pub const SIGNATURE_HEADER: &str = "x-meetings-tracker-signature";

/// `sha256=<hex>`: HMAC-SHA256 of the body, keyed with the token.
pub fn sign(token: &str, body: &[u8]) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(token.as_bytes()).expect("HMAC takes any key length");
    mac.update(body);
    let mut s = String::from("sha256=");
    for b in mac.finalize().into_bytes() {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// POSTs durable events to `url` in small batches, in order. A batch that keeps failing is retried with a
/// growing pause and then dropped so one dead listener cannot hold a whole meeting in memory.
pub async fn run_webhook(
    hub: Arc<Hub>,
    mut sub: Subscriber,
    url: String,
    token: String,
    cancel: CancellationToken,
) {
    let client = match reqwest::Client::builder().timeout(WEBHOOK_TIMEOUT).build() {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "live feed: webhook client unavailable");
            return;
        }
    };
    let mut failing = false;
    loop {
        let first = tokio::select! {
            e = sub.next() => e,
            () = cancel.cancelled() => return,
        };
        let mut batch: Vec<Arc<LiveEvent>> = vec![first];
        let deadline = tokio::time::Instant::now() + WEBHOOK_LINGER;
        while batch.len() < WEBHOOK_BATCH_MAX {
            match tokio::time::timeout_at(deadline, sub.next()).await {
                Ok(e) => batch.push(e),
                Err(_) => break,
            }
        }
        let body = serde_json::to_vec(&json!({
            "v": crate::SCHEMA_VERSION,
            "epoch": hub.epoch(),
            "events": batch,
        }))
        .unwrap_or_default();
        let signature = sign(&token, &body);
        let mut delivered = false;
        // After a failed batch, try the next one once only until the listener answers again.
        let attempts = if failing { 1 } else { WEBHOOK_ATTEMPTS };
        for attempt in 0..attempts {
            if attempt > 0 {
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_millis(500 << attempt)) => {}
                    () = cancel.cancelled() => return,
                }
            }
            let send = client
                .post(&url)
                .header("content-type", "application/json")
                .header("user-agent", "meetings-tracker-live-feed")
                .header(SIGNATURE_HEADER, &signature)
                .bearer_auth(&token)
                .body(body.clone())
                .send();
            let res = tokio::select! {
                r = send => r,
                () = cancel.cancelled() => return,
            };
            match res {
                Ok(r) if r.status().is_success() => {
                    delivered = true;
                    break;
                }
                Ok(r) => {
                    tracing::debug!(status = %r.status(), attempt, "live feed: webhook refused a batch")
                }
                Err(e) => tracing::debug!(error = %e, attempt, "live feed: webhook unreachable"),
            }
        }
        if delivered {
            if failing {
                tracing::info!("live feed: webhook is answering again");
            }
            failing = false;
        } else {
            if !failing {
                tracing::warn!(
                    events = batch.len(),
                    "live feed: webhook is not answering; dropping events until it does"
                );
            }
            failing = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_matches_a_known_vector() {
        // RFC 4231 test case 2.
        assert_eq!(
            sign("Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
