//! Tool parameter and result types + handlers (BACKEND-SPEC 1.4 tool table).
//!
//! The handlers here are plain async methods returning `rmcp::ErrorData` on failure; `server.rs` attaches them to
//! the MCP tool router and turns "caller" errors (unknown meeting, bad parameter) into tool errors
//! (`CallToolResult { is_error: true }`) so the model can read and correct them, while I/O failures stay
//! protocol-level `internal_error`s.

use std::collections::HashMap;

use base64::Engine as _;
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use mt_core::ids::{MeetingId, SpeakerKey};
use mt_core::ipc::{App, SearchHitKind, Speaker};
use mt_core::store::LoadedMeeting;
use mt_core::store::markdown::{MarkdownOptions, render_transcript_md_in};
use mt_core::store::transcript::{TranscriptLine, filter_range};
use mt_core::time::format_mm_ss;
use rmcp::ErrorData;
use rmcp::model::{CallToolResult, ContentBlock};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::catalog::{ListFilter, SearchFilter, internal};
use crate::resources::frame_uri;
use crate::server::MeetingsServer;

pub const LIST_DEFAULT_LIMIT: u32 = 50;
pub const LIST_MAX_LIMIT: u32 = 500;
pub const SEARCH_DEFAULT_LIMIT: u32 = 20;
pub const SEARCH_MAX_LIMIT: u32 = 100;

/// MIME type of every frame image.
pub const JPEG_MIME: &str = "image/jpeg";

/// `list_meetings` description shown to the model.
pub const LIST_MEETINGS_DESCRIPTION: &str = "List meetings recorded on this Mac by Meetings Tracker (Microsoft \
Teams calls and manual recordings), newest first. Each entry has the meeting `id` that every other tool needs, the \
title, start/end time (UTC, ISO 8601), duration, participants (speaker names, then silent attendees, then \"Me\" = the \
person who recorded) and the number of screen snapshots. Start here to find a meeting: use `from`/`to` for a date \
range (\"yesterday's standup\", \"all meetings this week\" when planning a sprint) and `query` to match words in the \
title or participant names (prefix match, every word must match, e.g. \"priya q4\"). To find meetings by what was \
said, use search_transcripts instead. `ended_at: null` means the meeting is still being recorded. Read-only.";

/// `get_meeting` description shown to the model.
pub const GET_MEETING_DESCRIPTION: &str = "Read one meeting's transcript. The default format \"markdown\" returns a \
header (title, date and time, duration, participants, snapshot and segment counts) followed by the transcript grouped \
into speaker paragraphs, each stamped [mm:ss] from the start of the meeting, with an image marker \
![mm:ss](meeting://<id>/frames/<n>.jpg) wherever the shared screen changed (call get_frame with that n to see the \
slide or document). This is the best input for summarising a meeting, extracting decisions, open questions, action \
items and their owners, and turning them into a task plan or follow-up message. For long meetings, read a window with \
from_ms/to_ms (milliseconds from the meeting start; e.g. a search_transcripts hit's offset_ms minus 60000 to plus \
120000). format \"json\" returns structured data instead: the summary, the speakers with talk time, and every segment \
with exact offset_ms, duration_ms, speaker and text. Speaker names come from the Teams roster or voice clustering; \
unidentified voices appear as \"Speaker N\" and \"Me\" is the person who recorded. The text is automatic speech \
recognition: expect occasional misheard words, especially names and jargon, and a \"partial\" marker where \
transcription was cut off. Read-only.";

/// `search_transcripts` description shown to the model.
pub const SEARCH_TRANSCRIPTS_DESCRIPTION: &str = "Full-text search across every meeting: spoken transcript text, \
meeting titles and participant names, and the window titles of screen snapshots. All words must match, each as a \
prefix (\"deploy\" also finds \"deployment\"); no quotes or boolean operators needed. Returns hits grouped by meeting, \
newest meeting first, each with meeting_id, the meeting title and started_at, offset_ms (milliseconds from that \
meeting's start), speaker, and a short snippet with the matched words in **bold**. kind is \"segment\" (something \
said), \"title\" (the meeting title or a participant matched; offset 0) or \"frame\" (a screen snapshot's window \
title; use get_frames/get_frame to see it). Use it to find where a project, customer, decision, deadline or person \
came up across meetings, then call get_meeting with from_ms/to_ms around a hit's offset_ms for the full context. \
Optional from/to restrict hits to meetings started in that range. Read-only.";

/// `get_frames` description shown to the model.
pub const GET_FRAMES_DESCRIPTION: &str = "List the screen snapshots of one meeting: captures of the Teams call \
window or the shared screen, kept whenever the picture changed (a new slide, a different shared document) and at \
least every 5 minutes. Each entry has the index to pass to get_frame, offset_ms and mm:ss on the same clock as the \
transcript, the window title, the pixel size, the JPEG's path on this Mac and, once the snapshot has been read on \
device, the start of the text that was on screen (text) with its word count (text_words). Use from_ms/to_ms to find \
what was on screen while a topic was discussed; call get_screen_text for the full text or get_frame for the picture. \
Returns an empty list when nothing was captured. Read-only.";

/// `get_screen_text` description shown to the model.
pub const GET_SCREEN_TEXT_DESCRIPTION: &str = "Return the text that was on screen during one meeting, read off its \
screen snapshots on device (OCR): slide titles and bullets, document and ticket text, numbers on dashboards, code. \
The result is markdown with one section per snapshot, headed by its time (mm:ss on the transcript's clock), frame \
index and window title, in the order shown. This is much cheaper than get_frame and usually enough to know what a \
slide said; fetch the image with get_frame only when layout, charts or pictures matter. OCR can misread small or \
stylised text. Snapshots without text (camera views) are listed in one line at the end. Use from_ms/to_ms to limit \
the range. Read-only.";

/// `get_frame` description shown to the model.
pub const GET_FRAME_DESCRIPTION: &str = "Return one screen snapshot of a meeting as a JPEG image (up to 1920 px \
wide, typically 150–400 KB) plus a caption with its time and window title. Use it to read what was shared during the \
call — slides, dashboards, documents, tickets, code, diagrams — details that are often missing from the spoken \
transcript. frame is the index from get_frames, or the n of a meeting://<id>/frames/<n>.jpg marker in get_meeting's \
markdown. When the snapshot has been read on device, the text found on it follows the caption. Images are large: \
fetch only the frames you need, and prefer get_screen_text when the words are all you need. Read-only.";

/// `list_meetings` parameters.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub struct ListMeetingsParams {
    /// Only meetings that started at or after this time. ISO 8601: "2026-10-31T14:00:00Z", or a date
    /// "2026-10-31" (start of that day, UTC). A time without an offset is taken as UTC.
    pub from: Option<String>,
    /// Only meetings that started before this time. Same formats as `from`; a date alone means the end of that day,
    /// so from "2026-10-27" to "2026-10-31" covers five whole days.
    pub to: Option<String>,
    /// Words to match in the meeting title or participant names (prefix match; every word must match).
    pub query: Option<String>,
    /// Maximum number of meetings to return, newest first. Default 50, max 500.
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<u32>,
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
}

/// `get_meeting` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetMeetingParams {
    /// Meeting id from list_meetings or search_transcripts, e.g. "2026-10-31T14-02-11Z-k7m2qz".
    pub id: String,
    /// Start of the window to read, in ms from the start of the meeting (inclusive). Omit to read from the beginning.
    pub from_ms: Option<u64>,
    /// End of the window to read, in milliseconds from the start of the meeting (exclusive). Omit to read to the end.
    pub to_ms: Option<u64>,
    /// "markdown" (default): readable transcript. "json": structured speakers and segments.
    pub format: Option<MeetingFormat>,
}

/// `search_transcripts` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct SearchTranscriptsParams {
    /// Words to search for; every word must match (prefix match, case- and accent-insensitive).
    pub query: String,
    /// Maximum number of hits, newest meeting first. Default 20, max 100.
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<u32>,
    /// Only meetings that started at or after this time (ISO 8601 or "YYYY-MM-DD", UTC).
    pub from: Option<String>,
    /// Only meetings that started before this time (ISO 8601, or "YYYY-MM-DD" meaning the end of that day, UTC).
    pub to: Option<String>,
}

/// `get_frames` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetFramesParams {
    /// Meeting id from list_meetings or search_transcripts.
    pub id: String,
    /// Only snapshots taken at or after this offset (milliseconds from the start of the meeting).
    pub from_ms: Option<u64>,
    /// Only snapshots taken before this offset (milliseconds from the start of the meeting).
    pub to_ms: Option<u64>,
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
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetFrameParams {
    /// Meeting id from list_meetings or search_transcripts.
    pub id: String,
    /// Frame index: the `index` of a get_frames entry (0 = the first snapshot of the meeting).
    pub frame: u32,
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
    /// Segments in time order, restricted to `from_ms`/`to_ms` when given.
    pub segments: Vec<McpSegment>,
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
    /// Who said it (segment hits); empty for title and frame hits.
    pub speaker: String,
    /// Plain text with **bold** markers.
    pub snippet: String,
    /// "segment", "title" or "frame".
    pub kind: SearchHitKind,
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

/// An `invalid_params` error (a tool error the model can correct).
fn bad_param(msg: impl Into<String>) -> ErrorData {
    ErrorData::invalid_params(msg.into(), None)
}

/// Parses a `from`/`to` bound. Accepts RFC 3339, a naive date-time (UTC) or a date. A date `to` (upper bound) is the
/// end of that day.
pub(crate) fn parse_bound(name: &str, s: &str, upper: bool) -> Result<DateTime<Utc>, ErrorData> {
    let s = s.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok(t.with_timezone(&Utc));
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, fmt) {
            return Ok(t.and_utc());
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let day = if upper { d.succ_opt() } else { Some(d) };
        if let Some(t) = day.and_then(|d| d.and_hms_opt(0, 0, 0)) {
            return Ok(t.and_utc());
        }
    }
    Err(bad_param(format!(
        "{name}: {s:?} is not a date; use ISO 8601 like \"2026-10-31T14:00:00Z\" or \"2026-10-31\""
    )))
}

/// A validated `[from, to)` pair of start-time bounds.
type TimeRange = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// Validated `from`/`to` pair.
fn parse_range(from: Option<&str>, to: Option<&str>) -> Result<TimeRange, ErrorData> {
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
fn check_ms_range(from_ms: Option<u64>, to_ms: Option<u64>) -> Result<(), ErrorData> {
    match (from_ms, to_ms) {
        (Some(f), Some(t)) if f >= t => Err(bad_param(format!(
            "from_ms ({f}) must be less than to_ms ({t})"
        ))),
        _ => Ok(()),
    }
}

/// `0` or absent → default; otherwise clamped to `max`.
fn effective_limit(limit: Option<u32>, default: u32, max: u32) -> usize {
    let n = match limit {
        None | Some(0) => default,
        Some(n) => n.min(max),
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

/// The markdown of `get_meeting`: the `transcript.md` rendering of the lines in `[from_ms, to_ms)`, with frame links
/// pointing at `meeting://` resources and an excerpt line when a window was requested.
pub(crate) fn render_meeting_markdown(
    loaded: &LoadedMeeting,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
) -> String {
    let lines: Vec<TranscriptLine> = filter_range(&loaded.lines, from_ms, to_ms)
        .into_iter()
        .cloned()
        .collect();
    let mut frames = loaded.frames.clone();
    if let Some(t) = to_ms {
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
        &lines,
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
    if from_ms.is_some() || to_ms.is_some() {
        let note = format!(
            "- **Excerpt:** {} – {} ({} of {} segments; call get_meeting with other from_ms/to_ms for more)",
            format_mm_ss(from_ms.unwrap_or(0)),
            to_ms.map_or_else(|| "end".to_owned(), format_mm_ss),
            lines.len(),
            loaded.lines.len()
        );
        match md.find("\n\n## Transcript") {
            Some(pos) => md.insert_str(pos, &format!("\n{note}")),
            None => md.insert_str(0, &format!("{note}\n\n")),
        }
    }
    md
}

/// The json form of `get_meeting`.
pub(crate) fn meeting_json(
    loaded: &LoadedMeeting,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
) -> McpMeeting {
    let stats = loaded.stats();
    let segments = filter_range(&loaded.lines, from_ms, to_ms)
        .into_iter()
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
        summary: crate::catalog::summary_from_ipc(&loaded.meeting.to_summary(None)),
        speakers: loaded.speakers.to_ipc(&stats),
        segments,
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

impl MeetingsServer {
    /// `list_meetings`: newest first, filtered by start time and title/participants.
    pub async fn list_meetings(
        &self,
        p: ListMeetingsParams,
    ) -> Result<Vec<McpMeetingSummary>, rmcp::ErrorData> {
        let (from, to) = parse_range(p.from.as_deref(), p.to.as_deref())?;
        let filter = ListFilter {
            from,
            to,
            query: p.query,
            limit: effective_limit(p.limit, LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT),
        };
        let out = self.blocking(move |c| c.list(&filter)).await?;
        tracing::debug!(count = out.len(), "list_meetings");
        Ok(out)
    }

    /// `get_meeting`: markdown (default) or json, optionally restricted to `[from_ms, to_ms)`. An unknown id is a
    /// tool error.
    pub async fn get_meeting(
        &self,
        p: GetMeetingParams,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        check_ms_range(p.from_ms, p.to_ms)?;
        let id = p.id.clone();
        let loaded = match self.blocking(move |c| c.load(&id)).await {
            Ok(l) => l,
            Err(e) => return tool_error_or(e),
        };
        let format = p.format.unwrap_or_default();
        tracing::debug!(meeting = %loaded.id, ?format, from_ms = p.from_ms, to_ms = p.to_ms, "get_meeting");
        match format {
            MeetingFormat::Markdown => Ok(CallToolResult::success(vec![ContentBlock::text(
                render_meeting_markdown(&loaded, p.from_ms, p.to_ms),
            )])),
            MeetingFormat::Json => {
                let value = serde_json::to_value(meeting_json(&loaded, p.from_ms, p.to_ms))
                    .map_err(|e| internal("serialising meeting", e))?;
                Ok(CallToolResult::structured(value))
            }
        }
    }

    /// `search_transcripts`: hits grouped by meeting, newest first.
    pub async fn search_transcripts(
        &self,
        p: SearchTranscriptsParams,
    ) -> Result<Vec<McpSearchHit>, rmcp::ErrorData> {
        if p.query.trim().is_empty() {
            return Err(bad_param("query must not be empty"));
        }
        let (from, to) = parse_range(p.from.as_deref(), p.to.as_deref())?;
        let filter = SearchFilter {
            query: p.query,
            limit: effective_limit(p.limit, SEARCH_DEFAULT_LIMIT, SEARCH_MAX_LIMIT),
            range: ListFilter {
                from,
                to,
                query: None,
                limit: usize::MAX,
            },
        };
        let out = self.blocking(move |c| c.search(&filter)).await?;
        tracing::debug!(hits = out.len(), "search_transcripts");
        Ok(out)
    }

    /// `get_frames`: the meeting's snapshots in `[from_ms, to_ms)`.
    pub async fn get_frames(&self, p: GetFramesParams) -> Result<Vec<McpFrame>, rmcp::ErrorData> {
        check_ms_range(p.from_ms, p.to_ms)?;
        let id = p.id.clone();
        let (_, dir, frames) = self.blocking(move |c| c.frames(&id)).await?;
        let frames_dir = dir.join(mt_core::store::layout::FRAMES_DIR);
        let out: Vec<McpFrame> = frames
            .frames
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                p.from_ms.is_none_or(|from| f.offset_ms >= from)
                    && p.to_ms.is_none_or(|to| f.offset_ms < to)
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
        tracing::debug!(meeting = %p.id, count = out.len(), "get_frames");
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
        let (mid, entry, bytes, _) = match self.blocking(move |c| c.frame_jpeg(&id, n)).await {
            Ok(v) => v,
            Err(e) => return tool_error_or(e),
        };
        tracing::debug!(meeting = %mid, frame = n, bytes = bytes.len(), "get_frame");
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
}

/// True for errors the caller caused (unknown meeting, bad parameter): they become tool errors.
pub(crate) fn is_caller_error(e: &ErrorData) -> bool {
    e.code == rmcp::model::ErrorCode::INVALID_PARAMS
        || e.code == rmcp::model::ErrorCode::RESOURCE_NOT_FOUND
}

/// A caller error as `CallToolResult::error(message)`; anything else stays a protocol error.
fn tool_error_or(e: ErrorData) -> Result<CallToolResult, ErrorData> {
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

    fn text_of(r: &CallToolResult) -> String {
        r.content
            .iter()
            .filter_map(|c| c.as_text().map(|t| t.text.clone()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Adds a second, unindexed meeting folder (as if recorded after the last index update).
    fn add_folder_meeting(root: &Utf8Path, id: &str, title: &str, started: &str) {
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
        let t = parse_bound("from", "2026-10-31T14:00:00Z", false).expect("rfc3339");
        assert_eq!(t.to_rfc3339(), "2026-10-31T14:00:00+00:00");
        let t = parse_bound("from", "2026-10-31T16:00:00+02:00", false).expect("offset");
        assert_eq!(t.to_rfc3339(), "2026-10-31T14:00:00+00:00");
        let t = parse_bound("from", "2026-10-31", false).expect("date");
        assert_eq!(t.to_rfc3339(), "2026-10-31T00:00:00+00:00");
        let t = parse_bound("to", "2026-10-31", true).expect("date upper");
        assert_eq!(t.to_rfc3339(), "2026-11-01T00:00:00+00:00");
        let t = parse_bound("from", "2026-10-31T14:00", false).expect("naive");
        assert_eq!(t.to_rfc3339(), "2026-10-31T14:00:00+00:00");
        let e = parse_bound("from", "last tuesday", false).expect_err("bad");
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
    async fn list_meetings_filters() {
        let (_d, root, server) = fixture();
        let all = server
            .list_meetings(ListMeetingsParams::default())
            .await
            .expect("list");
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
            .expect("list");
        let ids: Vec<&str> = all.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["2026-11-01T09-00-00Z-abcdef", FIXTURE_ID]);

        let q = |query: &str| ListMeetingsParams {
            query: Some(query.to_owned()),
            ..Default::default()
        };
        let hits = server.list_meetings(q("priya q4")).await.expect("fts");
        assert_eq!(
            hits.len(),
            1,
            "title+participant prefix match via meetings_fts"
        );
        assert_eq!(hits[0].id.as_str(), FIXTURE_ID);
        let hits = server.list_meetings(q("ada")).await.expect("folder match");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title.as_deref(), Some("Engine review"));
        assert!(
            server
                .list_meetings(q("nobody"))
                .await
                .expect("none")
                .is_empty()
        );
        assert!(
            server
                .list_meetings(q("--"))
                .await
                .expect("punct")
                .is_empty()
        );

        let range = ListMeetingsParams {
            from: Some("2026-10-31".into()),
            to: Some("2026-10-31".into()),
            ..Default::default()
        };
        let hits = server.list_meetings(range).await.expect("range");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id.as_str(), FIXTURE_ID);
        let after = ListMeetingsParams {
            from: Some("2026-10-31T14:02:12Z".into()),
            ..Default::default()
        };
        let hits = server.list_meetings(after).await.expect("after");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id.as_str(), "2026-11-01T09-00-00Z-abcdef");

        let limited = ListMeetingsParams {
            limit: Some(1),
            ..Default::default()
        };
        assert_eq!(server.list_meetings(limited).await.expect("limit").len(), 1);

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
                .len(),
            1
        );

        let new_id = "2026-11-01T09-00-00Z-abcdef";
        add_folder_meeting(&root, new_id, "Engine review", "2026-11-01T09:00:00Z");
        app.index_folder(&root.join("meetings").join(new_id))
            .expect("index new folder");
        let hits = server
            .search_transcripts(SearchTranscriptsParams {
                query: "analytical".into(),
                limit: None,
                from: None,
                to: None,
            })
            .await
            .expect("search");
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
            .expect("list");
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
            .expect("list");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].title.as_deref(), Some(FIXTURE_TITLE));
        let hits = server
            .list_meetings(ListMeetingsParams {
                query: Some("tom".into()),
                ..Default::default()
            })
            .await
            .expect("query");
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
                })
                .await
                .expect("tool error");
            assert_eq!(r.is_error, Some(true));
            let e = server
                .get_frames(GetFramesParams {
                    id: id.into(),
                    from_ms: None,
                    to_ms: None,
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
            })
            .await
            .expect_err("bad range");
        assert!(is_caller_error(&e));
    }

    #[tokio::test]
    async fn search_transcripts_snippets() {
        let (_d, root, server) = fixture();
        let p = |q: &str| SearchTranscriptsParams {
            query: q.into(),
            limit: None,
            from: None,
            to: None,
        };
        let hits = server
            .search_transcripts(p("legal follow"))
            .await
            .expect("search");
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
            .expect("latency");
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
            .expect("title");
        assert!(
            hits.iter()
                .any(|h| h.kind == SearchHitKind::Title && h.offset_ms == 0)
        );
        assert!(hits.iter().any(|h| h.kind == SearchHitKind::Frame));

        let limited = SearchTranscriptsParams {
            limit: Some(2),
            ..p("launch")
        };
        assert_eq!(
            server
                .search_transcripts(limited)
                .await
                .expect("limit")
                .len(),
            2
        );

        let out_of_range = SearchTranscriptsParams {
            from: Some("2027-01-01".into()),
            ..p("launch")
        };
        assert!(
            server
                .search_transcripts(out_of_range)
                .await
                .expect("range")
                .is_empty()
        );

        // An unindexed meeting is searched by scanning its folder, and the newer meeting comes first.
        add_folder_meeting(
            &root,
            "2026-11-01T09-00-00Z-abcdef",
            "Engine review",
            "2026-11-01T09:00:00Z",
        );
        let hits = server.search_transcripts(p("launch")).await.expect("mixed");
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
                query: "vendor contract".into(),
                limit: None,
                from: None,
                to: None,
            })
            .await
            .expect("search");
        assert!(hits.len() >= 2, "{hits:?}");
        assert!(hits.iter().all(|h| h.snippet.contains("**")));
        assert!(hits.windows(2).all(|w| w[0].offset_ms <= w[1].offset_ms));
    }

    #[tokio::test]
    async fn get_frames_range() {
        let (_d, _root, server) = fixture();
        let all = server
            .get_frames(GetFramesParams {
                id: FIXTURE_ID.into(),
                from_ms: None,
                to_ms: None,
            })
            .await
            .expect("frames");
        assert_eq!(all.len(), 5);
        assert!(all.iter().enumerate().all(|(i, f)| f.index as usize == i));
        assert!(all.windows(2).all(|w| w[0].offset_ms < w[1].offset_ms));
        assert!(all.iter().all(|f| Utf8Path::new(&f.file).is_file()));
        assert_eq!(all[1].mm_ss, format_mm_ss(all[1].offset_ms));
        let some = server
            .get_frames(GetFramesParams {
                id: FIXTURE_ID.into(),
                from_ms: Some(all[1].offset_ms),
                to_ms: Some(all[3].offset_ms),
            })
            .await
            .expect("range");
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
            .get_frames(GetFramesParams {
                id: FIXTURE_ID.into(),
                from_ms: None,
                to_ms: None,
            })
            .await
            .expect("frames");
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
            })
            .await
            .expect("frame");
        assert_eq!(shot.content.len(), 3, "caption, image, text");
        let plain = server
            .get_frame(GetFrameParams {
                id: FIXTURE_ID.into(),
                frame: 0,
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
