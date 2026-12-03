//! The event envelope every transport carries.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Bumped only for breaking changes; new event types and new fields are not breaking.
pub const SCHEMA_VERSION: u32 = 1;

/// Event type names (`type` on the wire).
pub mod kinds {
    /// A recording started (or the feed was switched on during one: `data.resumed`).
    pub const MEETING_STARTED: &str = "meeting_started";
    /// The title or app of the live meeting changed.
    pub const MEETING_UPDATED: &str = "meeting_updated";
    /// The call ended and the recording will stop at `data.ends_at` unless it resumes.
    pub const MEETING_ENDING: &str = "meeting_ending";
    /// The stop was cancelled; the recording goes on.
    pub const MEETING_RESUMED: &str = "meeting_resumed";
    /// Recording stopped. Speaker clean-up may still relabel segments.
    pub const MEETING_ENDED: &str = "meeting_ended";
    /// Post-processing finished; the stored transcript is final.
    pub const MEETING_READY: &str = "meeting_ready";
    /// A finished piece of speech.
    pub const SEGMENT: &str = "segment";
    /// Words still being recognised (ephemeral, replaced by the next partial or a segment).
    pub const PARTIAL: &str = "partial";
    /// Speaker names changed; `data.relabels` re-attributes earlier segments.
    pub const SPEAKERS: &str = "speakers";
    /// Who the meeting app shows as talking right now (ephemeral).
    pub const SPEAKER_ACTIVE: &str = "speaker_active";
    /// A snapshot of shared content was kept.
    pub const SNAPSHOT: &str = "snapshot";
    /// An agent posted or replaced a card.
    pub const CARD: &str = "card";
    /// A card went away (`data.by`: `user`, `agent` or `expired`).
    pub const CARD_DISMISSED: &str = "card_dismissed";
    /// The user pressed a card's action button.
    pub const CARD_ACTION: &str = "card_action";
    /// First message on a stream (ephemeral): server, cursor and the live meeting, if any.
    pub const HELLO: &str = "hello";
}

/// One event. `seq` is the cursor: durable events carry a strictly increasing number and can be replayed with
/// `since`; ephemeral events (`partial`, `speaker_active`, `hello`) carry `null` and are only seen live.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveEvent {
    pub v: u32,
    pub seq: Option<u64>,
    pub ts: DateTime<Utc>,
    #[serde(rename = "type")]
    pub kind: String,
    pub meeting_id: Option<String>,
    pub data: Value,
}

impl LiveEvent {
    pub fn is_durable(&self) -> bool {
        self.seq.is_some()
    }

    /// One line of JSON (no trailing newline).
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_owned())
    }
}

/// `[mm:ss]` (or `[h:mm:ss]`) for an offset from the start of the meeting.
pub fn clock(offset_ms: u64) -> String {
    let s = offset_ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("[{h}:{m:02}:{s:02}]")
    } else {
        format!("[{m:02}:{s:02}]")
    }
}

/// Plain-text rendering of the events a language model wants to read: one line per segment, with a short note
/// for meeting boundaries and name changes. Other events are skipped.
pub fn render_text<'a>(events: impl IntoIterator<Item = &'a LiveEvent>) -> String {
    let mut out = String::new();
    for e in events {
        let d = &e.data;
        match e.kind.as_str() {
            kinds::SEGMENT => {
                let speaker = d["speaker_label"].as_str().unwrap_or("Speaker");
                let text = d["text"].as_str().unwrap_or("");
                let at = clock(d["offset_ms"].as_u64().unwrap_or(0));
                out.push_str(&format!("{at} {speaker}: {text}\n"));
            }
            kinds::MEETING_STARTED => {
                let title = d["title"].as_str().unwrap_or("Untitled meeting");
                out.push_str(&format!("--- meeting started: {title} ---\n"));
            }
            kinds::MEETING_ENDED => out.push_str("--- meeting ended ---\n"),
            kinds::SPEAKERS => {
                for r in d["renamed"].as_array().into_iter().flatten() {
                    if let (Some(from), Some(to)) = (r["from"].as_str(), r["to"].as_str()) {
                        out.push_str(&format!("--- {from} is {to} ---\n"));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formats() {
        assert_eq!(clock(0), "[00:00]");
        assert_eq!(clock(65_400), "[01:05]");
        assert_eq!(clock(3_725_000), "[1:02:05]");
    }
}
