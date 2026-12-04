//! Live tools: follow the meeting being recorded right now and put a card in front of the user
//! (docs/LIVE-FEED.md). They talk to the running app over its loopback live feed, found through
//! `<support>/live/endpoint.json`; with the feed off or the app closed they answer with a tool error that says
//! what to switch on.

use std::path::PathBuf;

use mt_live::client::{Client, Read};
use mt_live::{CardKind, LiveEvent, NewCard};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::server::{MeetingsServer, ToolFailure};

/// Longest `get_live_transcript` waits for new speech.
pub const LIVE_WAIT_MAX_S: u32 = 50;
pub const LIVE_DEFAULT_LIMIT: u32 = 200;
pub const LIVE_MAX_LIMIT: u32 = 1000;

pub const LIVE_TOOL_NAMES: [&str; 3] = ["get_live_status", "get_live_transcript", "show_card"];

pub const GET_LIVE_STATUS_DESCRIPTION: &str = "Check whether a meeting is being recorded right now by Meetings \
Tracker. Returns the live meeting (id, title, app, start time, state: recording | ending | ended, how many segments \
so far, and the speakers named so far) or null when no meeting has been recorded since the live feed was switched \
on, plus `cursor`, the position to pass to get_live_transcript as `since`. Call this first when asked to follow, \
listen to or help during a call in progress. Needs the Live Feed switched on in Meetings Tracker's settings; says \
so when it is off. Read-only.";

pub const GET_LIVE_TRANSCRIPT_DESCRIPTION: &str = "Read what is being said in the meeting in progress, as it is \
transcribed. Returns the lines spoken after `since` (a cursor from the previous call or from get_live_status; omit \
it on the first call to get everything so far), each as `[mm:ss] Speaker: text`, followed by a line `cursor=N`. \
Pass that N as `since` next time to get only what is new. To follow a call, call this in a loop with \
`wait_s` (up to 50): the call then waits for the next speech instead of returning nothing. \"Me\" is the person \
recording; other speakers have their Teams name once known, else \"Speaker N\" (a later line `--- Speaker 2 is Dana \
---` gives the name). Lines are final recognised speech, usually available within a couple of seconds of being \
spoken; expect occasional misheard words. `since_ms` starts at an offset into the meeting instead of a cursor. \
format \"json\" returns the raw feed events (segments, speaker changes, snapshots, cards) for exact fields. When \
the meeting has ended, use get_meeting for the cleaned-up transcript. Read-only.";

pub const SHOW_CARD_DESCRIPTION: &str = "Show the user a short card on their screen during the meeting, in Meetings \
Tracker's own panel (by default kept out of screen sharing). Use it for something worth interrupting for: the \
answer to a question that was just asked, a figure or document that was requested, a commitment or deadline they \
may have missed. Keep `title` to one line that stands alone; put detail in `body` (plain text, a few lines). `kind` \
is info, answer, alert or action. `url` makes the card open a web page when clicked. `ttl_s` removes it after that \
many seconds (default: it stays until dismissed). A later card with the same `dedupe_key` replaces the earlier one, \
so refine an answer instead of stacking cards. Do not send a card for every line; at most a few a minute are \
accepted. Returns the card id.";

/// `get_live_transcript` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct GetLiveTranscriptParams {
    /// Cursor: return what happened after it. Use the `cursor=N` from the previous call. Omit to read from the start.
    pub since: Option<u64>,
    /// Instead of `since`: start at this offset into the live meeting, in milliseconds.
    pub since_ms: Option<u64>,
    /// Wait up to this many seconds (0 to 50) for new speech when there is none yet. Default 0.
    pub wait_s: Option<u32>,
    /// "text" (default) or "json".
    pub format: Option<String>,
    /// Most events to return (default 200, at most 1000).
    pub limit: Option<u32>,
}

/// `show_card` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct ShowCardParams {
    /// One line, up to 200 characters.
    pub title: String,
    /// Optional detail in plain text, up to 4000 characters.
    pub body: Option<String>,
    /// "info" (default), "answer", "alert" or "action".
    pub kind: Option<String>,
    /// Optional http(s) link opened when the card is clicked.
    pub url: Option<String>,
    /// Seconds until the card removes itself (1 to 3600). Omit to keep it until dismissed.
    pub ttl_s: Option<u32>,
    /// A card with the same key replaces the earlier one.
    pub dedupe_key: Option<String>,
    /// Id of the transcript segment this card is about, if any.
    pub segment_id: Option<String>,
}

const FEED_OFF: &str = "The live feed is not running. Open Meetings Tracker, go to Settings > Live Feed and switch \
on \"Share the live transcript with local agents\". Finished meetings are still available through list_meetings and \
get_meeting.";

fn tool_error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

fn failure(e: mt_live::Error) -> CallToolResult {
    match e {
        mt_live::Error::Unavailable => tool_error(FEED_OFF),
        mt_live::Error::Invalid(m) => tool_error(m),
        mt_live::Error::RateLimited => tool_error(
            "Too many cards in the last minute. Wait before sending another, and send fewer.",
        ),
        other => tool_error(format!("The live feed did not answer: {other}")),
    }
}

/// `<support>/live`, where the app writes `endpoint.json` (honours `MT_SUPPORT_DIR`).
pub fn live_dir() -> Option<PathBuf> {
    mt_core::paths::AppPaths::discover()
        .ok()
        .map(|p| p.support_dir.join("live").into_std_path_buf())
}

fn client() -> Result<Client, CallToolResult> {
    let dir = live_dir().ok_or_else(|| tool_error(FEED_OFF))?;
    Client::discover(&dir).map_err(failure)
}

/// The text a model reads: a heading for the meeting, the lines, and the cursor to continue from.
pub fn render_live_text(page: &serde_json::Value, waited: bool) -> String {
    let events: Vec<LiveEvent> = page["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| serde_json::from_value(e.clone()).ok())
        .collect();
    let mut out = String::new();
    if page["reset"] == true {
        out.push_str("(Meetings Tracker was restarted; this is everything since then.)\n");
    }
    if page["missed"] == true {
        out.push_str("(Some earlier lines are no longer buffered; use get_meeting after the call for the full transcript.)\n");
    }
    let body = mt_live::event::render_text(events.iter());
    if body.is_empty() {
        out.push_str(if waited {
            "(No new speech in that time.)\n"
        } else {
            "(Nothing new. Pass wait_s to wait for the next speech.)\n"
        });
    } else {
        out.push_str(&body);
    }
    if page["more"] == true {
        out.push_str("(More is waiting; call again with this cursor.)\n");
    }
    out.push_str(&format!("cursor={}", page["cursor"].as_u64().unwrap_or(0)));
    out
}

fn parse_kind(kind: Option<&str>) -> Result<CardKind, CallToolResult> {
    match kind.map(str::trim).filter(|k| !k.is_empty()) {
        None => Ok(CardKind::Info),
        Some(k) => serde_json::from_value(serde_json::Value::String(k.to_lowercase()))
            .map_err(|_| tool_error("kind must be one of: info, answer, alert, action")),
    }
}

#[tool_router(router = live_tool_router, vis = "pub(crate)")]
impl MeetingsServer {
    #[tool(
        name = "get_live_status",
        description = GET_LIVE_STATUS_DESCRIPTION,
        annotations(title = "Is a meeting live?", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_live_status_tool(&self) -> Result<CallToolResult, ToolFailure> {
        let client = match client() {
            Ok(c) => c,
            Err(e) => return Ok(e),
        };
        Ok(match client.status().await {
            Ok(status) => {
                let live = status["meeting"]["state"]
                    .as_str()
                    .is_some_and(|s| s != "ended");
                let value = serde_json::json!({
                    "live": live,
                    "meeting": status["meeting"],
                    "cursor": status["cursor"],
                    "cards_enabled": status["cards"],
                });
                CallToolResult::success(vec![ContentBlock::text(
                    serde_json::to_string_pretty(&value).unwrap_or_default(),
                )])
            }
            Err(e) => failure(e),
        })
    }

    #[tool(
        name = "get_live_transcript",
        description = GET_LIVE_TRANSCRIPT_DESCRIPTION,
        annotations(title = "Follow the meeting in progress", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_live_transcript_tool(
        &self,
        params: Parameters<GetLiveTranscriptParams>,
    ) -> Result<CallToolResult, ToolFailure> {
        let p = params.0;
        let json = match p.format.as_deref().map(str::trim) {
            None | Some("") | Some("text") => false,
            Some("json") => true,
            Some(_) => return Ok(tool_error("format must be \"text\" or \"json\"")),
        };
        if p.since.is_some() && p.since_ms.is_some() {
            return Ok(tool_error("pass since or since_ms, not both"));
        }
        let client = match client() {
            Ok(c) => c,
            Err(e) => return Ok(e),
        };
        let wait_s = p.wait_s.unwrap_or(0).min(LIVE_WAIT_MAX_S);
        let read = Read {
            since: p
                .since
                .or(if p.since_ms.is_none() { Some(0) } else { None }),
            since_ms: p.since_ms,
            limit: Some(
                p.limit
                    .unwrap_or(LIVE_DEFAULT_LIMIT)
                    .clamp(1, LIVE_MAX_LIMIT) as usize,
            ),
            wait_ms: (wait_s > 0).then(|| u64::from(wait_s) * 1000),
            // Text is for reading: only what renders. JSON gets every event.
            types: (!json).then(|| "segment,speakers,meeting_started,meeting_ended".to_owned()),
        };
        tracing::debug!(since = ?read.since, since_ms = ?read.since_ms, wait_s, json, "get_live_transcript");
        Ok(match client.transcript(&read).await {
            Ok(page) if json => CallToolResult::structured(page),
            Ok(page) => CallToolResult::success(vec![ContentBlock::text(render_live_text(
                &page,
                wait_s > 0,
            ))]),
            Err(e) => failure(e),
        })
    }

    #[tool(
        name = "show_card",
        description = SHOW_CARD_DESCRIPTION,
        annotations(title = "Show a card during the meeting", read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    async fn show_card_tool(
        &self,
        params: Parameters<ShowCardParams>,
    ) -> Result<CallToolResult, ToolFailure> {
        let p = params.0;
        let kind = match parse_kind(p.kind.as_deref()) {
            Ok(k) => k,
            Err(e) => return Ok(e),
        };
        let client = match client() {
            Ok(c) => c,
            Err(e) => return Ok(e),
        };
        let card = NewCard {
            title: p.title,
            body: p.body,
            kind,
            url: p.url,
            actions: Vec::new(),
            source: Some("Claude".into()),
            ttl_s: p.ttl_s,
            dedupe_key: p.dedupe_key,
            segment_id: p.segment_id,
        };
        Ok(match client.post_card(&card).await {
            Ok(c) => CallToolResult::success(vec![ContentBlock::text(format!(
                "Card shown (id {}).",
                c.id
            ))]),
            Err(e) => failure(e),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_has_lines_notes_and_the_cursor() {
        let seg = |seq: u64, who: &str, at: u64, text: &str| {
            json!({"v": 1, "seq": seq, "ts": "2026-12-03T10:00:00Z", "type": "segment", "meeting_id": "m",
                   "data": {"speaker_label": who, "offset_ms": at, "text": text}})
        };
        let page = json!({
            "cursor": 9, "reset": false, "missed": true, "more": true,
            "events": [
                {"v": 1, "seq": 6, "ts": "2026-12-03T10:00:00Z", "type": "meeting_started", "meeting_id": "m", "data": {"title": "Weekly sync"}},
                seg(7, "Speaker 2", 12_000, "Can we ship on Friday?"),
                {"v": 1, "seq": 8, "ts": "2026-12-03T10:00:00Z", "type": "speakers", "meeting_id": "m",
                 "data": {"renamed": [{"key": "s2", "from": "Speaker 2", "to": "Dana"}]}},
                seg(9, "Me", 15_000, "Only if QA signs off."),
            ],
        });
        let text = render_live_text(&page, false);
        assert_eq!(
            text,
            "(Some earlier lines are no longer buffered; use get_meeting after the call for the full transcript.)\n\
             --- meeting started: Weekly sync ---\n\
             [00:12] Speaker 2: Can we ship on Friday?\n\
             --- Speaker 2 is Dana ---\n\
             [00:15] Me: Only if QA signs off.\n\
             (More is waiting; call again with this cursor.)\n\
             cursor=9"
        );
        let empty = json!({"cursor": 9, "events": []});
        assert_eq!(
            render_live_text(&empty, true),
            "(No new speech in that time.)\ncursor=9"
        );
        assert!(render_live_text(&empty, false).starts_with("(Nothing new."));
    }

    #[test]
    fn kinds_parse() {
        assert_eq!(parse_kind(None).unwrap(), CardKind::Info);
        assert_eq!(parse_kind(Some(" Answer ")).unwrap(), CardKind::Answer);
        assert!(parse_kind(Some("banner")).is_err());
    }
}
