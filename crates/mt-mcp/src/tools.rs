//! Tool parameter and result types + handlers for the five original tools (BACKEND-SPEC 1.4 tool table), extended
//! with cursor paging, speaker filters, a size budget and snapshot previews. The newer tools live in `extra.rs`.
//!
//! The handlers here are plain async methods returning `rmcp::ErrorData` on failure; `server.rs` attaches them to
//! the MCP tool router and turns "caller" errors (unknown meeting, bad parameter) into tool errors
//! (`CallToolResult { is_error: true }`) so the model can read and correct them, while I/O failures stay
//! protocol-level `internal_error`s.

use std::collections::HashMap;

use base64::Engine as _;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use mt_core::ids::{MeetingId, SpeakerKey};
use mt_core::ipc::{App, SearchHitKind, SearchMatch, Speaker};
use mt_core::store::LoadedMeeting;
use mt_core::store::markdown::{MarkdownOptions, render_transcript_md_in};
use mt_core::store::transcript::{TranscriptLine, filter_range};
use mt_core::time::format_mm_ss;
use rmcp::ErrorData;
use rmcp::model::{CallToolResult, ContentBlock};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, ListFilter, SearchFilter, internal};
use crate::images;
use crate::paging::{effective_limit, paginate};
use crate::resources::frame_uri;
use crate::server::MeetingsServer;

pub const LIST_DEFAULT_LIMIT: u32 = 50;
pub const LIST_MAX_LIMIT: u32 = 500;
pub const SEARCH_DEFAULT_LIMIT: u32 = 20;
pub const SEARCH_MAX_LIMIT: u32 = 100;
/// Most hits one search computes before paging (`total` never exceeds it).
pub const SEARCH_SCAN_CAP: usize = 1000;
pub const FRAMES_DEFAULT_LIMIT: u32 = 100;
pub const FRAMES_MAX_LIMIT: u32 = 500;
/// Most previews one `get_frames` call attaches.
pub const MAX_PREVIEWS: usize = 12;
/// Default size budget of `get_meeting` (about 6,000 words).
pub const DEFAULT_MAX_CHARS: u32 = 40_000;
pub const MAX_MAX_CHARS: u32 = 400_000;
/// Most lines of context around a search hit or mention.
pub const MAX_CONTEXT_LINES: u32 = 5;

/// MIME type of every frame image.
pub const JPEG_MIME: &str = "image/jpeg";

/// `list_meetings` description shown to the model.
pub const LIST_MEETINGS_DESCRIPTION: &str = "List meetings recorded on this Mac by Meetings Tracker (Microsoft \
Teams calls and manual recordings), newest first. Each item has the meeting `id` that every other tool needs, the \
title, start/end time (UTC, ISO 8601, plus started_at_local in this Mac's time zone), duration, participants \
(speaker names, then silent attendees, then \"Me\" = the person who recorded) and the number of screen snapshots. \
Start here to find a meeting: use `from`/`to` for a date range (\"yesterday's standup\", \"all meetings this week\" \
when planning a sprint; a date or time without an offset is in this Mac's local time, reported as `timezone`), \
`query` to match words in the title or participant names (prefix match, every word must match, e.g. \"priya q4\") \
and `participant` to keep only meetings a person was in. To find meetings by what was said, use search_transcripts \
instead. `group` narrows the list to one of the user's groups (see list_groups) \
and each item's `group` names the one it is in. The result is one page: `items`, `total` (all matches) and `next_cursor`; pass next_cursor back as `cursor` \
with the same filters for the next page. `ended_at: null` means the meeting is still being recorded. Read-only.";

/// `get_meeting` description shown to the model.
pub const GET_MEETING_DESCRIPTION: &str = "Read one meeting's transcript. The default format \"markdown\" returns a \
header (title, date and time, duration, participants, snapshot and segment counts) followed by the transcript grouped \
into speaker paragraphs, each stamped [mm:ss] from the start of the meeting, with an image marker \
![mm:ss](meeting://<id>/frames/<n>.jpg) wherever the shared screen changed (call get_frame with that n to see the \
slide or document). This is the best input for summarising a meeting, extracting decisions, open questions, action \
items and their owners, and turning them into a task plan or follow-up message. A reply holds at most max_chars of \
speech (default 40000, about 6,000 words): a longer meeting stops at a speaker turn and says which from_ms continues \
it, so read on until no continuation is given. Read a window with from_ms/to_ms (milliseconds from the meeting start) \
and one person's lines with `speaker`. format \"outline\" is the cheap first look at a long meeting: speakers with \
talk time, snapshot times, and a table of who spoke and how much in each five minutes (each minute for meetings \
under 20 minutes), with no transcript text beyond each section's opening words. format \"json\" returns structured data: the summary, the speakers with talk time, and every \
segment with exact offset_ms, duration_ms, speaker and text. Speaker names come from the Teams roster or voice \
clustering; unidentified voices appear as \"Speaker N\" and \"Me\" is the person who recorded. The text is automatic \
speech recognition: expect occasional misheard words, especially names and jargon, and a \"partial\" marker where \
transcription was cut off. Read-only.";

/// `search_transcripts` description shown to the model.
pub const SEARCH_TRANSCRIPTS_DESCRIPTION: &str = "Search across every meeting: what was said, meeting titles and \
participant names, and what was on shared screens (window titles, and on-screen text where it has been read). \
Words match in any form (\"decide\" also finds \"decided\", \"deciding\"; \"deploy\" finds \"deployment\"), and \
all words must match unless you write OR between them. Use \"double quotes\" for an exact phrase and -word to \
exclude a word. When the on-device language model is installed, passages that mean the same as the query are found \
too even if they share no words (matched: \"semantic\"), so a natural-language question works as a query. \
Narrow the search with the parameters speaker, app, group, kind, from and to, or inline in the query: \
speaker:priya app:teams group:\"customer calls\" in:slides after:2026-11-01 before:2026-12-01 on:2026-11-03 \
(dates also accept today, yesterday, 7d, 2026-11). A query made only of filters lists the matching meetings. \
Returns hits grouped by meeting, best match first (sort: \"newest\" for newest meeting first), each with \
meeting_id, the meeting title and started_at, offset_ms (milliseconds from that meeting's start) and mm_ss, speaker, and a \
short snippet with the matched words in **bold**. kind is \"segment\" (something said), \"title\" (the meeting \
title or a participant matched; offset 0) or \"frame\" (a screen snapshot; use get_frames/get_frame to see it). \
Use it to find where a project, customer, decision, deadline or person came up. `meeting_id` keeps the hits of one \
meeting. context_lines (0 to 5) adds the transcript lines before and after each spoken hit, which is usually enough \
to answer without another call; for more, call get_transcript_context with the hit's meeting_id and offset_ms. \
The result is one page: `total` counts all hits (at most 1000 are computed) and `next_cursor` continues the list. \
Read-only.";

/// `get_frames` description shown to the model.
pub const GET_FRAMES_DESCRIPTION: &str = "List the screen snapshots of one meeting: captures of the Teams call \
window or the shared screen, kept whenever the picture changed (a new slide, a different shared document) and at \
least every 5 minutes. Each item has the index to pass to get_frame, offset_ms and mm:ss on the same clock as the \
transcript, the window title, the pixel size, the JPEG's path on this Mac and, once the snapshot has been read on device, the \
start of the text that was on screen (text) with its word count (text_words). Use from_ms/to_ms to find what was on \
screen while a topic was discussed; call get_screen_text for the full text or get_frame for the picture. Set previews=true to also receive small images (512 px wide, about 30 KB each) of \
up to 12 snapshots of the page, a contact sheet for choosing which ones to open at full size with get_frame. `total` \
counts the snapshots in the range and `next_cursor` continues the list. Returns no items when nothing was captured. \
Read-only.";

/// `get_screen_text` description shown to the model.
pub const GET_SCREEN_TEXT_DESCRIPTION: &str = "Return the text that was on screen during one meeting, read off its \
screen snapshots on device (OCR): slide titles and bullets, document and ticket text, numbers on dashboards, code. \
The result is markdown with one section per snapshot, headed by its time (mm:ss on the transcript's clock), frame \
index and window title, in the order shown. This is much cheaper than get_frame and usually enough to know what a \
slide said; fetch the image with get_frame only when layout, charts or pictures matter. OCR can misread small or \
stylised text. Snapshots without text (camera views) are listed in one line at the end. Use from_ms/to_ms to limit \
the range. Read-only.";

/// `get_frame` description shown to the model.
pub const GET_FRAME_DESCRIPTION: &str = "Return one screen snapshot of a meeting as a JPEG image plus a caption with \
its time and window title. Use it to read what was shared during the call — slides, dashboards, documents, tickets, \
code, diagrams — details that are often missing from the spoken transcript. frame is the index from get_frames, or \
the n of a meeting://<id>/frames/<n>.jpg marker in get_meeting's markdown. size \"full\" (default) is up to 1920 px \
wide, typically 150–400 KB, and is what you need to read text; size \"preview\" is 512 px wide, about 30 KB, enough to \
tell slides apart. When the snapshot has been read on device, the text found on it follows the caption. Full images \
are large: fetch only the frames you need, and prefer get_screen_text when the words are all you need. Read-only.";

/// `get_audio_clip` description shown to the model.
pub const GET_AUDIO_CLIP_DESCRIPTION: &str = "Return up to 60 seconds of a meeting's recorded audio as a WAV clip \
(16 kHz mono, about 2 MB per minute) plus a caption. Use it to check a passage the transcript may have misheard \
(a name, a number, a product term), to hear tone or emphasis, or to confirm who is speaking. from_ms and to_ms are \
milliseconds from the start of the meeting, the same clock as get_meeting and search_transcripts; a segment's \
offset_ms and offset_ms + duration_ms make a good window. Windows longer than 60000 ms are refused: ask for a \
shorter one. stream is \"both\" (default, the call and the microphone mixed), \"system\" (the other participants) \
or \"mic\" (the person who recorded). Audio is only kept for a limited time, set in the app (30 days by default), \
and may have been removed or never kept; the error then says so and the transcript is still available. Clips are \
large: fetch only what you need. Read-only.";

/// Longest clip `get_audio_clip` returns.
pub const MAX_CLIP_MS: u64 = 60_000;
/// MIME type of an audio clip.
pub const WAV_MIME: &str = "audio/wav";
/// `list_groups` description shown to the model.
pub const LIST_GROUPS_DESCRIPTION: &str = "List the groups the user sorts meetings into in Meetings Tracker, for \
example \"1:1s\", \"Standups\" or \"Client calls\": the kinds of conversation they have. Each entry has the group \
name, how many meetings are in it and, when the group fills itself, the rules in words. Use it to learn how the user \
organises their meetings, then pass a name as `group` to list_meetings (\"what came up in my client calls this \
month\", \"my last three 1:1s\"). `ungrouped` counts the meetings in no group. Returns no groups when the user has \
not created any. Read-only.";

/// `list_meetings` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct ListMeetingsParams {
    /// Only meetings that started at or after this time. ISO 8601: "2026-10-31T14:00:00Z", or a date
    /// "2026-10-31" (start of that day). Without an offset the time is in this Mac's local time zone.
    pub from: Option<String>,
    /// Only meetings that started before this time. Same formats as `from`; a date alone means the end of that day,
    /// so from "2026-10-27" to "2026-10-31" covers five whole days.
    pub to: Option<String>,
    /// Words to match in the meeting title or participant names (prefix match; every word must match).
    pub query: Option<String>,
    /// Only meetings this person took part in: a name or part of one, case-insensitive ("priya", "Jonas Weber").
    /// Names come from list_speakers.
    pub participant: Option<String>,
    /// Maximum number of meetings per page, newest first. Default 50, max 500.
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<u32>,
    /// Only meetings in this group: a group name from list_groups (case-insensitive), e.g. "Standups" or
    /// "Client calls". "none" lists the meetings that are in no group.
    pub group: Option<String>,
    /// next_cursor of the previous page (same filters) to continue the list.
    pub cursor: Option<String>,
}

/// `list_groups` takes no parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct ListGroupsParams {}

/// One group in `list_groups`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpGroup {
    /// Stable group id.
    pub id: String,
    /// Group name as the user wrote it; pass it as `group` to list_meetings.
    pub name: String,
    /// Number of meetings in the group.
    pub meeting_count: u64,
    /// The rules that file meetings into this group automatically, in words; null when the user fills it by hand.
    pub rules: Option<String>,
}

/// `list_groups` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpGroupList {
    /// Groups in the order the user arranged them.
    pub groups: Vec<McpGroup>,
    /// Meetings that are in no group.
    pub ungrouped: u64,
}

/// Output format of `get_meeting`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeetingFormat {
    /// Structured summary, speakers and segments.
    Json,
    /// Readable transcript with header, speaker paragraphs, `[mm:ss]` stamps and snapshot markers.
    #[default]
    Markdown,
    /// Speakers, snapshot times and a five-minute table of who spoke, without the transcript text.
    Outline,
}

/// `get_meeting` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct GetMeetingParams {
    /// Meeting id from list_meetings or search_transcripts, e.g. "2026-10-31T14-02-11Z-k7m2qz".
    pub id: String,
    /// Start of the window to read, in ms from the start of the meeting (inclusive). Omit to read from the beginning.
    pub from_ms: Option<u64>,
    /// End of the window to read, in milliseconds from the start of the meeting (exclusive). Omit to read to the end.
    pub to_ms: Option<u64>,
    /// "markdown" (default): readable transcript. "json": structured speakers and segments. "outline": who spoke
    /// when, without the text.
    pub format: Option<MeetingFormat>,
    /// Only this person's lines: a name or part of one, case-insensitive ("priya", "me", "Speaker 2").
    pub speaker: Option<String>,
    /// Size budget in characters of speech. Default 40000, max 400000. When the meeting is longer the reply stops at
    /// a speaker turn and names the from_ms that continues it.
    #[schemars(range(min = 500, max = 400000))]
    pub max_chars: Option<u32>,
}

/// `search_transcripts` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct SearchTranscriptsParams {
    /// What to search for: words, "exact phrases", -excluded words, OR, and optional inline filters such as
    /// speaker:priya or after:2026-11-01. Case- and accent-insensitive.
    pub query: String,
    /// Only what this person said (case-insensitive part of the name, e.g. "priya"); for title and screen hits,
    /// only meetings they took part in.
    pub speaker: Option<String>,
    /// Only meetings recorded from this app: "teams" or "manual".
    pub app: Option<String>,
    /// Only meetings in this group (name or id); "none" for ungrouped meetings.
    pub group: Option<String>,
    /// Only hits of this kind: "segment" (spoken), "frame" (shared screen) or "title".
    pub kind: Option<SearchHitKind>,
    /// "relevance" (default): best match first. "newest": newest meeting first.
    pub sort: Option<SearchSort>,
    /// "hybrid" (default): keywords plus search by meaning when the model is installed. "keyword": keywords only.
    pub mode: Option<SearchMode>,
    /// Maximum number of hits per page. Default 20, max 100.
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<u32>,
    /// Only meetings that started at or after this time (ISO 8601 or "YYYY-MM-DD"; local time without an offset).
    pub from: Option<String>,
    /// Only meetings that started before this time (ISO 8601, or "YYYY-MM-DD" meaning the end of that day).
    pub to: Option<String>,
    /// Only hits in this meeting (an id from list_meetings).
    pub meeting_id: Option<String>,
    /// Transcript lines to include before and after each spoken hit. Default 0, max 5.
    #[schemars(range(min = 0, max = 5))]
    pub context_lines: Option<u32>,
    /// next_cursor of the previous page (same query and filters) to continue the list.
    pub cursor: Option<String>,
}

/// Order of `search_transcripts` results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchSort {
    Relevance,
    Newest,
}

/// How `search_transcripts` matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    Hybrid,
    Keyword,
}

/// `get_frames` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct GetFramesParams {
    /// Meeting id from list_meetings or search_transcripts.
    pub id: String,
    /// Only snapshots taken at or after this offset (milliseconds from the start of the meeting).
    pub from_ms: Option<u64>,
    /// Only snapshots taken before this offset (milliseconds from the start of the meeting).
    pub to_ms: Option<u64>,
    /// Maximum number of snapshots per page, in time order. Default 100, max 500.
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<u32>,
    /// next_cursor of the previous page (same filters) to continue the list.
    pub cursor: Option<String>,
    /// Also return small preview images of up to 12 snapshots of this page, spread evenly. Default false.
    pub previews: Option<bool>,
}

/// Image size of `get_frame`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FrameSize {
    /// The stored JPEG, up to 1920 px wide.
    #[default]
    Full,
    /// 512 px wide.
    Preview,
}

/// `get_screen_text` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetScreenTextParams {
    /// Meeting id from list_meetings or search_transcripts.
    pub id: String,
    /// Only snapshots taken at or after this offset (milliseconds from the start of the meeting).
    pub from_ms: Option<u64>,
    /// Only snapshots taken before this offset (milliseconds from the start of the meeting).
    pub to_ms: Option<u64>,
}

/// `get_frame` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct GetFrameParams {
    /// Meeting id from list_meetings or search_transcripts.
    pub id: String,
    /// Frame index: the `index` of a get_frames entry (0 = the first snapshot of the meeting).
    pub frame: u32,
    /// "full" (default) to read what is on screen, "preview" for a small image.
    pub size: Option<FrameSize>,
}

/// Which recording `get_audio_clip` reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClipStream {
    /// The call and the microphone mixed.
    #[default]
    Both,
    /// The call: everyone except the person who recorded.
    System,
    /// The microphone: the person who recorded.
    Mic,
}

/// `get_audio_clip` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetAudioClipParams {
    /// Meeting id from list_meetings or search_transcripts.
    pub id: String,
    /// Start of the clip, in milliseconds from the start of the meeting.
    pub from_ms: u64,
    /// End of the clip (exclusive), in milliseconds from the start of the meeting. At most 60000 after from_ms.
    pub to_ms: u64,
    /// "both" (default), "system" or "mic".
    #[serde(default)]
    pub stream: Option<ClipStream>,
}

/// A 16 kHz mono 16-bit WAV file holding `samples`.
pub(crate) fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let rate = mt_core::audio::SAMPLE_RATE;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// One meeting in `list_meetings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpMeetingSummary {
    /// Meeting id (pass to get_meeting, get_frames, get_frame).
    pub id: MeetingId,
    /// Title from the Teams window or the user; null when untitled.
    pub title: Option<String>,
    /// When recording started (UTC).
    pub started_at: DateTime<Utc>,
    /// The same instant in this Mac's time zone, e.g. "2026-10-31T10:02:11-04:00".
    #[serde(default)]
    pub started_at_local: String,
    /// When recording ended (UTC); null while the meeting is still being recorded.
    pub ended_at: Option<DateTime<Utc>>,
    /// Length of the recording in milliseconds.
    pub duration_ms: u64,
    /// Display names: named speakers by talk time, unnamed "Speaker N", silent attendees, then "Me".
    pub participants: Vec<String>,
    /// Number of screen snapshots.
    pub frame_count: u32,
    /// "teams" (detected Teams call) or "manual" (recorded by hand).
    pub app: App,
    /// The app crashed during the meeting and the recording was recovered; the end may be missing.
    pub recovered: bool,
    /// Name of the group the user (or a rule of theirs) filed this meeting under, e.g. "Standups"; null when none.
    pub group: Option<String>,
}

/// One page of `list_meetings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingsPage {
    /// Meetings of this page, newest first.
    pub items: Vec<McpMeetingSummary>,
    /// Pass as `cursor` for the next page; null on the last page.
    pub next_cursor: Option<String>,
    /// Number of meetings that match the filters, across all pages.
    pub total: u64,
    /// This Mac's UTC offset now, e.g. "-05:00". Dates without an offset are read in this zone.
    pub timezone: String,
}

/// One transcript segment in `get_meeting` json.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpSegment {
    /// Segment id, unique within the meeting ("s-000123" system audio, "m-000017" microphone).
    pub id: String,
    /// Start, in milliseconds from the start of the meeting.
    pub offset_ms: u64,
    /// Length in milliseconds.
    pub duration_ms: u64,
    /// Key into `speakers`.
    pub speaker_key: SpeakerKey,
    /// Speaker display name.
    pub speaker: String,
    /// What was said (automatic speech recognition).
    pub text: String,
}

/// `get_meeting` json result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpMeeting {
    /// The meeting.
    pub summary: McpMeetingSummary,
    /// Speakers with segment counts and talk time; `name` is null for an unidentified voice ("Speaker N").
    pub speakers: Vec<Speaker>,
    /// Segments in time order, restricted to `from_ms`/`to_ms`/`speaker` when given.
    pub segments: Vec<McpSegment>,
    /// How complete the capture was: `verdict` is "complete", "partial", "nothing" or "not_checked" (recorded
    /// before health checks existed); `summary` says what is missing; `gaps` are stretches with no audio or
    /// transcript, as meeting offsets. Do not treat silence inside a gap as nobody speaking.
    pub capture: mt_core::ipc::HealthReport,
    /// Set when the size budget cut the reply: call get_meeting again with this from_ms for the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_from_ms: Option<u64>,
}

/// One snapshot reference in a `get_meeting` outline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OutlineFrame {
    /// Pass to get_frame.
    pub index: u32,
    pub offset_ms: u64,
    pub mm_ss: String,
    pub window_title: Option<String>,
}

/// One stretch of a meeting in a `get_meeting` outline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OutlineSection {
    /// Pass as get_meeting's from_ms/to_ms to read this stretch.
    pub from_ms: u64,
    pub to_ms: u64,
    /// "05:00–10:00"
    pub span: String,
    /// Who spoke in it, most talk first.
    pub speakers: Vec<String>,
    pub segments: u32,
    /// Characters of speech, the unit of get_meeting's max_chars.
    pub chars: u64,
    /// The first words said in it (verbatim, not a summary).
    pub opening_words: String,
}

/// `get_meeting` outline result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpOutline {
    pub summary: McpMeetingSummary,
    pub speakers: Vec<Speaker>,
    pub segment_count: u64,
    /// Characters of speech in the whole meeting (compare with max_chars).
    pub char_count: u64,
    pub word_count: u64,
    pub frames: Vec<OutlineFrame>,
    pub sections: Vec<OutlineSection>,
}

/// A transcript line shown as context around a hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContextLine {
    pub offset_ms: u64,
    pub mm_ss: String,
    pub speaker: String,
    pub text: String,
}

/// One `search_transcripts` hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpSearchHit {
    /// Meeting id.
    pub meeting_id: MeetingId,
    /// Meeting title; null when untitled.
    pub title: Option<String>,
    /// When the meeting started (UTC).
    pub started_at: DateTime<Utc>,
    /// Where the hit is, in milliseconds from the start of the meeting (0 for title hits).
    pub offset_ms: u64,
    /// The same offset as "mm:ss".
    #[serde(default)]
    pub mm_ss: String,
    /// Who said it (segment hits); empty for title and frame hits.
    pub speaker: String,
    /// Plain text with **bold** markers.
    pub snippet: String,
    /// "segment", "title" or "frame".
    pub kind: SearchHitKind,
    /// Lines just before a spoken hit (when context_lines > 0).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_before: Vec<ContextLine>,
    /// Lines just after a spoken hit (when context_lines > 0).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_after: Vec<ContextLine>,
    /// "keyword" (the words matched), "semantic" (found by meaning; no bold words) or "both".
    pub matched: SearchMatch,
}

/// One page of `search_transcripts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HitsPage {
    /// Hits of this page, in the order asked for with `sort`.
    pub items: Vec<McpSearchHit>,
    /// Pass as `cursor` for the next page; null on the last page.
    pub next_cursor: Option<String>,
    /// Number of hits across all pages (at most 1000 are computed).
    pub total: u64,
}

/// One screen snapshot in `get_frames`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpFrame {
    /// Pass to get_frame.
    pub index: u32,
    /// When it was captured, in milliseconds from the start of the meeting.
    pub offset_ms: u64,
    /// The same offset as "mm:ss" (or "h:mm:ss"), as printed in the transcript.
    pub mm_ss: String,
    /// Title of the captured window (usually the Teams meeting window); null for a full-display capture.
    pub window_title: Option<String>,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Absolute path of the JPEG on this Mac.
    pub file: String,
    /// The first 300 characters of the text read off the snapshot; null when it has not been read or shows none.
    pub text: Option<String>,
    /// Words in the full text (get_screen_text returns all of it); null when the snapshot has not been read.
    pub text_words: Option<u32>,
}

/// Characters of a snapshot's text shown in `get_frames`.
pub(crate) const FRAME_TEXT_PREVIEW_CHARS: usize = 300;

/// The start of `text` on one line, cut at a character boundary with an ellipsis.
pub(crate) fn text_preview(text: &str) -> Option<String> {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    if flat.chars().count() <= FRAME_TEXT_PREVIEW_CHARS {
        return Some(flat);
    }
    let mut cut: String = flat.chars().take(FRAME_TEXT_PREVIEW_CHARS).collect();
    cut.push('…');
    Some(cut)
}

/// The markdown of `get_screen_text` for the frames in `[from_ms, to_ms)`.
pub(crate) fn render_screen_text(
    id: &MeetingId,
    frames: &mt_core::store::frames::FrameIndex,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
) -> String {
    let mut out = format!("# Text on screen in meeting {id}\n");
    let mut blank = Vec::new();
    let mut unread = 0usize;
    let mut sections = 0usize;
    for (i, f) in frames.frames.iter().enumerate() {
        if from_ms.is_some_and(|from| f.offset_ms < from)
            || to_ms.is_some_and(|to| f.offset_ms >= to)
        {
            continue;
        }
        let stamp = format_mm_ss(f.offset_ms);
        match f.ocr_text.as_deref().map(str::trim) {
            None if f.ocr_words.is_none() => unread += 1,
            None | Some("") => blank.push(format!("{stamp} (frame {i})")),
            Some(text) => {
                sections += 1;
                out.push_str(&format!("\n## [{stamp}] frame {i}"));
                if let Some(title) = f.window_title.as_deref().filter(|t| !t.is_empty()) {
                    out.push_str(&format!(" — {title}"));
                }
                out.push_str("\n\n");
                out.push_str(text);
                out.push('\n');
            }
        }
    }
    if sections == 0 && blank.is_empty() && unread == 0 {
        out.push_str("\nNo screen snapshots in this range.\n");
    }
    if !blank.is_empty() {
        out.push_str(&format!(
            "\nSnapshots without text: {}.\n",
            blank.join(", ")
        ));
    }
    if unread > 0 {
        out.push_str(&format!(
            "\n{unread} snapshot(s) have not been read yet (the app reads them after the meeting); use get_frame to see them.\n"
        ));
    }
    out
}

/// One page of `get_frames`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FramesPage {
    /// Snapshots of this page, in time order.
    pub items: Vec<McpFrame>,
    /// Pass as `cursor` for the next page; null on the last page.
    pub next_cursor: Option<String>,
    /// Number of snapshots in the requested range, across all pages.
    pub total: u64,
    /// Indexes of the snapshots whose preview images follow (when previews=true), in the order of the images.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preview_indexes: Vec<u32>,
}

/// An `invalid_params` error (a tool error the model can correct).
pub(crate) fn bad_param(msg: impl Into<String>) -> ErrorData {
    ErrorData::invalid_params(msg.into(), None)
}

/// This Mac's UTC offset now, as "+02:00".
pub(crate) fn local_timezone() -> String {
    Local::now().format("%:z").to_string()
}

/// `t` in this Mac's time zone, RFC 3339 with offset and whole seconds.
pub(crate) fn to_local_string(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

/// Parses a `from`/`to` bound in the local time zone (see [`parse_bound_in`]).
pub(crate) fn parse_bound(name: &str, s: &str, upper: bool) -> Result<DateTime<Utc>, ErrorData> {
    parse_bound_in(name, s, upper, &Local)
}

/// Parses a `from`/`to` bound. Accepts RFC 3339, a naive date-time or a date; without an offset the value is read in
/// `tz`. A date `to` (upper bound) is the end of that day.
pub(crate) fn parse_bound_in<Tz: TimeZone>(
    name: &str,
    s: &str,
    upper: bool,
    tz: &Tz,
) -> Result<DateTime<Utc>, ErrorData> {
    let s = s.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok(t.with_timezone(&Utc));
    }
    // A local time skipped by a clock change resolves to the first valid instant after it.
    let in_tz = |naive: NaiveDateTime| {
        tz.from_local_datetime(&naive)
            .earliest()
            .or_else(|| {
                tz.from_local_datetime(&(naive + chrono::Duration::hours(1)))
                    .earliest()
            })
            .map(|t| t.with_timezone(&Utc))
    };
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, fmt)
            && let Some(t) = in_tz(t)
        {
            return Ok(t);
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let day = if upper { d.succ_opt() } else { Some(d) };
        if let Some(t) = day.and_then(|d| d.and_hms_opt(0, 0, 0)).and_then(in_tz) {
            return Ok(t);
        }
    }
    Err(bad_param(format!(
        "{name}: {s:?} is not a date; use ISO 8601 like \"2026-10-31T14:00:00Z\" or \"2026-10-31\""
    )))
}

/// A validated `[from, to)` pair of start-time bounds.
pub(crate) type TimeRange = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// Validated `from`/`to` pair.
pub(crate) fn parse_range(from: Option<&str>, to: Option<&str>) -> Result<TimeRange, ErrorData> {
    let from = from
        .filter(|s| !s.trim().is_empty())
        .map(|s| parse_bound("from", s, false))
        .transpose()?;
    let to = to
        .filter(|s| !s.trim().is_empty())
        .map(|s| parse_bound("to", s, true))
        .transpose()?;
    if let (Some(f), Some(t)) = (from, to)
        && f >= t
    {
        return Err(bad_param(format!(
            "from ({}) must be before to ({})",
            f.to_rfc3339(),
            t.to_rfc3339()
        )));
    }
    Ok((from, to))
}

/// Validates `from_ms`/`to_ms`.
pub(crate) fn check_ms_range(from_ms: Option<u64>, to_ms: Option<u64>) -> Result<(), ErrorData> {
    match (from_ms, to_ms) {
        (Some(f), Some(t)) if f >= t => Err(bad_param(format!(
            "from_ms ({f}) must be less than to_ms ({t})"
        ))),
        _ => Ok(()),
    }
}

/// A trimmed, non-empty optional string parameter.
pub(crate) fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

/// True when every word of `want` occurs in `name` (case-insensitive), so "priya" and "sharma priya" both find
/// "Priya Sharma". An empty `want` matches nothing.
pub(crate) fn name_matches(name: &str, want: &str) -> bool {
    let name = name.to_lowercase();
    let mut words = want.split_whitespace().peekable();
    words.peek().is_some() && words.all(|w| name.contains(&w.to_lowercase()))
}

/// The lines of one `get_meeting` reply and where the next one starts.
pub(crate) struct Selection {
    pub lines: Vec<TranscriptLine>,
    /// Lines that matched the window and speaker before the size budget was applied.
    pub matched: usize,
    /// Offset of the first line left out by the budget.
    pub next_from_ms: Option<u64>,
}

/// The lines in `[from_ms, to_ms)` said by `speaker`, cut at `max_chars` of speech (always at least one line).
pub(crate) fn select_lines(
    loaded: &LoadedMeeting,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
    speaker: Option<&str>,
    max_chars: usize,
) -> Selection {
    let wanted: Vec<&TranscriptLine> = filter_range(&loaded.lines, from_ms, to_ms)
        .into_iter()
        .filter(|l| {
            speaker.is_none_or(|want| {
                name_matches(&loaded.speakers.display_name(&l.speaker_key), want)
            })
        })
        .collect();
    let matched = wanted.len();
    let mut used = 0usize;
    let mut lines = Vec::new();
    let mut next_from_ms = None;
    for l in wanted {
        let cost = l.text.chars().count();
        if !lines.is_empty() && used + cost > max_chars {
            next_from_ms = Some(l.offset_ms);
            break;
        }
        used += cost;
        lines.push(l.clone());
    }
    Selection {
        lines,
        matched,
        next_from_ms,
    }
}

/// `max_chars` after defaulting and clamping.
pub(crate) fn effective_max_chars(max_chars: Option<u32>) -> usize {
    let n = match max_chars {
        None | Some(0) => DEFAULT_MAX_CHARS,
        Some(n) => n.clamp(500, MAX_MAX_CHARS),
    };
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// Rewrites `](frames/<file>)` image links into `](meeting://<id>/frames/<n>.jpg)` using the frame's index.
fn rewrite_frame_links(md: &str, id: &MeetingId, index_of: &HashMap<&str, usize>) -> String {
    const NEEDLE: &str = "](frames/";
    let mut out = String::with_capacity(md.len() + 64);
    let mut rest = md;
    while let Some(pos) = rest.find(NEEDLE) {
        let after = &rest[pos + NEEDLE.len()..];
        let Some(close) = after.find(')') else {
            break;
        };
        out.push_str(&rest[..pos]);
        match index_of.get(&after[..close]) {
            Some(n) => {
                out.push_str("](");
                out.push_str(&frame_uri(id, *n));
                out.push(')');
            }
            None => out.push_str(&rest[pos..pos + NEEDLE.len() + close + 1]),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The markdown of `get_meeting`: the `transcript.md` rendering of `selection`, with frame links pointing at
/// `meeting://` resources, an excerpt line when a window or speaker was requested and a continuation line when the
/// size budget cut the reply.
pub(crate) fn render_selection_markdown(
    loaded: &LoadedMeeting,
    selection: &Selection,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
    speaker: Option<&str>,
) -> String {
    let lines = &selection.lines;
    let end_ms = selection.next_from_ms.or(to_ms);
    let mut frames = loaded.frames.clone();
    if let Some(t) = end_ms {
        frames.frames.retain(|f| f.offset_ms < t);
    }
    if let Some(f) = from_ms
        && let Some(first_kept) = frames.frame_at(f).map(|(_, e)| e.offset_ms)
    {
        // Keep the snapshot that was on screen at `from_ms` and everything after it.
        frames.frames.retain(|e| e.offset_ms >= first_kept.min(f));
    }
    let md = render_transcript_md_in(
        &loaded.meeting,
        &loaded.speakers,
        lines,
        &frames,
        &MarkdownOptions::default(),
        Some(&loaded.dir),
    );
    let index_of: HashMap<&str, usize> = loaded
        .frames
        .frames
        .iter()
        .enumerate()
        .map(|(i, f)| (f.file.as_str(), i))
        .collect();
    let mut md = rewrite_frame_links(&md, &loaded.id, &index_of);
    let mut notes = Vec::new();
    if from_ms.is_some() || to_ms.is_some() {
        notes.push(format!(
            "- **Excerpt:** {} – {} ({} of {} segments; call get_meeting with other from_ms/to_ms for more)",
            format_mm_ss(from_ms.unwrap_or(0)),
            to_ms.map_or_else(|| "end".to_owned(), format_mm_ss),
            selection.matched,
            loaded.lines.len()
        ));
    }
    if let Some(want) = speaker {
        notes.push(format!(
            "- **Speaker filter:** only lines by speakers matching \"{want}\" ({} of {} segments)",
            selection.matched,
            loaded.lines.len()
        ));
    }
    if let Some(next) = selection.next_from_ms {
        notes.push(format!(
            "- **Truncated:** this reply stops at {} to stay within max_chars ({} of {} matching segments shown); call get_meeting again with from_ms={next} for the rest",
            format_mm_ss(next),
            lines.len(),
            selection.matched
        ));
    }
    if !notes.is_empty() {
        let note = notes.join("\n");
        match md.find("\n\n## Transcript") {
            Some(pos) => md.insert_str(pos, &format!("\n{note}")),
            None => md.insert_str(0, &format!("{note}\n\n")),
        }
    }
    if let Some(next) = selection.next_from_ms {
        md.push_str(&format!(
            "\n\n_Continues at {}: call get_meeting with from_ms={next}._\n",
            format_mm_ss(next)
        ));
    }
    md
}

/// The MCP summary of a loaded meeting.
pub(crate) fn loaded_summary(
    loaded: &LoadedMeeting,
    groups: &mt_core::groups::GroupsFile,
) -> McpMeetingSummary {
    crate::catalog::summary_from_ipc(&loaded.meeting.to_summary(None), groups)
}

/// The json form of `get_meeting`.
pub(crate) fn selection_json(
    loaded: &LoadedMeeting,
    selection: &Selection,
    groups: &mt_core::groups::GroupsFile,
) -> McpMeeting {
    let stats = loaded.stats();
    let segments = selection
        .lines
        .iter()
        .map(|l| McpSegment {
            id: l.id.as_str().to_owned(),
            offset_ms: l.offset_ms,
            duration_ms: l.duration_ms,
            speaker_key: l.speaker_key.clone(),
            speaker: loaded.speakers.display_name(&l.speaker_key),
            text: l.text.clone(),
        })
        .collect();
    McpMeeting {
        summary: loaded_summary(loaded, groups),
        speakers: loaded.speakers.to_ipc(&stats),
        segments,
        capture: loaded.meeting.health.report(),
        next_from_ms: selection.next_from_ms,
    }
}

/// Length of one outline section for a meeting of `duration_ms`.
fn outline_bucket_ms(duration_ms: u64) -> u64 {
    if duration_ms <= 20 * 60_000 {
        60_000
    } else {
        5 * 60_000
    }
}

/// First `max` characters of `text`, cut at a word and marked with an ellipsis when shortened.
pub(crate) fn opening_words(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > max / 2 => &cut[..i],
        _ => cut.as_str(),
    };
    format!("{}…", cut.trim_end())
}

/// The outline form of `get_meeting`: who spoke when and how much, without the text.
pub(crate) fn meeting_outline(
    loaded: &LoadedMeeting,
    groups: &mt_core::groups::GroupsFile,
) -> McpOutline {
    let stats = loaded.stats();
    let last_end = loaded.lines.iter().map(|l| l.end_ms()).max().unwrap_or(0);
    let bucket = outline_bucket_ms(loaded.meeting.duration_ms.max(last_end));
    let mut sections: Vec<OutlineSection> = Vec::new();
    let mut talk: Vec<HashMap<String, u64>> = Vec::new();
    for l in &loaded.lines {
        let start = (l.offset_ms / bucket) * bucket;
        if sections.last().is_none_or(|s| s.from_ms != start) {
            sections.push(OutlineSection {
                from_ms: start,
                to_ms: start + bucket,
                span: format!("{}–{}", format_mm_ss(start), format_mm_ss(start + bucket)),
                speakers: Vec::new(),
                segments: 0,
                chars: 0,
                opening_words: opening_words(&l.text, 80),
            });
            talk.push(HashMap::new());
        }
        if let (Some(s), Some(t)) = (sections.last_mut(), talk.last_mut()) {
            s.segments += 1;
            s.chars += u64::try_from(l.text.chars().count()).unwrap_or(u64::MAX);
            *t.entry(loaded.speakers.display_name(&l.speaker_key))
                .or_default() += l.duration_ms.max(1);
        }
    }
    for (s, t) in sections.iter_mut().zip(talk) {
        let mut names: Vec<(String, u64)> = t.into_iter().collect();
        names.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        s.speakers = names.into_iter().map(|(n, _)| n).collect();
    }
    McpOutline {
        summary: loaded_summary(loaded, groups),
        speakers: loaded.speakers.to_ipc(&stats),
        segment_count: u64::try_from(loaded.lines.len()).unwrap_or(u64::MAX),
        char_count: loaded
            .lines
            .iter()
            .map(|l| u64::try_from(l.text.chars().count()).unwrap_or(0))
            .sum(),
        word_count: loaded
            .lines
            .iter()
            .map(|l| u64::try_from(l.text.split_whitespace().count()).unwrap_or(0))
            .sum(),
        frames: loaded
            .frames
            .frames
            .iter()
            .enumerate()
            .map(|(i, f)| OutlineFrame {
                index: u32::try_from(i).unwrap_or(u32::MAX),
                offset_ms: f.offset_ms,
                mm_ss: format_mm_ss(f.offset_ms),
                window_title: f.window_title.clone(),
            })
            .collect(),
        sections,
    }
}

/// `line` as a context line.
pub(crate) fn context_line(loaded: &LoadedMeeting, line: &TranscriptLine) -> ContextLine {
    ContextLine {
        offset_ms: line.offset_ms,
        mm_ss: format_mm_ss(line.offset_ms),
        speaker: loaded.speakers.display_name(&line.speaker_key),
        text: line.text.clone(),
    }
}

/// Up to `n` lines before and after `loaded.lines[i]`.
pub(crate) fn context_around(
    loaded: &LoadedMeeting,
    i: usize,
    n: usize,
) -> (Vec<ContextLine>, Vec<ContextLine>) {
    let before = loaded.lines[i.saturating_sub(n)..i]
        .iter()
        .map(|l| context_line(loaded, l))
        .collect();
    let after = loaded
        .lines
        .iter()
        .skip(i + 1)
        .take(n)
        .map(|l| context_line(loaded, l))
        .collect();
    (before, after)
}

/// Fills `context_before`/`context_after` of the spoken hits of one page.
fn attach_context(catalog: &Catalog, hits: &mut [McpSearchHit], n: usize) {
    let mut cache: HashMap<MeetingId, Option<LoadedMeeting>> = HashMap::new();
    for hit in hits.iter_mut().filter(|h| h.kind == SearchHitKind::Segment) {
        let loaded = cache
            .entry(hit.meeting_id.clone())
            .or_insert_with(|| catalog.load(hit.meeting_id.as_str()).ok());
        let Some(loaded) = loaded else {
            continue;
        };
        if let Some(i) = loaded
            .lines
            .iter()
            .position(|l| l.offset_ms == hit.offset_ms)
        {
            (hit.context_before, hit.context_after) = context_around(loaded, i, n);
        }
    }
}

/// Caption of `get_frame`: `frame <n> of <id> at mm:ss — <window_title>`.
pub(crate) fn frame_caption(id: &MeetingId, n: u32, offset_ms: u64, title: Option<&str>) -> String {
    let base = format!("frame {n} of {id} at {}", format_mm_ss(offset_ms));
    match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => format!("{base} — {t}"),
        None => base,
    }
}

/// At most `max` indexes out of `0..len`, spread evenly and always including the first.
pub(crate) fn spread(len: usize, max: usize) -> Vec<usize> {
    if len <= max {
        return (0..len).collect();
    }
    (0..max).map(|i| i * len / max).collect()
}

/// A structured tool result: the JSON as text for the reader and as structured content for the client.
pub(crate) fn structured<T: Serialize>(value: &T) -> Result<CallToolResult, ErrorData> {
    let value = serde_json::to_value(value).map_err(|e| internal("serialising result", e))?;
    Ok(CallToolResult::structured(value))
}

impl MeetingsServer {
    /// `list_meetings`: one page, newest first, filtered by start time, title/participants and participant.
    pub async fn list_meetings(
        &self,
        p: ListMeetingsParams,
    ) -> Result<MeetingsPage, rmcp::ErrorData> {
        let (from, to) = parse_range(p.from.as_deref(), p.to.as_deref())?;
        let group = p.group.filter(|g| !g.trim().is_empty());
        let mut filter = ListFilter {
            from,
            to,
            query: p.query,
            limit: usize::MAX,
            group: None,
        };
        let participant = non_empty(p.participant.as_deref()).map(str::to_owned);
        let limit = effective_limit(p.limit, LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT);
        let cursor = p.cursor;
        let page = self
            .blocking(move |c| {
                if let Some(g) = group {
                    filter.group = Some(c.resolve_group(&g)?);
                }
                let mut all = c.list(&filter)?;
                if let Some(want) = &participant {
                    all.retain(|m| m.participants.iter().any(|n| name_matches(n, want)));
                }
                paginate(all, cursor.as_deref(), limit, "list_meetings", |m| {
                    m.id.as_str().to_owned()
                })
            })
            .await?;
        tracing::debug!(
            count = page.items.len(),
            total = page.total,
            "list_meetings"
        );
        Ok(MeetingsPage {
            items: page.items,
            next_cursor: page.next_cursor,
            total: page.total,
            timezone: local_timezone(),
        })
    }

    /// `list_groups`: the user's groups in their order, with meeting counts.
    pub async fn list_groups(&self) -> Result<McpGroupList, rmcp::ErrorData> {
        let (groups, ungrouped) = self.blocking(|c| c.list_groups()).await?;
        Ok(McpGroupList { groups, ungrouped })
    }

    /// `get_meeting`: markdown (default), json or outline, optionally restricted to `[from_ms, to_ms)` and one
    /// speaker, within the size budget. An unknown id is a tool error.
    pub async fn get_meeting(
        &self,
        p: GetMeetingParams,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        check_ms_range(p.from_ms, p.to_ms)?;
        let id = p.id.clone();
        let (loaded, groups) = match self.blocking(move |c| Ok((c.load(&id)?, c.groups()))).await {
            Ok(l) => l,
            Err(e) => return tool_error_or(e),
        };
        let format = p.format.unwrap_or_default();
        let speaker = non_empty(p.speaker.as_deref());
        tracing::debug!(meeting = %loaded.id, ?format, from_ms = p.from_ms, to_ms = p.to_ms, ?speaker, "get_meeting");
        if format == MeetingFormat::Outline {
            return structured(&meeting_outline(&loaded, &groups));
        }
        let selection = select_lines(
            &loaded,
            p.from_ms,
            p.to_ms,
            speaker,
            effective_max_chars(p.max_chars),
        );
        if let Some(want) = speaker
            && selection.matched == 0
        {
            let stats = loaded.stats();
            let names: Vec<String> = loaded
                .speakers
                .to_ipc(&stats)
                .iter()
                .map(|s| loaded.speakers.display_name(&s.key))
                .collect();
            return Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                "no lines by a speaker matching {want:?} in this window; speakers of this meeting: {}",
                names.join(", ")
            ))]));
        }
        match format {
            MeetingFormat::Json => structured(&selection_json(&loaded, &selection, &groups)),
            _ => Ok(CallToolResult::success(vec![ContentBlock::text(
                render_selection_markdown(&loaded, &selection, p.from_ms, p.to_ms, speaker),
            )])),
        }
    }

    /// `search_transcripts`: one page of hits grouped by meeting, newest first.
    pub async fn search_transcripts(
        &self,
        p: SearchTranscriptsParams,
    ) -> Result<HitsPage, rmcp::ErrorData> {
        if p.query.trim().is_empty() {
            return Err(bad_param("query must not be empty"));
        }
        let (from, to) = parse_range(p.from.as_deref(), p.to.as_deref())?;
        let one = |v: Option<String>| {
            v.into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
        };
        let filter = SearchFilter {
            query: p.query,
            filters: mt_core::ipc::SearchFilters {
                speakers: one(p.speaker),
                apps: one(p.app),
                groups: one(p.group),
                kinds: p.kind.into_iter().collect(),
                ..Default::default()
            },
            by_relevance: p.sort != Some(SearchSort::Newest),
            semantic: p.mode != Some(SearchMode::Keyword),
            limit: SEARCH_SCAN_CAP,
            range: ListFilter {
                from,
                to,
                query: None,
                limit: usize::MAX,
                group: None,
            },
        };
        let limit = effective_limit(p.limit, SEARCH_DEFAULT_LIMIT, SEARCH_MAX_LIMIT);
        let meeting = non_empty(p.meeting_id.as_deref()).map(str::to_owned);
        let context = usize::try_from(p.context_lines.unwrap_or(0).min(MAX_CONTEXT_LINES))
            .unwrap_or_default();
        let cursor = p.cursor;
        let page = self
            .blocking(move |c| {
                let only = meeting
                    .as_deref()
                    .map(|id| c.meeting_dir(id).map(|(id, _)| id))
                    .transpose()?;
                let mut all = c.search(&filter)?;
                if let Some(id) = &only {
                    all.retain(|h| &h.meeting_id == id);
                }
                for h in &mut all {
                    h.mm_ss = format_mm_ss(h.offset_ms);
                }
                let mut page =
                    paginate(all, cursor.as_deref(), limit, "search_transcripts", |h| {
                        format!("{}|{:?}|{}", h.meeting_id, h.kind, h.offset_ms)
                    })?;
                if context > 0 {
                    attach_context(c, &mut page.items, context);
                }
                Ok(page)
            })
            .await?;
        tracing::debug!(
            hits = page.items.len(),
            total = page.total,
            "search_transcripts"
        );
        Ok(HitsPage {
            items: page.items,
            next_cursor: page.next_cursor,
            total: page.total,
        })
    }

    /// `get_frames`: one page of the meeting's snapshots in `[from_ms, to_ms)`, with preview images on request.
    pub async fn get_frames(&self, p: GetFramesParams) -> Result<CallToolResult, rmcp::ErrorData> {
        let (page, images) = match self.get_frames_page(p).await {
            Ok(v) => v,
            Err(e) => return tool_error_or(e),
        };
        let mut result = structured(&page)?;
        result.content.extend(images);
        Ok(result)
    }

    /// The data of `get_frames` and the preview image blocks (captions and JPEGs) that go with it.
    pub async fn get_frames_page(
        &self,
        p: GetFramesParams,
    ) -> Result<(FramesPage, Vec<ContentBlock>), rmcp::ErrorData> {
        check_ms_range(p.from_ms, p.to_ms)?;
        let id = p.id.clone();
        let limit = effective_limit(p.limit, FRAMES_DEFAULT_LIMIT, FRAMES_MAX_LIMIT);
        let previews = p.previews.unwrap_or(false);
        let (from_ms, to_ms, cursor) = (p.from_ms, p.to_ms, p.cursor);
        let out = self
            .blocking(move |c| {
                let (mid, dir, frames) = c.frames(&id)?;
                let frames_dir = dir.join(mt_core::store::layout::FRAMES_DIR);
                let all: Vec<McpFrame> = frames
                    .frames
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| {
                        from_ms.is_none_or(|from| f.offset_ms >= from)
                            && to_ms.is_none_or(|to| f.offset_ms < to)
                    })
                    .map(|(i, f)| McpFrame {
                        index: u32::try_from(i).unwrap_or(u32::MAX),
                        offset_ms: f.offset_ms,
                        mm_ss: format_mm_ss(f.offset_ms),
                        window_title: f.window_title.clone(),
                        width: f.width,
                        height: f.height,
                        file: frames_dir.join(&f.file).into_string(),
                        text: f.ocr_text.as_deref().and_then(text_preview),
                        text_words: f.ocr_words,
                    })
                    .collect();
                let page = paginate(all, cursor.as_deref(), limit, "get_frames", |f| {
                    f.index.to_string()
                })?;
                let mut blocks = Vec::new();
                let mut preview_indexes = Vec::new();
                if previews {
                    for i in spread(page.items.len(), MAX_PREVIEWS) {
                        let f = &page.items[i];
                        let (_, entry, bytes, _) = c.frame_jpeg(mid.as_str(), f.index)?;
                        let Some(small) = images::preview_jpeg(&bytes) else {
                            tracing::warn!(meeting = %mid, frame = f.index, "cannot make a preview; skipping");
                            continue;
                        };
                        blocks.push(ContentBlock::text(frame_caption(
                            &mid,
                            f.index,
                            entry.offset_ms,
                            entry.window_title.as_deref(),
                        )));
                        blocks.push(ContentBlock::image(
                            base64::engine::general_purpose::STANDARD.encode(&small),
                            JPEG_MIME,
                        ));
                        preview_indexes.push(f.index);
                    }
                }
                Ok((
                    FramesPage {
                        items: page.items,
                        next_cursor: page.next_cursor,
                        total: page.total,
                        preview_indexes,
                    },
                    blocks,
                ))
            })
            .await?;
        tracing::debug!(meeting = %p.id, count = out.0.items.len(), previews = out.0.preview_indexes.len(), "get_frames");
        Ok(out)
    }

    /// `get_screen_text`: the text read off the meeting's snapshots in `[from_ms, to_ms)`, as markdown.
    pub async fn get_screen_text(
        &self,
        p: GetScreenTextParams,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        check_ms_range(p.from_ms, p.to_ms)?;
        let id = p.id.clone();
        let (mid, _, frames) = match self.blocking(move |c| c.frames(&id)).await {
            Ok(v) => v,
            Err(e) => return tool_error_or(e),
        };
        let md = render_screen_text(&mid, &frames, p.from_ms, p.to_ms);
        tracing::debug!(meeting = %mid, bytes = md.len(), "get_screen_text");
        Ok(CallToolResult::success(vec![ContentBlock::text(md)]))
    }

    /// `[text "frame <n> of <id> at mm:ss — <window_title>", image/jpeg base64, text on the frame (when read)]`.
    pub async fn get_frame(&self, p: GetFrameParams) -> Result<CallToolResult, rmcp::ErrorData> {
        let id = p.id.clone();
        let n = p.frame;
        let size = p.size.unwrap_or_default();
        let loaded = self
            .blocking(move |c| {
                let (mid, entry, bytes, _) = c.frame_jpeg(&id, n)?;
                let bytes = match size {
                    FrameSize::Full => bytes,
                    FrameSize::Preview => images::preview_jpeg(&bytes).unwrap_or(bytes),
                };
                Ok((mid, entry, bytes))
            })
            .await;
        let (mid, entry, bytes) = match loaded {
            Ok(v) => v,
            Err(e) => return tool_error_or(e),
        };
        tracing::debug!(meeting = %mid, frame = n, ?size, bytes = bytes.len(), "get_frame");
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let mut blocks = vec![
            ContentBlock::text(frame_caption(
                &mid,
                n,
                entry.offset_ms,
                entry.window_title.as_deref(),
            )),
            ContentBlock::image(data, JPEG_MIME),
        ];
        if let Some(text) = entry
            .ocr_text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            blocks.push(ContentBlock::text(format!(
                "Text read off this snapshot (OCR):\n{text}"
            )));
        }
        Ok(CallToolResult::success(blocks))
    }

    /// `[text "audio of <id> from mm:ss to mm:ss (<stream>)", audio/wav base64]`.
    pub async fn get_audio_clip(
        &self,
        p: GetAudioClipParams,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        if p.to_ms <= p.from_ms {
            return tool_error_or(ErrorData::invalid_params(
                format!("to_ms ({}) must be after from_ms ({})", p.to_ms, p.from_ms),
                None,
            ));
        }
        if p.to_ms - p.from_ms > MAX_CLIP_MS {
            return tool_error_or(ErrorData::invalid_params(
                format!(
                    "clip is {} ms long; the limit is {MAX_CLIP_MS} ms. Ask for a shorter window, e.g. from_ms={} to_ms={}",
                    p.to_ms - p.from_ms,
                    p.from_ms,
                    p.from_ms + MAX_CLIP_MS
                ),
                None,
            ));
        }
        let stream = p.stream.unwrap_or_default();
        let id = p.id.clone();
        let (from_ms, to_ms) = (p.from_ms, p.to_ms);
        let clip = self
            .blocking(move |c| c.audio_clip(&id, from_ms, to_ms, stream))
            .await;
        let (mid, samples) = match clip {
            Ok(v) => v,
            Err(e) => return tool_error_or(e),
        };
        let got_ms = samples.len() as u64 * 1000 / u64::from(mt_core::audio::SAMPLE_RATE);
        tracing::debug!(meeting = %mid, from_ms, to_ms, got_ms, "get_audio_clip");
        let which = match stream {
            ClipStream::Both => "call and microphone",
            ClipStream::System => "call only",
            ClipStream::Mic => "microphone only",
        };
        let caption = format!(
            "audio of {mid} from {} to {} ({which})",
            format_mm_ss(from_ms),
            format_mm_ss(from_ms + got_ms)
        );
        let data = base64::engine::general_purpose::STANDARD.encode(wav_bytes(&samples));
        Ok(CallToolResult::success(vec![
            ContentBlock::text(caption),
            ContentBlock::audio(data, WAV_MIME),
        ]))
    }
}

/// True for errors the caller caused (unknown meeting, bad parameter): they become tool errors.
pub(crate) fn is_caller_error(e: &ErrorData) -> bool {
    e.code == rmcp::model::ErrorCode::INVALID_PARAMS
        || e.code == rmcp::model::ErrorCode::RESOURCE_NOT_FOUND
}

/// A caller error as `CallToolResult::error(message)`; anything else stays a protocol error.
pub(crate) fn tool_error_or(e: ErrorData) -> Result<CallToolResult, ErrorData> {
    if is_caller_error(&e) {
        Ok(CallToolResult::error(vec![ContentBlock::text(
            e.message.to_string(),
        )]))
    } else {
        Err(e)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use camino::{Utf8Path, Utf8PathBuf};
    use mt_core::fixture_builder::{FIXTURE_ID, FIXTURE_TITLE, build_fixture_root};
    use mt_core::store::meeting_json::MeetingJson;

    pub(crate) fn fixture() -> (tempfile::TempDir, Utf8PathBuf, MeetingsServer) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = Utf8Path::from_path(dir.path()).expect("utf8").to_owned();
        build_fixture_root(&root).expect("fixture root");
        let server = MeetingsServer::open(root.clone()).expect("open");
        (dir, root, server)
    }

    pub(crate) fn text_of(r: &CallToolResult) -> String {
        r.content
            .iter()
            .filter_map(|c| c.as_text().map(|t| t.text.clone()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Adds a second, unindexed meeting folder (as if recorded after the last index update).
    pub(crate) fn add_folder_meeting(root: &Utf8Path, id: &str, title: &str, started: &str) {
        let id = MeetingId::parse(id).expect("id");
        let started = DateTime::parse_from_rfc3339(started)
            .expect("ts")
            .with_timezone(&Utc);
        let mut m = MeetingJson::new(
            id.clone(),
            App::Manual,
            started,
            None,
            mt_core::ipc::EngineKind::Orukeet,
        );
        m.title = Some(title.to_owned());
        m.participants = vec!["Ada Lovelace".to_owned(), "Me".to_owned()];
        let dir = root.join("meetings").join(id.as_str());
        std::fs::create_dir_all(&dir).expect("mkdir");
        m.write(&dir).expect("write");
        std::fs::write(
            dir.join("transcript.jsonl"),
            r#"{"id":"m-000000","offset_ms":1000,"duration_ms":2000,"source":"mic","speaker_key":"me","speaker":"Me","speaker_source":"mic","text":"The analytical engine launch is on track.","words":[],"engine":"orukeet/online_ws","truncated":false}
"#,
        )
        .expect("jsonl");
    }

    #[test]
    fn bounds_parse_dates_and_instants() {
        let t = parse_bound_in("from", "2026-10-31T14:00:00Z", false, &Utc).expect("rfc3339");
        assert_eq!(t.to_rfc3339(), "2026-10-31T14:00:00+00:00");
        let t = parse_bound_in("from", "2026-10-31T16:00:00+02:00", false, &Utc).expect("offset");
        assert_eq!(t.to_rfc3339(), "2026-10-31T14:00:00+00:00");
        let t = parse_bound_in("from", "2026-10-31", false, &Utc).expect("date");
        assert_eq!(t.to_rfc3339(), "2026-10-31T00:00:00+00:00");
        let t = parse_bound_in("to", "2026-10-31", true, &Utc).expect("date upper");
        assert_eq!(t.to_rfc3339(), "2026-11-01T00:00:00+00:00");
        let t = parse_bound_in("from", "2026-10-31T14:00", false, &Utc).expect("naive");
        assert_eq!(t.to_rfc3339(), "2026-10-31T14:00:00+00:00");
        let e = parse_bound_in("from", "last tuesday", false, &Utc).expect_err("bad");
        assert!(is_caller_error(&e));
        assert!(parse_range(Some("2026-11-01"), Some("2026-10-01")).is_err());
    }

    #[test]
    fn limits_default_and_clamp() {
        assert_eq!(effective_limit(None, 50, 500), 50);
        assert_eq!(effective_limit(Some(0), 50, 500), 50);
        assert_eq!(effective_limit(Some(7), 50, 500), 7);
        assert_eq!(effective_limit(Some(9_999), 50, 500), 500);
    }

    #[test]
    fn frame_links_are_rewritten_to_resource_uris() {
        let id = MeetingId::parse(FIXTURE_ID).expect("id");
        let mut map = HashMap::new();
        map.insert("frame-000061230.jpg", 1usize);
        let md = "a\n![01:01](frames/frame-000061230.jpg)\n![x](frames/unknown.jpg) [t](frames/";
        let out = rewrite_frame_links(md, &id, &map);
        assert_eq!(
            out,
            format!(
                "a\n![01:01](meeting://{FIXTURE_ID}/frames/1.jpg)\n![x](frames/unknown.jpg) [t](frames/"
            )
        );
    }

    #[tokio::test]
    async fn groups_are_listed_and_filter_meetings() {
        use mt_core::groups::{Condition, GroupRules, GroupSource, GroupsFile, MatchMode};
        let (_d, root, server) = fixture();
        // No groups.json: nothing to list, every meeting ungrouped, and a group filter explains itself.
        let empty = server.list_groups().await.expect("groups");
        assert!(empty.groups.is_empty());
        assert_eq!(empty.ungrouped, 1);
        let by = |group: &str| ListMeetingsParams {
            group: Some(group.to_owned()),
            ..Default::default()
        };
        let err = server
            .list_meetings(by("Standups"))
            .await
            .expect_err("no groups");
        assert!(is_caller_error(&err), "{err:?}");

        add_folder_meeting(
            &root,
            "2026-11-01T09-00-00Z-abcdef",
            "Engine review",
            "2026-11-01T09:00:00Z",
        );
        let mut file = GroupsFile::default();
        let rules = GroupRules {
            match_mode: MatchMode::Any,
            conditions: vec![Condition::TitleContains {
                text: "review".into(),
            }],
        };
        let reviews = file
            .create("Reviews", None, None, rules, Utc::now())
            .expect("group");
        file.create("Empty", None, None, GroupRules::default(), Utc::now())
            .expect("group");
        std::fs::write(
            root.join(mt_core::groups::GROUPS_FILE),
            serde_json::to_vec(&file).expect("json"),
        )
        .expect("groups.json");
        // Membership lives in meeting.json; this folder is not in the index, so it is read from the folder.
        let dir = root.join("meetings").join("2026-11-01T09-00-00Z-abcdef");
        let mut m = MeetingJson::read(&dir).expect("read");
        m.group_id = Some(reviews.id.clone());
        m.group_source = GroupSource::Rule;
        m.write(&dir).expect("write");

        let list = server.list_groups().await.expect("groups");
        let seen: Vec<(&str, u64)> = list
            .groups
            .iter()
            .map(|g| (g.name.as_str(), g.meeting_count))
            .collect();
        assert_eq!(seen, vec![("Reviews", 1), ("Empty", 0)]);
        assert_eq!(
            list.groups[0].rules.as_deref(),
            Some("title contains \"review\"")
        );
        assert_eq!(list.groups[1].rules, None);
        assert_eq!(list.ungrouped, 1);

        let all = server
            .list_meetings(ListMeetingsParams::default())
            .await
            .expect("list")
            .items;
        assert_eq!(all[0].group.as_deref(), Some("Reviews"));
        assert_eq!(all[1].group, None);
        for name in ["reviews", " REVIEWS ", reviews.id.as_str()] {
            let hits = server
                .list_meetings(by(name))
                .await
                .expect("by group")
                .items;
            assert_eq!(hits.len(), 1, "{name}");
            assert_eq!(hits[0].title.as_deref(), Some("Engine review"));
        }
        assert!(
            server
                .list_meetings(by("Empty"))
                .await
                .expect("empty")
                .items
                .is_empty()
        );
        let none = server
            .list_meetings(by("none"))
            .await
            .expect("ungrouped")
            .items;
        assert_eq!(none.len(), 1);
        assert_eq!(none[0].id.as_str(), FIXTURE_ID);
        let err = server
            .list_meetings(by("Nope"))
            .await
            .expect_err("unknown group");
        assert!(
            err.message.contains("Reviews"),
            "the error names the groups: {}",
            err.message
        );

        // A meeting whose group was deleted reads as ungrouped.
        file.delete(&reviews.id);
        std::fs::write(
            root.join(mt_core::groups::GROUPS_FILE),
            serde_json::to_vec(&file).expect("json"),
        )
        .expect("groups.json");
        let list = server.list_groups().await.expect("groups");
        assert_eq!(list.ungrouped, 2);
        let all = server
            .list_meetings(ListMeetingsParams::default())
            .await
            .expect("list")
            .items;
        assert!(all.iter().all(|m| m.group.is_none()));
    }

    #[tokio::test]
    async fn list_meetings_filters() {
        let (_d, root, server) = fixture();
        let all = server
            .list_meetings(ListMeetingsParams::default())
            .await
            .expect("list")
            .items;
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id.as_str(), FIXTURE_ID);
        assert_eq!(all[0].title.as_deref(), Some(FIXTURE_TITLE));
        assert_eq!(all[0].frame_count, 5);
        assert_eq!(all[0].app, App::Teams);

        // A folder the index has not seen yet is listed from meeting.json, newest first.
        add_folder_meeting(
            &root,
            "2026-11-01T09-00-00Z-abcdef",
            "Engine review",
            "2026-11-01T09:00:00Z",
        );
        let all = server
            .list_meetings(ListMeetingsParams::default())
            .await
            .expect("list")
            .items;
        let ids: Vec<&str> = all.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["2026-11-01T09-00-00Z-abcdef", FIXTURE_ID]);

        let q = |query: &str| ListMeetingsParams {
            query: Some(query.to_owned()),
            ..Default::default()
        };
        let hits = server
            .list_meetings(q("priya q4"))
            .await
            .expect("fts")
            .items;
        assert_eq!(
            hits.len(),
            1,
            "title+participant prefix match via meetings_fts"
        );
        assert_eq!(hits[0].id.as_str(), FIXTURE_ID);
        let hits = server
            .list_meetings(q("ada"))
            .await
            .expect("folder match")
            .items;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title.as_deref(), Some("Engine review"));
        assert!(
            server
                .list_meetings(q("nobody"))
                .await
                .expect("none")
                .items
                .is_empty()
        );
        assert!(
            server
                .list_meetings(q("--"))
                .await
                .expect("punct")
                .items
                .is_empty()
        );

        let range = ListMeetingsParams {
            from: Some("2026-10-31".into()),
            to: Some("2026-10-31".into()),
            ..Default::default()
        };
        let hits = server.list_meetings(range).await.expect("range").items;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id.as_str(), FIXTURE_ID);
        let after = ListMeetingsParams {
            from: Some("2026-10-31T14:02:12Z".into()),
            ..Default::default()
        };
        let hits = server.list_meetings(after).await.expect("after").items;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id.as_str(), "2026-11-01T09-00-00Z-abcdef");

        let limited = ListMeetingsParams {
            limit: Some(1),
            ..Default::default()
        };
        assert_eq!(
            server
                .list_meetings(limited)
                .await
                .expect("limit")
                .items
                .len(),
            1
        );

        let bad = ListMeetingsParams {
            from: Some("yesterday".into()),
            ..Default::default()
        };
        let e = server.list_meetings(bad).await.expect_err("bad date");
        assert!(is_caller_error(&e));
    }

    #[tokio::test]
    async fn reads_while_the_app_holds_the_index_open() {
        let (_d, root, server) = fixture();
        // The app's read-write WAL connection stays open while the MCP server reads.
        let mut app = mt_core::index::Index::open_rw(&root.join("meetings.sqlite")).expect("rw");
        assert_eq!(
            server
                .list_meetings(ListMeetingsParams::default())
                .await
                .expect("list")
                .items
                .len(),
            1
        );

        let new_id = "2026-11-01T09-00-00Z-abcdef";
        add_folder_meeting(&root, new_id, "Engine review", "2026-11-01T09:00:00Z");
        app.index_folder(&root.join("meetings").join(new_id))
            .expect("index new folder");
        let hits = server
            .search_transcripts(SearchTranscriptsParams {
                speaker: None,
                app: None,
                group: None,
                kind: None,
                sort: Some(SearchSort::Newest),
                mode: None,
                query: "analytical".into(),
                limit: None,
                from: None,
                to: None,
                ..Default::default()
            })
            .await
            .expect("search")
            .items;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].meeting_id.as_str(), new_id);
        assert!(
            hits[0].snippet.contains("**analytical**"),
            "{}",
            hits[0].snippet
        );

        // A meeting the app deleted from disk disappears even while its index row lingers.
        std::fs::remove_dir_all(root.join("meetings").join(new_id)).expect("rm");
        let all = server
            .list_meetings(ListMeetingsParams::default())
            .await
            .expect("list")
            .items;
        assert_eq!(all.len(), 1);
        drop(app);
    }

    #[tokio::test]
    async fn list_meetings_without_index_scans_folders() {
        let (_d, root, _) = fixture();
        std::fs::remove_file(root.join("meetings.sqlite")).expect("rm db");
        let server = MeetingsServer::open(root.clone()).expect("open without db");
        let all = server
            .list_meetings(ListMeetingsParams::default())
            .await
            .expect("list")
            .items;
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].title.as_deref(), Some(FIXTURE_TITLE));
        let hits = server
            .list_meetings(ListMeetingsParams {
                query: Some("tom".into()),
                ..Default::default()
            })
            .await
            .expect("query")
            .items;
        assert_eq!(hits.len(), 1);
    }

    #[tokio::test]
    async fn get_meeting_markdown_full_and_slice() {
        let (_d, _root, server) = fixture();
        let full = server
            .get_meeting(GetMeetingParams {
                id: FIXTURE_ID.into(),
                from_ms: None,
                to_ms: None,
                format: None,
                ..Default::default()
            })
            .await
            .expect("full");
        assert_ne!(full.is_error, Some(true));
        let md = text_of(&full);
        assert!(md.starts_with(&format!("# {FIXTURE_TITLE}\n")), "{md}");
        assert!(md.contains("**Participants:** Priya Natarajan, Tom Reilly"));
        assert!(md.contains("Thanks. First item is the launch date."));
        assert!(
            md.contains(&format!("](meeting://{FIXTURE_ID}/frames/0.jpg)")),
            "{md}"
        );
        assert!(!md.contains("](frames/"), "every frame link is rewritten");
        assert!(!md.contains("**Excerpt:**"));

        let slice = server
            .get_meeting(GetMeetingParams {
                id: FIXTURE_ID.into(),
                from_ms: Some(60_000),
                to_ms: Some(120_000),
                format: Some(MeetingFormat::Markdown),
                ..Default::default()
            })
            .await
            .expect("slice");
        let md = text_of(&slice);
        assert!(md.contains("**Excerpt:** 01:00 – 02:00"), "{md}");
        assert!(md.contains("This slide has the dependency chart."));
        assert!(!md.contains("Morning everyone"), "before the window");
        assert!(!md.contains("rollout plan"), "after the window");
        assert!(md.len() < text_of(&full).len());
    }

    #[tokio::test]
    async fn get_meeting_json_matches_slice() {
        let (_d, _root, server) = fixture();
        let r = server
            .get_meeting(GetMeetingParams {
                id: FIXTURE_ID.into(),
                from_ms: Some(60_000),
                to_ms: Some(120_000),
                format: Some(MeetingFormat::Json),
                ..Default::default()
            })
            .await
            .expect("json");
        let value = r.structured_content.clone().expect("structured");
        let m: McpMeeting = serde_json::from_value(value).expect("McpMeeting");
        assert_eq!(m.summary.id.as_str(), FIXTURE_ID);
        assert!(!m.segments.is_empty());
        assert!(
            m.segments
                .iter()
                .all(|s| s.offset_ms + s.duration_ms > 60_000 && s.offset_ms < 120_000)
        );
        assert!(
            m.segments
                .windows(2)
                .all(|w| w[0].offset_ms <= w[1].offset_ms)
        );
        assert!(
            m.speakers
                .iter()
                .any(|s| s.name.as_deref() == Some("Priya Natarajan"))
        );
        assert!(m.segments.iter().any(|s| s.speaker == "Priya Natarajan"));

        let full = server
            .get_meeting(GetMeetingParams {
                id: FIXTURE_ID.into(),
                from_ms: None,
                to_ms: None,
                format: Some(MeetingFormat::Json),
                ..Default::default()
            })
            .await
            .expect("json full");
        let all: McpMeeting =
            serde_json::from_value(full.structured_content.expect("sc")).expect("de");
        assert!(all.segments.len() > m.segments.len());
    }

    #[tokio::test]
    async fn unknown_or_bad_ids_are_tool_errors() {
        let (_d, _root, server) = fixture();
        for id in ["2020-01-01T00-00-00Z-zzzzzz", "../etc", "", "test"] {
            let r = server
                .get_meeting(GetMeetingParams {
                    id: id.into(),
                    from_ms: None,
                    to_ms: None,
                    format: None,
                    ..Default::default()
                })
                .await
                .expect("tool error, not protocol error");
            assert_eq!(r.is_error, Some(true), "{id}");
            assert!(
                text_of(&r).contains("no such meeting"),
                "{id}: {}",
                text_of(&r)
            );
            let r = server
                .get_frame(GetFrameParams {
                    id: id.into(),
                    frame: 0,
                    ..Default::default()
                })
                .await
                .expect("tool error");
            assert_eq!(r.is_error, Some(true));
            let e = server
                .get_frames_page(GetFramesParams {
                    id: id.into(),
                    from_ms: None,
                    to_ms: None,
                    ..Default::default()
                })
                .await
                .expect_err("not found");
            assert!(is_caller_error(&e));
        }
        let e = server
            .get_meeting(GetMeetingParams {
                id: FIXTURE_ID.into(),
                from_ms: Some(10),
                to_ms: Some(5),
                format: None,
                ..Default::default()
            })
            .await
            .expect_err("bad range");
        assert!(is_caller_error(&e));
    }

    #[tokio::test]
    async fn search_transcripts_filters() {
        let (_d, _root, server) = fixture();
        let p = |q: &str| SearchTranscriptsParams {
            speaker: None,
            app: None,
            group: None,
            kind: None,
            sort: None,
            mode: None,
            query: q.into(),
            limit: Some(100),
            from: None,
            to: None,
            meeting_id: None,
            context_lines: None,
            cursor: None,
        };
        // Parameter and inline filter agree: only what Priya said.
        let mut by_param = p("the");
        by_param.speaker = Some("priya".into());
        by_param.kind = Some(SearchHitKind::Segment);
        let a = server
            .search_transcripts(by_param)
            .await
            .expect("param")
            .items;
        let b = server
            .search_transcripts(p("the speaker:priya in:transcript"))
            .await
            .expect("inline")
            .items;
        assert!(!a.is_empty());
        assert_eq!(a, b);
        assert!(
            a.iter()
                .all(|h| h.speaker == "Priya Natarajan" && h.kind == SearchHitKind::Segment)
        );
        assert!(a.iter().all(|h| h.matched == SearchMatch::Keyword));
        // Filters that match no meeting.
        assert!(
            server
                .search_transcripts(p("the app:manual"))
                .await
                .expect("app")
                .items
                .is_empty()
        );
        assert!(
            server
                .search_transcripts(p("the before:2020-01-01"))
                .await
                .expect("date")
                .items
                .is_empty()
        );
        // Phrase and exclusion.
        assert!(
            server
                .search_transcripts(p("\"zzz qqq\""))
                .await
                .expect("phrase")
                .items
                .is_empty()
        );
        let all = server
            .search_transcripts(p("legal"))
            .await
            .expect("all")
            .items
            .len();
        let fewer = server
            .search_transcripts(p("legal -follow"))
            .await
            .expect("neg")
            .items
            .len();
        assert!(fewer < all, "{fewer} < {all}");
    }

    #[tokio::test]
    async fn search_transcripts_snippets() {
        let (_d, root, server) = fixture();
        let p = |q: &str| SearchTranscriptsParams {
            speaker: None,
            app: None,
            group: None,
            kind: None,
            sort: Some(SearchSort::Newest),
            mode: None,
            query: q.into(),
            limit: None,
            from: None,
            to: None,
            ..Default::default()
        };
        let hits = server
            .search_transcripts(p("legal follow"))
            .await
            .expect("search")
            .items;
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| h.meeting_id.as_str() == FIXTURE_ID));
        let seg = hits
            .iter()
            .find(|h| h.kind == SearchHitKind::Segment)
            .expect("segment hit");
        assert!(
            seg.snippet.contains("**legal**") || seg.snippet.contains("**Legal**"),
            "{}",
            seg.snippet
        );
        assert!(!seg.snippet.contains("<b>"));
        assert!(!seg.speaker.is_empty());
        assert_eq!(seg.title.as_deref(), Some(FIXTURE_TITLE));

        // Escaped characters come back as plain text.
        let hits = server
            .search_transcripts(p("latency"))
            .await
            .expect("latency")
            .items;
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0].snippet.contains("<300 ms & no errors"),
            "{}",
            hits[0].snippet
        );

        // Title and frame hits.
        let hits = server
            .search_transcripts(p("planning"))
            .await
            .expect("title")
            .items;
        assert!(
            hits.iter()
                .any(|h| h.kind == SearchHitKind::Title && h.offset_ms == 0)
        );
        assert!(hits.iter().any(|h| h.kind == SearchHitKind::Frame));

        let limited = SearchTranscriptsParams {
            speaker: None,
            app: None,
            group: None,
            kind: None,
            sort: Some(SearchSort::Newest),
            mode: None,
            limit: Some(2),
            ..p("launch")
        };
        assert_eq!(
            server
                .search_transcripts(limited)
                .await
                .expect("limit")
                .items
                .len(),
            2
        );

        let out_of_range = SearchTranscriptsParams {
            speaker: None,
            app: None,
            group: None,
            kind: None,
            sort: Some(SearchSort::Newest),
            mode: None,
            from: Some("2027-01-01".into()),
            ..p("launch")
        };
        assert!(
            server
                .search_transcripts(out_of_range)
                .await
                .expect("range")
                .items
                .is_empty()
        );

        // An unindexed meeting is searched by scanning its folder, and the newer meeting comes first.
        add_folder_meeting(
            &root,
            "2026-11-01T09-00-00Z-abcdef",
            "Engine review",
            "2026-11-01T09:00:00Z",
        );
        let hits = server
            .search_transcripts(p("launch"))
            .await
            .expect("mixed")
            .items;
        assert_eq!(hits[0].meeting_id.as_str(), "2026-11-01T09-00-00Z-abcdef");
        assert_eq!(
            hits[0].snippet,
            "The analytical engine **launch** is on track."
        );
        assert_eq!(hits[0].speaker, "Me");
        assert!(hits.iter().any(|h| h.meeting_id.as_str() == FIXTURE_ID));

        let e = server
            .search_transcripts(p("   "))
            .await
            .expect_err("empty");
        assert!(is_caller_error(&e));
    }

    #[tokio::test]
    async fn search_without_index_scans_folders() {
        let (_d, root, _) = fixture();
        std::fs::remove_file(root.join("meetings.sqlite")).expect("rm db");
        let server = MeetingsServer::open(root).expect("open");
        let hits = server
            .search_transcripts(SearchTranscriptsParams {
                speaker: None,
                app: None,
                group: None,
                kind: None,
                sort: Some(SearchSort::Newest),
                mode: None,
                query: "vendor contract".into(),
                limit: None,
                from: None,
                to: None,
                ..Default::default()
            })
            .await
            .expect("search")
            .items;
        assert!(hits.len() >= 2, "{hits:?}");
        assert!(hits.iter().all(|h| h.snippet.contains("**")));
        assert!(hits.windows(2).all(|w| w[0].offset_ms <= w[1].offset_ms));
    }

    /// Puts 10 s of audio in the fixture meeting: a tone on the call from 2 s to 3 s, a quieter one on the mic
    /// from 5 s to 6 s.
    fn add_audio(root: &Utf8Path) -> Utf8PathBuf {
        let (_, dir) = MeetingsServer::open(root.to_owned())
            .expect("open")
            .catalog_for_tests()
            .meeting_dir(FIXTURE_ID)
            .expect("dir");
        let audio = dir.join("audio");
        std::fs::create_dir_all(&audio).expect("mkdir");
        for (name, start, amp) in [
            ("system.wav", 2usize, 8000i16),
            ("mic.wav", 5usize, 4000i16),
        ] {
            let mut samples = vec![0i16; 160_000];
            for (i, s) in samples
                .iter_mut()
                .enumerate()
                .skip(start * 16_000)
                .take(16_000)
            {
                *s = if (i / 20) % 2 == 0 { amp } else { -amp };
            }
            let mut w = mt_core::audio::WavWriter16k::create(&audio.join(name)).expect("wav");
            w.write(&samples).expect("write");
            w.finalize().expect("finalize");
        }
        dir
    }

    fn clip_samples(r: &CallToolResult) -> Vec<i16> {
        let audio = r
            .content
            .iter()
            .find_map(|c| c.as_audio())
            .expect("audio block");
        assert_eq!(audio.mime_type, WAV_MIME);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&audio.data)
            .expect("base64");
        assert_eq!(&bytes[..4], b"RIFF");
        bytes[44..]
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect()
    }

    fn clip(from_ms: u64, to_ms: u64, stream: Option<ClipStream>) -> GetAudioClipParams {
        GetAudioClipParams {
            id: FIXTURE_ID.into(),
            from_ms,
            to_ms,
            stream,
        }
    }

    #[tokio::test]
    async fn get_audio_clip_returns_the_window_and_mixes_streams() {
        let (_d, root, server) = fixture();
        add_audio(&root);
        let peak = |s: &[i16]| s.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);

        let r = server
            .get_audio_clip(clip(2000, 3000, None))
            .await
            .expect("clip");
        assert_ne!(r.is_error, Some(true), "{}", text_of(&r));
        assert!(
            text_of(&r).contains("from 00:02 to 00:03"),
            "{}",
            text_of(&r)
        );
        let s = clip_samples(&r);
        assert_eq!(s.len(), 16_000);
        assert_eq!(peak(&s), 8000, "the call's tone");

        let both = clip_samples(
            &server
                .get_audio_clip(clip(5000, 6000, None))
                .await
                .expect("clip"),
        );
        assert_eq!(peak(&both), 4000, "the mic's tone is in the mix");
        let system = server
            .get_audio_clip(clip(5000, 6000, Some(ClipStream::System)))
            .await
            .expect("clip");
        assert_eq!(peak(&clip_samples(&system)), 0, "the call is silent there");
        let mic = server
            .get_audio_clip(clip(5000, 6000, Some(ClipStream::Mic)))
            .await
            .expect("clip");
        assert_eq!(peak(&clip_samples(&mic)), 4000);

        // A window running past the end returns what there is and says so in the caption.
        let tail = server
            .get_audio_clip(clip(9000, 30_000, None))
            .await
            .expect("clip");
        assert_eq!(clip_samples(&tail).len(), 16_000);
        assert!(
            text_of(&tail).contains("from 00:09 to 00:10"),
            "{}",
            text_of(&tail)
        );
    }

    #[tokio::test]
    async fn get_audio_clip_refuses_long_windows_and_explains_missing_audio() {
        let (_d, root, server) = fixture();
        let err = |r: CallToolResult| {
            assert_eq!(r.is_error, Some(true));
            text_of(&r)
        };
        // No audio folder at all.
        let none = err(server.get_audio_clip(clip(0, 1000, None)).await.expect("r"));
        assert!(none.contains("no audio"), "{none}");

        let dir = add_audio(&root);
        let long = err(server
            .get_audio_clip(clip(0, 60_001, None))
            .await
            .expect("r"));
        assert!(long.contains("limit is 60000 ms"), "{long}");
        let backwards = err(server
            .get_audio_clip(clip(500, 500, None))
            .await
            .expect("r"));
        assert!(backwards.contains("must be after"), "{backwards}");
        let past = err(server
            .get_audio_clip(clip(20_000, 21_000, None))
            .await
            .expect("r"));
        assert!(past.contains("past the end of the audio"), "{past}");
        let unknown = err(server
            .get_audio_clip(GetAudioClipParams {
                id: "nope".into(),
                ..clip(0, 1000, None)
            })
            .await
            .expect("r"));
        assert!(unknown.contains("nope"), "{unknown}");

        // Removed by the retention sweep: the message says when and why.
        mt_core::kept_audio::purge_meeting_audio(
            &dir,
            mt_core::kept_audio::PurgeReason::Retention,
            chrono::Utc::now(),
        )
        .expect("purge");
        let gone = err(server.get_audio_clip(clip(0, 1000, None)).await.expect("r"));
        assert!(
            gone.contains("was removed") && gone.contains("keep period"),
            "{gone}"
        );
    }

    #[tokio::test]
    async fn get_frames_range() {
        let (_d, _root, server) = fixture();
        let all = server
            .get_frames_page(GetFramesParams {
                id: FIXTURE_ID.into(),
                from_ms: None,
                to_ms: None,
                ..Default::default()
            })
            .await
            .expect("frames")
            .0
            .items;
        assert_eq!(all.len(), 5);
        assert!(all.iter().enumerate().all(|(i, f)| f.index as usize == i));
        assert!(all.windows(2).all(|w| w[0].offset_ms < w[1].offset_ms));
        assert!(all.iter().all(|f| Utf8Path::new(&f.file).is_file()));
        assert_eq!(all[1].mm_ss, format_mm_ss(all[1].offset_ms));
        let some = server
            .get_frames_page(GetFramesParams {
                id: FIXTURE_ID.into(),
                from_ms: Some(all[1].offset_ms),
                to_ms: Some(all[3].offset_ms),
                ..Default::default()
            })
            .await
            .expect("range")
            .0
            .items;
        let idx: Vec<u32> = some.iter().map(|f| f.index).collect();
        assert_eq!(idx, vec![1, 2]);
    }

    #[tokio::test]
    async fn get_frame_returns_jpeg_image() {
        let (_d, _root, server) = fixture();
        let r = server
            .get_frame(GetFrameParams {
                id: FIXTURE_ID.into(),
                frame: 1,
                ..Default::default()
            })
            .await
            .expect("frame");
        assert_ne!(r.is_error, Some(true));
        assert_eq!(r.content.len(), 3, "caption, image, text read off it");
        let caption = r.content[0].as_text().expect("caption").text.clone();
        assert!(
            caption.starts_with(&format!("frame 1 of {FIXTURE_ID} at ")),
            "{caption}"
        );
        let image = r.content[1].as_image().expect("image");
        assert_eq!(image.mime_type, JPEG_MIME);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&image.data)
            .expect("base64");
        assert_eq!(&bytes[..3], &[0xFF, 0xD8, 0xFF], "JPEG magic");

        let r = server
            .get_frame(GetFrameParams {
                id: FIXTURE_ID.into(),
                frame: 99,
                ..Default::default()
            })
            .await
            .expect("tool error");
        assert_eq!(r.is_error, Some(true));
        assert!(text_of(&r).contains("out of range"), "{}", text_of(&r));
    }

    #[tokio::test]
    async fn frames_carry_the_text_read_off_them() {
        let (_d, _root, server) = fixture();
        let frames = server
            .get_frames_page(GetFramesParams {
                id: FIXTURE_ID.into(),
                from_ms: None,
                to_ms: None,
                limit: None,
                cursor: None,
                previews: None,
            })
            .await
            .expect("frames")
            .0
            .items;
        assert_eq!(frames[0].text, None, "read, but nothing on it");
        assert_eq!(frames[0].text_words, Some(0));
        assert_eq!(
            frames[1].text.as_deref(),
            Some(
                "Q4 planning Ship the importer by November Move billing to the new ledger Owner: Priya"
            )
        );
        assert_eq!(frames[1].text_words, Some(15));
        assert_eq!(frames[2].text_words, None, "not read yet");

        let shot = server
            .get_frame(GetFrameParams {
                id: FIXTURE_ID.into(),
                frame: 1,
                size: None,
            })
            .await
            .expect("frame");
        assert_eq!(shot.content.len(), 3, "caption, image, text");
        let plain = server
            .get_frame(GetFrameParams {
                id: FIXTURE_ID.into(),
                frame: 0,
                size: None,
            })
            .await
            .expect("frame");
        assert_eq!(plain.content.len(), 2);
    }

    #[tokio::test]
    async fn screen_text_lists_each_read_snapshot() {
        let (_d, _root, server) = fixture();
        let all = server
            .get_screen_text(GetScreenTextParams {
                id: FIXTURE_ID.into(),
                from_ms: None,
                to_ms: None,
            })
            .await
            .expect("text");
        let md = text_of(&all);
        assert!(
            md.starts_with(&format!("# Text on screen in meeting {FIXTURE_ID}\n")),
            "{md}"
        );
        assert!(md.contains("] frame 1"), "{md}");
        assert!(
            md.contains("Ship the importer by November\nMove billing to the new ledger"),
            "{md}"
        );
        assert!(
            md.contains("Snapshots without text: 00:00 (frame 0)."),
            "{md}"
        );
        assert!(md.contains("3 snapshot(s) have not been read yet"), "{md}");

        let none = server
            .get_screen_text(GetScreenTextParams {
                id: FIXTURE_ID.into(),
                from_ms: Some(86_400_000),
                to_ms: None,
            })
            .await
            .expect("text");
        assert!(text_of(&none).contains("No screen snapshots in this range."));

        let bad = server
            .get_screen_text(GetScreenTextParams {
                id: "nope".into(),
                from_ms: None,
                to_ms: None,
            })
            .await
            .expect("tool error, not a protocol error");
        assert_eq!(bad.is_error, Some(true));
    }

    #[test]
    fn previews_are_one_line_and_bounded() {
        assert_eq!(text_preview("  \n "), None);
        assert_eq!(text_preview("a\n b").as_deref(), Some("a b"));
        let long = "é".repeat(400);
        let p = text_preview(&long).expect("preview");
        assert_eq!(p.chars().count(), FRAME_TEXT_PREVIEW_CHARS + 1);
        assert!(p.ends_with('…'));
    }

    #[test]
    fn captions() {
        let id = MeetingId::parse(FIXTURE_ID).expect("id");
        assert_eq!(
            frame_caption(&id, 2, 61_230, Some("Q4 | Microsoft Teams")),
            format!("frame 2 of {FIXTURE_ID} at 01:01 — Q4 | Microsoft Teams")
        );
        assert_eq!(
            frame_caption(&id, 0, 0, None),
            format!("frame 0 of {FIXTURE_ID} at 00:00")
        );
    }
}
