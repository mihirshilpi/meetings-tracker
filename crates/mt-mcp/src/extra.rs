//! The tools added on top of the original five: `get_transcript_context`, `list_speakers`, `find_mentions`,
//! `get_recent_activity` and `get_status`.
//!
//! None of them interprets a meeting. `find_mentions` is a phrase filter over the transcript (which lines contain
//! wording that usually marks a commitment, a request, a deadline…); deciding what is a real action item is left to
//! the model reading the lines.

use std::collections::HashMap;

use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use mt_core::ids::MeetingId;
use mt_core::time::format_mm_ss;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::{ErrorData, Json, tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::catalog::{IndexState, ListFilter};
use crate::images;
use crate::paging::{effective_limit, paginate};
use crate::server::{MeetingsServer, ToolFailure};
use crate::tools::{
    ContextLine, JPEG_MIME, MAX_CONTEXT_LINES, McpMeetingSummary, bad_param, context_around,
    frame_caption, local_timezone, name_matches, non_empty, parse_bound, parse_range,
    render_selection_markdown, select_lines, to_local_string, tool_error_or,
};

pub const CONTEXT_DEFAULT_BEFORE_S: u32 = 60;
pub const CONTEXT_DEFAULT_AFTER_S: u32 = 120;
pub const CONTEXT_MAX_S: u32 = 1800;
pub const SPEAKERS_DEFAULT_LIMIT: u32 = 50;
pub const SPEAKERS_MAX_LIMIT: u32 = 500;
pub const MENTIONS_DEFAULT_LIMIT: u32 = 40;
pub const MENTIONS_MAX_LIMIT: u32 = 200;
/// Most meetings one `find_mentions` call reads.
pub const MENTIONS_MAX_MEETINGS: usize = 200;
/// Days `find_mentions` looks back when neither a meeting nor a range is given.
pub const MENTIONS_DEFAULT_DAYS: i64 = 7;
pub const ACTIVITY_DEFAULT_LIMIT: u32 = 20;
pub const ACTIVITY_MAX_LIMIT: u32 = 100;

pub const GET_TRANSCRIPT_CONTEXT_DESCRIPTION: &str = "Read the transcript around one moment of a meeting: everything \
said from before_s seconds before offset_ms to after_s seconds after it (defaults 60 and 120), as the same markdown \
get_meeting returns, with [mm:ss] stamps, speaker names and snapshot markers. This is the follow-up to a \
search_transcripts or find_mentions hit: pass the hit's meeting_id and offset_ms to see who said what around it, how \
the point was answered and what was agreed. Set include_snapshot=true to also receive a small image of what was on \
screen at that moment (the slide or document being discussed). Read-only.";

pub const LIST_SPEAKERS_DESCRIPTION: &str = "List the people heard or present in recorded meetings, with how many \
meetings each was in, total talk time, when they were first and last seen and their most recent meeting. Use it to \
resolve a name before filtering (\"what did Priya say last week\" → find the exact name, then search_transcripts or \
get_meeting with speaker), to see who the user meets most, or to check how a name is spelled in transcripts. `query` \
matches part of a name; from/to restrict to meetings started in that range (local time unless an offset is given). \
\"Me\" is the person who recorded. Unidentified voices (\"Speaker N\") are left out unless include_unnamed=true, \
because the same label in two meetings is not the same person. Sorted by number of meetings, then talk time. \
`total` counts all people and `next_cursor` continues the list. Read-only.";

pub const FIND_MENTIONS_DESCRIPTION: &str = "Find transcript lines whose wording usually marks something to act on, \
without reading whole meetings: commitment (\"I will\", \"let me\", \"we need to\"), request (\"can you\", \"could \
you\"), deadline (\"by Friday\", \"end of week\", \"due\"), decision (\"we agreed\", \"let's go with\"), follow_up \
(\"action item\", \"next steps\", \"circle back\") and question (a line ending in \"?\" or \"not sure\", \"need to \
check\"). This is a plain phrase filter, not a summary: it returns the lines verbatim with the speaker, the time and \
which phrases matched, and you judge which are real action items, who owns them and what is still open. Scope it \
with meeting_id (one meeting) or from/to (meetings started in that range; default the last 7 days), `speaker` (only \
one person's lines, e.g. \"me\" for what the user promised) and `kinds`. `phrases` adds your own words or phrases to \
look for (\"budget\", \"sign off\"); with phrases and no kinds, only those are matched. context_lines (0 to 5, \
default 1) adds the lines around each match. English phrasing only; speech recognition errors can hide a match, so \
for a thorough pass read the meeting with get_meeting. Newest meeting first. `total` counts all matches and \
`next_cursor` continues the list. Read-only.";

pub const GET_RECENT_ACTIVITY_DESCRIPTION: &str = "What is being recorded right now and which meetings finished \
recently. Returns `recording` (meetings in progress: the transcript so far can be read with get_meeting and grows as \
people speak), `finished` (meetings that ended at or after `since`, newest first) and `unfinished` (recordings with \
no end time that are no longer being written, usually after a crash). `since` defaults to 24 hours ago; pass a date \
or time for \"what happened today\" or \"since Monday\" (local time unless an offset is given). Also returns the \
current time and this Mac's time zone, which you need to interpret words like today and yesterday. Start here for \
\"catch me up\", \"what was my last meeting\" and \"am I recording\". Read-only.";

pub const GET_STATUS_DESCRIPTION: &str = "Report the state of this server: version, the storage folder it reads, how \
many meetings it holds, the start time of the newest one, whether the search index is usable (without it searches \
still work, by scanning folders, only slower), the current time and this Mac's time zone. Call it when a tool finds \
nothing and you need to tell the user why (wrong folder, no recordings yet, app never opened), or to confirm the \
connection works. Read-only.";

/// `get_transcript_context` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct GetTranscriptContextParams {
    /// Meeting id from list_meetings, search_transcripts or find_mentions.
    pub id: String,
    /// The moment to read around, in milliseconds from the start of the meeting (a hit's offset_ms).
    pub offset_ms: u64,
    /// Seconds of transcript before the moment. Default 60, max 1800.
    #[schemars(range(min = 0, max = 1800))]
    pub before_s: Option<u32>,
    /// Seconds of transcript after the moment. Default 120, max 1800.
    #[schemars(range(min = 0, max = 1800))]
    pub after_s: Option<u32>,
    /// Also return a small image of what was on screen at that moment. Default false.
    pub include_snapshot: Option<bool>,
}

/// `list_speakers` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct ListSpeakersParams {
    /// Part of a name, case-insensitive ("priya", "weber jonas").
    pub query: Option<String>,
    /// Only meetings that started at or after this time (ISO 8601 or "YYYY-MM-DD"; local time without an offset).
    pub from: Option<String>,
    /// Only meetings that started before this time (ISO 8601, or "YYYY-MM-DD" meaning the end of that day).
    pub to: Option<String>,
    /// Include unidentified voices ("Speaker 1"). Default false.
    pub include_unnamed: Option<bool>,
    /// Maximum number of people per page. Default 50, max 500.
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<u32>,
    /// next_cursor of the previous page (same filters) to continue the list.
    pub cursor: Option<String>,
}

/// One person in `list_speakers`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpPerson {
    /// Display name as it appears in transcripts; pass to `speaker` or `participant` filters.
    pub name: String,
    /// Meetings this person was in (spoke, or was on the roster).
    pub meetings: u32,
    /// Meetings in which this person spoke.
    pub meetings_spoken: u32,
    /// Total talk time in milliseconds.
    pub speech_ms: u64,
    /// Number of transcript segments.
    pub segment_count: u64,
    /// Start of the earliest meeting with this person (UTC).
    pub first_seen: DateTime<Utc>,
    /// Start of the latest meeting with this person (UTC).
    pub last_seen: DateTime<Utc>,
    /// Id of the latest meeting with this person.
    pub last_meeting_id: MeetingId,
    /// Title of that meeting; null when untitled.
    pub last_meeting_title: Option<String>,
}

/// One page of `list_speakers`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpeakersPage {
    /// People of this page, most meetings first.
    pub items: Vec<McpPerson>,
    /// Pass as `cursor` for the next page; null on the last page.
    pub next_cursor: Option<String>,
    /// Number of people that match, across all pages.
    pub total: u64,
    /// Meetings that were read to build the list.
    pub meetings_scanned: u64,
}

/// What kind of wording a `find_mentions` line matched.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MentionKind {
    /// Someone says they or the group will do something.
    Commitment,
    /// Someone asks another person to do something.
    Request,
    /// A date or time limit is named.
    Deadline,
    /// Something is agreed or chosen.
    Decision,
    /// Follow-up wording: action items, next steps, circling back.
    FollowUp,
    /// A question, or something said to be unknown.
    Question,
    /// One of the caller's own `phrases` matched.
    Custom,
}

impl MentionKind {
    const BUILT_IN: [MentionKind; 6] = [
        MentionKind::Commitment,
        MentionKind::Request,
        MentionKind::Deadline,
        MentionKind::Decision,
        MentionKind::FollowUp,
        MentionKind::Question,
    ];

    /// The phrases of this kind, lower case, matched at word boundaries.
    fn phrases(self) -> &'static [&'static str] {
        match self {
            MentionKind::Commitment => &[
                "i will",
                "i'll",
                "i am going to",
                "i'm going to",
                "i can take",
                "i can do",
                "i can send",
                "i can look",
                "let me",
                "leave it with me",
                "i need to",
                "i have to",
                "i've got to",
                "we will",
                "we'll",
                "we need to",
                "we have to",
                "we should",
                "we are going to",
                "we're going to",
                "i own",
                "on my plate",
                "my action",
            ],
            MentionKind::Request => &[
                "can you",
                "could you",
                "would you",
                "will you",
                "can someone",
                "could someone",
                "can somebody",
                "need you to",
                "want you to",
                "would you mind",
                "do you mind",
                "please send",
                "please share",
                "please check",
                "please review",
                "please make sure",
                "who can",
                "who will",
                "who is going to",
                "who's going to",
            ],
            MentionKind::Deadline => &[
                "by monday",
                "by tuesday",
                "by wednesday",
                "by thursday",
                "by friday",
                "by saturday",
                "by sunday",
                "by tomorrow",
                "by tonight",
                "by today",
                "by end of",
                "by the end of",
                "by eod",
                "by next",
                "by noon",
                "end of day",
                "end of the day",
                "end of week",
                "end of the week",
                "end of month",
                "end of the month",
                "end of quarter",
                "end of the quarter",
                "deadline",
                "due date",
                "due on",
                "due by",
                "is due",
                "no later than",
                "before the launch",
                "before the release",
                "next week",
                "this week",
                "first thing",
            ],
            MentionKind::Decision => &[
                "we decided",
                "we've decided",
                "we have decided",
                "the decision",
                "decision is",
                "let's go with",
                "we'll go with",
                "we're going with",
                "we are going with",
                "going with",
                "we agreed",
                "we've agreed",
                "agreed",
                "sign off",
                "signed off",
                "sign-off",
                "approved",
                "that's settled",
                "settled on",
                "final call",
                "let's do that",
                "let's not",
                "we won't",
                "we will not",
                "ruled out",
            ],
            MentionKind::FollowUp => &[
                "action item",
                "action items",
                "follow up",
                "follow-up",
                "following up",
                "next step",
                "next steps",
                "takeaway",
                "takeaways",
                "take away",
                "to-do",
                "to do list",
                "circle back",
                "get back to",
                "come back to",
                "take that offline",
                "take it offline",
                "take this offline",
                "set up a call",
                "set up a meeting",
                "schedule a",
                "sync up",
                "check in with",
                "loop in",
                "remind me",
            ],
            MentionKind::Question => &[
                "open question",
                "not sure",
                "don't know",
                "do not know",
                "unclear",
                "need to find out",
                "need to check",
                "need to confirm",
                "need to figure out",
                "to be confirmed",
                "to be decided",
                "tbd",
                "i wonder",
                "any idea",
            ],
            MentionKind::Custom => &[],
        }
    }
}

/// `find_mentions` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct FindMentionsParams {
    /// Only this meeting (an id from list_meetings). Omit to look across meetings in from/to.
    pub meeting_id: Option<String>,
    /// Only meetings that started at or after this time (ISO 8601 or "YYYY-MM-DD"; local time without an offset).
    /// Default: 7 days ago, unless meeting_id is given.
    pub from: Option<String>,
    /// Only meetings that started before this time (ISO 8601, or "YYYY-MM-DD" meaning the end of that day).
    pub to: Option<String>,
    /// Only this person's lines: a name or part of one, case-insensitive ("me", "priya").
    pub speaker: Option<String>,
    /// Kinds of wording to look for. Default: all six built-in kinds (or none when `phrases` is given).
    pub kinds: Option<Vec<MentionKind>>,
    /// Extra words or phrases to look for, case-insensitive, matched as whole words ("budget", "sign off").
    pub phrases: Option<Vec<String>>,
    /// Transcript lines to include before and after each match. Default 1, max 5.
    #[schemars(range(min = 0, max = 5))]
    pub context_lines: Option<u32>,
    /// Maximum number of matching lines per page. Default 40, max 200.
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<u32>,
    /// next_cursor of the previous page (same filters) to continue the list.
    pub cursor: Option<String>,
}

/// One matching line of `find_mentions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpMention {
    pub meeting_id: MeetingId,
    /// Meeting title; null when untitled.
    pub title: Option<String>,
    /// When the meeting started (UTC).
    pub started_at: DateTime<Utc>,
    /// Where the line is, in milliseconds from the start of the meeting.
    pub offset_ms: u64,
    pub mm_ss: String,
    /// Who said it.
    pub speaker: String,
    /// The line, verbatim (automatic speech recognition).
    pub text: String,
    /// Kinds of wording found in the line.
    pub kinds: Vec<MentionKind>,
    /// The phrases that matched.
    pub matched: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_before: Vec<ContextLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_after: Vec<ContextLine>,
}

/// One page of `find_mentions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MentionsPage {
    /// Matching lines of this page, newest meeting first, in time order within a meeting.
    pub items: Vec<McpMention>,
    /// Pass as `cursor` for the next page; null on the last page.
    pub next_cursor: Option<String>,
    /// Number of matching lines across all pages.
    pub total: u64,
    /// Meetings whose transcripts were read.
    pub meetings_scanned: u64,
    /// True when more than 200 meetings were in range and only the newest 200 were read; narrow from/to.
    pub scan_capped: bool,
}

/// `get_recent_activity` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct GetRecentActivityParams {
    /// Report meetings that ended at or after this time (ISO 8601 or "YYYY-MM-DD"; local time without an offset).
    /// Default: 24 hours ago.
    pub since: Option<String>,
    /// Maximum number of finished meetings. Default 20, max 100.
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<u32>,
}

/// `get_recent_activity` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpActivity {
    /// The current time (UTC).
    pub now: DateTime<Utc>,
    /// The current time in this Mac's time zone.
    pub now_local: String,
    /// This Mac's UTC offset, e.g. "-05:00".
    pub timezone: String,
    /// Start of the reported period (UTC).
    pub since: DateTime<Utc>,
    /// Meetings being recorded right now.
    pub recording: Vec<McpMeetingSummary>,
    /// Meetings that ended in the period, newest first.
    pub finished: Vec<McpMeetingSummary>,
    /// True when more meetings finished in the period than `limit`.
    pub finished_truncated: bool,
    /// Recordings without an end time that are no longer being written (started in the period).
    pub unfinished: Vec<McpMeetingSummary>,
}

/// `get_status` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpStatus {
    /// False when the storage folder cannot be read.
    pub ok: bool,
    /// What is wrong, when ok is false.
    pub error: Option<String>,
    /// Server version.
    pub version: String,
    /// The storage folder this server reads.
    pub root: String,
    /// Number of meetings found.
    pub meetings: u64,
    /// Start of the newest meeting (UTC); null when there is none.
    pub newest_meeting_started_at: Option<DateTime<Utc>>,
    /// "ok", "missing" (the app has not built it yet; folders are scanned instead) or "unusable".
    pub index: String,
    /// The current time (UTC).
    pub now: DateTime<Utc>,
    /// The current time in this Mac's time zone.
    pub now_local: String,
    /// This Mac's UTC offset, e.g. "-05:00".
    pub timezone: String,
}

/// Lower case with typographic apostrophes straightened, for phrase matching.
pub(crate) fn normalise(text: &str) -> String {
    text.to_lowercase().replace(['’', '‘', 'ʼ'], "'")
}

/// True when `phrase` occurs in `haystack` with no letter or digit directly before or after it. Both must already
/// be normalised.
pub(crate) fn contains_phrase(haystack: &str, phrase: &str) -> bool {
    if phrase.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(phrase) {
        let at = start + pos;
        let end = at + phrase.len();
        let before_ok = haystack[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = at + haystack[at..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// What to look for in one `find_mentions` call.
#[derive(Debug, Clone)]
pub(crate) struct Matcher {
    kinds: Vec<MentionKind>,
    custom: Vec<String>,
}

impl Matcher {
    /// Built-in kinds default to all six, or to none when only custom phrases were given.
    pub(crate) fn new(
        kinds: Option<Vec<MentionKind>>,
        phrases: Option<Vec<String>>,
    ) -> Result<Self, ErrorData> {
        let custom: Vec<String> = phrases
            .unwrap_or_default()
            .iter()
            .map(|p| normalise(p.trim()))
            .filter(|p| !p.is_empty())
            .collect();
        let mut kinds: Vec<MentionKind> = match kinds {
            Some(k) if !k.is_empty() => k
                .into_iter()
                .filter(|k| *k != MentionKind::Custom)
                .collect(),
            _ if custom.is_empty() => MentionKind::BUILT_IN.to_vec(),
            _ => Vec::new(),
        };
        kinds.sort();
        kinds.dedup();
        if kinds.is_empty() && custom.is_empty() {
            return Err(bad_param(
                "nothing to look for: give kinds (commitment, request, deadline, decision, follow_up, question) or phrases",
            ));
        }
        Ok(Self { kinds, custom })
    }

    /// The kinds and phrases found in `text`; `None` when nothing matched.
    pub(crate) fn find(&self, text: &str) -> Option<(Vec<MentionKind>, Vec<String>)> {
        let hay = normalise(text);
        let mut kinds = Vec::new();
        let mut matched: Vec<String> = Vec::new();
        for kind in &self.kinds {
            let mut hit = false;
            for phrase in kind.phrases() {
                if contains_phrase(&hay, phrase) {
                    hit = true;
                    matched.push((*phrase).to_owned());
                }
            }
            if *kind == MentionKind::Question && hay.trim_end().ends_with('?') {
                hit = true;
                matched.push("?".to_owned());
            }
            if hit {
                kinds.push(*kind);
            }
        }
        let mut custom_hit = false;
        for phrase in &self.custom {
            if contains_phrase(&hay, phrase) {
                custom_hit = true;
                matched.push(phrase.clone());
            }
        }
        if custom_hit {
            kinds.push(MentionKind::Custom);
        }
        matched.dedup();
        (!kinds.is_empty()).then_some((kinds, matched))
    }
}

/// Running totals of one person across meetings.
struct PersonAcc {
    name: String,
    meetings: u32,
    meetings_spoken: u32,
    speech_ms: u64,
    segment_count: u64,
    first: (DateTime<Utc>, MeetingId),
    last: (DateTime<Utc>, MeetingId, Option<String>),
}

impl MeetingsServer {
    /// `get_transcript_context`: the transcript around one moment, optionally with what was on screen.
    pub async fn get_transcript_context(
        &self,
        p: GetTranscriptContextParams,
    ) -> Result<CallToolResult, ErrorData> {
        let before = u64::from(
            p.before_s
                .unwrap_or(CONTEXT_DEFAULT_BEFORE_S)
                .min(CONTEXT_MAX_S),
        );
        let after = u64::from(
            p.after_s
                .unwrap_or(CONTEXT_DEFAULT_AFTER_S)
                .min(CONTEXT_MAX_S),
        );
        let from_ms = p.offset_ms.saturating_sub(before * 1000);
        let to_ms = p.offset_ms.saturating_add(after * 1000).saturating_add(1);
        let include_snapshot = p.include_snapshot.unwrap_or(false);
        let id = p.id.clone();
        let offset_ms = p.offset_ms;
        let out = self
            .blocking(move |c| {
                let loaded = c.load(&id)?;
                let selection = select_lines(&loaded, Some(from_ms), Some(to_ms), None, usize::MAX);
                let md = render_selection_markdown(
                    &loaded,
                    &selection,
                    Some(from_ms),
                    Some(to_ms),
                    None,
                );
                let mut blocks = vec![ContentBlock::text(md)];
                if include_snapshot
                    && let Some((i, entry)) = loaded.frames.frame_at(offset_ms)
                    && let Ok(n) = u32::try_from(i)
                {
                    let (_, _, bytes, _) = c.frame_jpeg(loaded.id.as_str(), n)?;
                    let small = images::preview_jpeg(&bytes).unwrap_or(bytes);
                    blocks.push(ContentBlock::text(format!(
                        "On screen at {}: {}",
                        format_mm_ss(offset_ms),
                        frame_caption(
                            &loaded.id,
                            n,
                            entry.offset_ms,
                            entry.window_title.as_deref()
                        )
                    )));
                    blocks.push(ContentBlock::image(
                        base64::engine::general_purpose::STANDARD.encode(&small),
                        JPEG_MIME,
                    ));
                }
                Ok(blocks)
            })
            .await;
        match out {
            Ok(blocks) => {
                tracing::debug!(meeting = %p.id, offset_ms, "get_transcript_context");
                Ok(CallToolResult::success(blocks))
            }
            Err(e) => tool_error_or(e),
        }
    }

    /// `list_speakers`: people across meetings with meeting counts and talk time.
    pub async fn list_speakers(&self, p: ListSpeakersParams) -> Result<SpeakersPage, ErrorData> {
        let (from, to) = parse_range(p.from.as_deref(), p.to.as_deref())?;
        let filter = ListFilter {
            from,
            to,
            query: None,
            limit: usize::MAX,
            group: None,
        };
        let query = non_empty(p.query.as_deref()).map(str::to_owned);
        let include_unnamed = p.include_unnamed.unwrap_or(false);
        let limit = effective_limit(p.limit, SPEAKERS_DEFAULT_LIMIT, SPEAKERS_MAX_LIMIT);
        let cursor = p.cursor;
        self.blocking(move |c| {
            let meetings = c.list(&filter)?;
            let mut acc: HashMap<String, PersonAcc> = HashMap::new();
            let mut scanned = 0u64;
            for m in &meetings {
                let Some(people) = c.people(&m.id) else {
                    continue;
                };
                scanned += 1;
                for person in people.iter() {
                    if !person.named && !include_unnamed {
                        continue;
                    }
                    if query
                        .as_deref()
                        .is_some_and(|q| !name_matches(&person.name, q))
                    {
                        continue;
                    }
                    let key = if person.named {
                        person.name.to_lowercase()
                    } else {
                        // "Speaker 1" of two meetings is not one person: keep them apart.
                        format!("{}\u{0}{}", person.name.to_lowercase(), m.id)
                    };
                    let e = acc.entry(key).or_insert_with(|| PersonAcc {
                        name: person.name.clone(),
                        meetings: 0,
                        meetings_spoken: 0,
                        speech_ms: 0,
                        segment_count: 0,
                        first: (m.started_at, m.id.clone()),
                        last: (m.started_at, m.id.clone(), m.title.clone()),
                    });
                    e.meetings += 1;
                    e.meetings_spoken += u32::from(person.segments > 0);
                    e.speech_ms += person.speech_ms;
                    e.segment_count += u64::from(person.segments);
                    if m.started_at < e.first.0 {
                        e.first = (m.started_at, m.id.clone());
                    }
                    if m.started_at > e.last.0 {
                        e.last = (m.started_at, m.id.clone(), m.title.clone());
                    }
                }
            }
            let mut people: Vec<McpPerson> = acc
                .into_values()
                .map(|a| McpPerson {
                    name: a.name,
                    meetings: a.meetings,
                    meetings_spoken: a.meetings_spoken,
                    speech_ms: a.speech_ms,
                    segment_count: a.segment_count,
                    first_seen: a.first.0,
                    last_seen: a.last.0,
                    last_meeting_id: a.last.1,
                    last_meeting_title: a.last.2,
                })
                .collect();
            people.sort_by(|a, b| {
                b.meetings
                    .cmp(&a.meetings)
                    .then_with(|| b.speech_ms.cmp(&a.speech_ms))
                    .then_with(|| a.name.cmp(&b.name))
                    .then_with(|| b.last_meeting_id.cmp(&a.last_meeting_id))
            });
            let page = paginate(people, cursor.as_deref(), limit, "list_speakers", |p| {
                format!("{}|{}", p.name, p.last_meeting_id)
            })?;
            tracing::debug!(
                count = page.items.len(),
                total = page.total,
                "list_speakers"
            );
            Ok(SpeakersPage {
                items: page.items,
                next_cursor: page.next_cursor,
                total: page.total,
                meetings_scanned: scanned,
            })
        })
        .await
    }

    /// `find_mentions`: transcript lines containing action-shaped wording, verbatim.
    pub async fn find_mentions(&self, p: FindMentionsParams) -> Result<MentionsPage, ErrorData> {
        let matcher = Matcher::new(p.kinds, p.phrases)?;
        let meeting = non_empty(p.meeting_id.as_deref()).map(str::to_owned);
        let (mut from, to) = parse_range(p.from.as_deref(), p.to.as_deref())?;
        if meeting.is_none() && from.is_none() {
            let default_from = Utc::now() - Duration::days(MENTIONS_DEFAULT_DAYS);
            if to.is_none_or(|t| default_from < t) {
                from = Some(default_from);
            }
        }
        let speaker = non_empty(p.speaker.as_deref()).map(str::to_owned);
        let context = usize::try_from(p.context_lines.unwrap_or(1).min(MAX_CONTEXT_LINES))
            .unwrap_or_default();
        let limit = effective_limit(p.limit, MENTIONS_DEFAULT_LIMIT, MENTIONS_MAX_LIMIT);
        let cursor = p.cursor;
        self.blocking(move |c| {
            let (ids, scan_capped): (Vec<MeetingId>, bool) = match &meeting {
                Some(id) => (vec![c.meeting_dir(id)?.0], false),
                None => {
                    let filter = ListFilter {
                        from,
                        to,
                        query: None,
                        limit: usize::MAX,
                        group: None,
                    };
                    let all = c.list(&filter)?;
                    let capped = all.len() > MENTIONS_MAX_MEETINGS;
                    (
                        all.into_iter()
                            .take(MENTIONS_MAX_MEETINGS)
                            .map(|m| m.id)
                            .collect(),
                        capped,
                    )
                }
            };
            let mut all: Vec<McpMention> = Vec::new();
            let mut scanned = 0u64;
            for id in &ids {
                let loaded = match c.load(id.as_str()) {
                    Ok(l) => l,
                    Err(e) => {
                        tracing::warn!(meeting = %id, error = %e.message, "find_mentions: skipping unreadable meeting");
                        continue;
                    }
                };
                scanned += 1;
                for (i, line) in loaded.lines.iter().enumerate() {
                    let name = loaded.speakers.display_name(&line.speaker_key);
                    if speaker.as_deref().is_some_and(|want| !name_matches(&name, want)) {
                        continue;
                    }
                    let Some((kinds, matched)) = matcher.find(&line.text) else {
                        continue;
                    };
                    let (context_before, context_after) = if context > 0 {
                        context_around(&loaded, i, context)
                    } else {
                        (Vec::new(), Vec::new())
                    };
                    all.push(McpMention {
                        meeting_id: loaded.id.clone(),
                        title: loaded.meeting.title.clone(),
                        started_at: loaded.meeting.started_at,
                        offset_ms: line.offset_ms,
                        mm_ss: format_mm_ss(line.offset_ms),
                        speaker: name,
                        text: line.text.clone(),
                        kinds,
                        matched,
                        context_before,
                        context_after,
                    });
                }
            }
            let page = paginate(all, cursor.as_deref(), limit, "find_mentions", |m| {
                format!("{}|{}|{}", m.meeting_id, m.offset_ms, m.speaker)
            })?;
            tracing::debug!(count = page.items.len(), total = page.total, scanned, "find_mentions");
            Ok(MentionsPage {
                items: page.items,
                next_cursor: page.next_cursor,
                total: page.total,
                meetings_scanned: scanned,
                scan_capped,
            })
        })
        .await
    }

    /// `get_recent_activity`: what is recording now and what finished since `since`.
    pub async fn get_recent_activity(
        &self,
        p: GetRecentActivityParams,
    ) -> Result<McpActivity, ErrorData> {
        let now = Utc::now();
        let since = match non_empty(p.since.as_deref()) {
            Some(s) => parse_bound("since", s, false)?,
            None => now - Duration::hours(24),
        };
        let limit = effective_limit(p.limit, ACTIVITY_DEFAULT_LIMIT, ACTIVITY_MAX_LIMIT);
        self.blocking(move |c| {
            // A meeting that ended after `since` may have started up to a day before it.
            let filter = ListFilter {
                from: Some(since - Duration::hours(24)),
                to: None,
                query: None,
                limit: usize::MAX,
                group: None,
            };
            let mut recording = Vec::new();
            let mut finished = Vec::new();
            let mut unfinished = Vec::new();
            for m in c.list(&filter)? {
                match m.ended_at {
                    Some(end) if end >= since => finished.push(m),
                    Some(_) => {}
                    None if c.is_recording(&m) => recording.push(m),
                    None if m.started_at >= since => unfinished.push(m),
                    None => {}
                }
            }
            let finished_truncated = finished.len() > limit;
            finished.truncate(limit);
            tracing::debug!(
                recording = recording.len(),
                finished = finished.len(),
                "get_recent_activity"
            );
            Ok(McpActivity {
                now,
                now_local: to_local_string(now),
                timezone: local_timezone(),
                since,
                recording,
                finished,
                finished_truncated,
                unfinished,
            })
        })
        .await
    }

    /// `get_status`: version, storage folder, counts and index health.
    pub async fn get_status(&self) -> Result<McpStatus, ErrorData> {
        self.blocking(|c| {
            let now = Utc::now();
            let check = crate::check::run_check(c.root());
            let newest = c
                .list(&ListFilter {
                    limit: 1,
                    ..Default::default()
                })
                .ok()
                .and_then(|v| v.first().map(|m| m.started_at));
            Ok(McpStatus {
                ok: check.ok,
                error: check.error,
                version: env!("CARGO_PKG_VERSION").to_owned(),
                root: c.root().to_string(),
                meetings: check.meetings.unwrap_or(0),
                newest_meeting_started_at: newest,
                index: match c.index_state() {
                    IndexState::Ok => "ok",
                    IndexState::Missing => "missing",
                    IndexState::Unusable => "unusable",
                }
                .to_owned(),
                now,
                now_local: to_local_string(now),
                timezone: local_timezone(),
            })
        })
        .await
    }
}

#[tool_router(router = extra_tool_router, vis = "pub(crate)")]
impl MeetingsServer {
    #[tool(
        name = "get_transcript_context",
        description = GET_TRANSCRIPT_CONTEXT_DESCRIPTION,
        annotations(title = "Read around a moment", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_transcript_context_tool(
        &self,
        params: Parameters<GetTranscriptContextParams>,
    ) -> Result<CallToolResult, ToolFailure> {
        Ok(self.get_transcript_context(params.0).await?)
    }

    #[tool(
        name = "list_speakers",
        description = LIST_SPEAKERS_DESCRIPTION,
        annotations(title = "List people", read_only_hint = true, open_world_hint = false)
    )]
    async fn list_speakers_tool(
        &self,
        params: Parameters<ListSpeakersParams>,
    ) -> Result<Json<SpeakersPage>, ToolFailure> {
        Ok(Json(self.list_speakers(params.0).await?))
    }

    #[tool(
        name = "find_mentions",
        description = FIND_MENTIONS_DESCRIPTION,
        annotations(title = "Find action wording", read_only_hint = true, open_world_hint = false)
    )]
    async fn find_mentions_tool(
        &self,
        params: Parameters<FindMentionsParams>,
    ) -> Result<Json<MentionsPage>, ToolFailure> {
        Ok(Json(self.find_mentions(params.0).await?))
    }

    #[tool(
        name = "get_recent_activity",
        description = GET_RECENT_ACTIVITY_DESCRIPTION,
        annotations(title = "Recent and current meetings", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_recent_activity_tool(
        &self,
        params: Parameters<GetRecentActivityParams>,
    ) -> Result<Json<McpActivity>, ToolFailure> {
        Ok(Json(self.get_recent_activity(params.0).await?))
    }

    #[tool(
        name = "get_status",
        description = GET_STATUS_DESCRIPTION,
        annotations(title = "Server status", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_status_tool(&self) -> Result<Json<McpStatus>, ToolFailure> {
        Ok(Json(self.get_status().await?))
    }
}
