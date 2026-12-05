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
said, use search_transcripts instead. `group` narrows the list to one of the user's groups (see list_groups) and each \
entry's `group` names the one it is in. `ended_at: null` means the meeting is still being recorded. Read-only.";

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
transcript, the window title, the pixel size and the JPEG's path on this Mac. Use from_ms/to_ms to find what was on \
screen while a topic was discussed. Returns an empty list when nothing was captured. Read-only.";

/// `get_frame` description shown to the model.
pub const GET_FRAME_DESCRIPTION: &str = "Return one screen snapshot of a meeting as a JPEG image (up to 1920 px \
wide, typically 150–400 KB) plus a caption with its time and window title. Use it to read what was shared during the \
call — slides, dashboards, documents, tickets, code, diagrams — details that are often missing from the spoken \
transcript. frame is the index from get_frames, or the n of a meeting://<id>/frames/<n>.jpg marker in get_meeting's \
markdown. Images are large: fetch only the frames you need. Read-only.";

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
    /// Only meetings in this group: a group name from list_groups (case-insensitive), e.g. "Standups" or
    /// "Client calls". "none" lists the meetings that are in no group.
    pub group: Option<String>,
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

/// `get_frame` parameters.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GetFrameParams {
    /// Meeting id from list_meetings or search_transcripts.
    pub id: String,
    /// Frame index: the `index` of a get_frames entry (0 = the first snapshot of the meeting).
    pub frame: u32,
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
    /// How complete the capture was: `verdict` is "complete", "partial", "nothing" or "not_checked" (recorded
    /// before health checks existed); `summary` says what is missing; `gaps` are stretches with no audio or
    /// transcript, as meeting offsets. Do not treat silence inside a gap as nobody speaking.
    pub capture: mt_core::ipc::HealthReport,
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
    groups: &mt_core::groups::GroupsFile,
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
        summary: crate::catalog::summary_from_ipc(&loaded.meeting.to_summary(None), groups),
        speakers: loaded.speakers.to_ipc(&stats),
        segments,
        capture: loaded.meeting.health.report(),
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
        let group = p.group.filter(|g| !g.trim().is_empty());
        let mut filter = ListFilter {
            from,
            to,
            query: p.query,
            limit: effective_limit(p.limit, LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT),
            group: None,
        };
        let out = self
            .blocking(move |c| {
                if let Some(g) = group {
                    filter.group = Some(c.resolve_group(&g)?);
                }
                c.list(&filter)
            })
            .await?;
        tracing::debug!(count = out.len(), "list_meetings");
        Ok(out)
    }

    /// `list_groups`: the user's groups in their order, with meeting counts.
    pub async fn list_groups(&self) -> Result<McpGroupList, rmcp::ErrorData> {
        let (groups, ungrouped) = self.blocking(|c| c.list_groups()).await?;
        Ok(McpGroupList { groups, ungrouped })
    }

    /// `get_meeting`: markdown (default) or json, optionally restricted to `[from_ms, to_ms)`. An unknown id is a
    /// tool error.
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
        tracing::debug!(meeting = %loaded.id, ?format, from_ms = p.from_ms, to_ms = p.to_ms, "get_meeting");
        match format {
            MeetingFormat::Markdown => Ok(CallToolResult::success(vec![ContentBlock::text(
                render_meeting_markdown(&loaded, p.from_ms, p.to_ms),
            )])),
            MeetingFormat::Json => {
                let value =
                    serde_json::to_value(meeting_json(&loaded, p.from_ms, p.to_ms, &groups))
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
                group: None,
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
            })
            .collect();
        tracing::debug!(meeting = %p.id, count = out.len(), "get_frames");
        Ok(out)
    }

    /// `[text "frame <n> of <id> at mm:ss — <window_title>", image/jpeg base64]`.
    pub async fn get_frame(&self, p: GetFrameParams) -> Result<CallToolResult, rmcp::ErrorData> {
        let id = p.id.clone();
        let n = p.frame;
        let (mid, entry, bytes, _) = match self.blocking(move |c| c.frame_jpeg(&id, n)).await {
            Ok(v) => v,
            Err(e) => return tool_error_or(e),
        };
        tracing::debug!(meeting = %mid, frame = n, bytes = bytes.len(), "get_frame");
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(CallToolResult::success(vec![
            ContentBlock::text(frame_caption(
                &mid,
                n,
                entry.offset_ms,
                entry.window_title.as_deref(),
            )),
            ContentBlock::image(data, JPEG_MIME),
        ]))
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
            .expect("list");
        assert_eq!(all[0].group.as_deref(), Some("Reviews"));
        assert_eq!(all[1].group, None);
        for name in ["reviews", " REVIEWS ", reviews.id.as_str()] {
            let hits = server.list_meetings(by(name)).await.expect("by group");
            assert_eq!(hits.len(), 1, "{name}");
            assert_eq!(hits[0].title.as_deref(), Some("Engine review"));
        }
        assert!(
            server
                .list_meetings(by("Empty"))
                .await
                .expect("empty")
                .is_empty()
        );
        let none = server.list_meetings(by("none")).await.expect("ungrouped");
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
            .expect("list");
        assert!(all.iter().all(|m| m.group.is_none()));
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
        assert_eq!(r.content.len(), 2);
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
