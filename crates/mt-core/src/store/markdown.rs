//! `transcript.md` rendering (BACKEND-SPEC 1.1.10, 5.4).

use std::fmt::Write as _;

use camino::Utf8Path;

use super::frames::{FrameEntry, FrameIndex};
use super::marks::Mark;
use super::meeting_json::{DiarizationStatus, MeetingJson};
use super::speakers::SpeakerTable;
use super::transcript::TranscriptLine;
use crate::health::Gap;
use crate::ipc::{App, SpeakerSource};

/// Rendering switches for [`render_transcript_md`].
#[derive(Clone, Debug)]
pub struct MarkdownOptions {
    /// true for transcript.md, false for copy_transcript(for_claude=false)
    pub inline_frames: bool,
    /// "frames"
    pub frames_rel_dir: &'static str,
    /// 15_000
    pub group_same_speaker_within_ms: u64,
    /// Flagged moments, ordered by time; each is rendered after the speech it falls in.
    pub marks: Vec<Mark>,
}

impl Default for MarkdownOptions {
    fn default() -> Self {
        Self {
            inline_frames: true,
            frames_rel_dir: "frames",
            group_same_speaker_within_ms: 15_000,
            marks: Vec::new(),
        }
    }
}

/// Renders `transcript.md` without the `Folder` metadata line (see [`render_transcript_md_in`]).
///
/// Header `# <title or "Untitled meeting">`, metadata block, `## Transcript`, then speaker groups with frame images
/// inserted when the active frame changes; a group with a truncated line ends with
/// ` _(partial — transcription cut off)_`; ends with exactly one `\n` (BACKEND-SPEC 5.4).
pub fn render_transcript_md(
    meeting: &MeetingJson,
    speakers: &SpeakerTable,
    lines: &[TranscriptLine],
    frames: &FrameIndex,
    opts: &MarkdownOptions,
) -> String {
    render_transcript_md_in(meeting, speakers, lines, frames, opts, None)
}

/// [`render_transcript_md`] plus the ``- **Folder:** `<abs path>` `` metadata line when `folder` is given. This is
/// what `transcript.md` on disk contains.
// Revision R4: 5.4 puts the absolute folder path in the metadata, but `render_transcript_md` (1.1.10) receives no path;
// this sibling takes it so the frozen signature stays and golden tests stay machine-independent.
pub fn render_transcript_md_in(
    meeting: &MeetingJson,
    speakers: &SpeakerTable,
    lines: &[TranscriptLine],
    frames: &FrameIndex,
    opts: &MarkdownOptions,
    folder: Option<&Utf8Path>,
) -> String {
    let mut out =
        String::with_capacity(256 + lines.iter().map(|l| l.text.len() + 32).sum::<usize>());
    render_header(&mut out, meeting, speakers, lines, frames, folder);
    let gaps: Vec<&Gap> = meeting.health.transcript_gaps().collect();
    render_body(&mut out, speakers, lines, frames, opts, &gaps);
    finish(out)
}

/// The transcript body only (`## Transcript` and the groups), for `copy_transcript{for_claude: false}`.
pub fn render_transcript_body(
    speakers: &SpeakerTable,
    lines: &[TranscriptLine],
    frames: &FrameIndex,
    opts: &MarkdownOptions,
) -> String {
    let mut out = String::new();
    render_body(&mut out, speakers, lines, frames, opts, &[]);
    finish(out)
}

/// One-line context header for `copy_transcript{for_claude: true}`:
/// `Meeting "<title>" (<date>, <duration>) — transcript follows.`
pub fn context_line(meeting: &MeetingJson) -> String {
    format!(
        "Meeting \"{}\" ({}, {}) — transcript follows.",
        meeting.title.as_deref().unwrap_or(UNTITLED),
        meeting.started_at.format("%Y-%m-%d"),
        format_duration(meeting.duration_ms)
    )
}

/// "mm:ss", or "h:mm:ss" when >= 1 h; floor to seconds; zero-padded.
pub fn format_offset(ms: u64) -> String {
    crate::time::format_mm_ss(ms)
}

/// `<h> h <m> min <s> s`, hours omitted when 0 ("44 min 51 s").
pub fn format_duration(ms: u64) -> String {
    let total = ms / 1000;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h} h {m} min {s} s")
    } else {
        format!("{m} min {s} s")
    }
}

pub const UNTITLED: &str = "Untitled meeting";
/// Marker of 1.1.10. Superseded by [`TRUNCATED_MARKER`] (5.4 rule 4, which the renderer follows); kept for API
/// stability.
pub const CUT_MARKER: &str = " ⟨cut⟩";
/// Appended to a group that contains a truncated line (BACKEND-SPEC 5.4 rule 4).
// Revision R4: 1.1.10 says " ⟨cut⟩" and "`[mm:ss] **name:** text`"; 5.4 (the format section, with an example) says
// " _(partial — transcription cut off)_" and "`**[mm:ss] name** — text`". The renderer follows 5.4.
pub const TRUNCATED_MARKER: &str = " _(partial — transcription cut off)_";
/// Heading for frames captured after the last spoken group.
pub const LATER_SNAPSHOTS_HEADING: &str = "## Later snapshots";
/// Body of `## Transcript` when nothing was transcribed.
/// Label of a flagged moment in the transcript.
pub const MARK_LABEL: &str = "Marked";
pub const EMPTY_TRANSCRIPT: &str = "_No speech was transcribed._";

fn finish(mut out: String) -> String {
    while out.ends_with('\n') {
        out.pop();
    }
    out.push('\n');
    out
}

fn render_header(
    out: &mut String,
    meeting: &MeetingJson,
    speakers: &SpeakerTable,
    lines: &[TranscriptLine],
    frames: &FrameIndex,
    folder: Option<&Utf8Path>,
) {
    let title = meeting
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(UNTITLED);
    let _ = writeln!(out, "# {}\n", single_line(title));

    let start = meeting.started_at;
    let when = match meeting.ended_at {
        Some(end) => format!(
            "{} – {} UTC ({})",
            start.format("%Y-%m-%d %H:%M"),
            end.format("%H:%M"),
            format_duration(meeting.duration_ms)
        ),
        None => format!("{} UTC – (recording)", start.format("%Y-%m-%d %H:%M")),
    };
    let _ = writeln!(out, "- **When:** {when}");
    let app = match meeting.app {
        App::Teams => "Microsoft Teams",
        App::Manual => "Manual recording",
        App::Zoom => "Zoom",
        App::Meet => "Google Meet",
        App::Slack => "Slack huddle",
    };
    let _ = writeln!(out, "- **App:** {app}");
    let participants = if meeting.participants.is_empty() {
        "—".to_owned()
    } else {
        single_line(&meeting.participants.join(", "))
    };
    let _ = writeln!(out, "- **Participants:** {participants}");
    let _ = writeln!(
        out,
        "- **Snapshots:** {} · **Transcript:** {} segment{} · **Speaker names:** {}",
        frames.len(),
        lines.len(),
        if lines.len() == 1 { "" } else { "s" },
        names_provenance(meeting, speakers)
    );
    if let Some(folder) = folder {
        let _ = writeln!(out, "- **Folder:** `{folder}`");
    }
    if meeting.recovered {
        let _ = writeln!(out, "- **Recovered after crash:** yes");
    }
    if meeting.resumed_count > 0 {
        let n = meeting.resumed_count;
        let _ = writeln!(
            out,
            "- **Resumed:** {n} time{}",
            if n == 1 { "" } else { "s" }
        );
    }
    if meeting.truncated {
        let _ = writeln!(
            out,
            "- **Truncated:** transcription was cut off before the end"
        );
    }
    if let Some(summary) = meeting.health.summary() {
        let _ = writeln!(out, "- **Capture:** {summary}");
    }
    out.push('\n');
}

/// `Teams roster` / `voice clustering` / `Teams roster + voice clustering` / `none`.
fn names_provenance(meeting: &MeetingJson, speakers: &SpeakerTable) -> &'static str {
    let ax = speakers
        .records()
        .iter()
        .any(|r| r.source == SpeakerSource::Ax || r.ax_name.is_some());
    let clustering = meeting.diarization.status == DiarizationStatus::Done
        || speakers
            .records()
            .iter()
            .any(|r| r.source == SpeakerSource::Diarization || r.cluster.is_some());
    match (ax, clustering) {
        (true, true) => "Teams roster + voice clustering",
        (true, false) => "Teams roster",
        (false, true) => "voice clustering",
        (false, false) => "none",
    }
}

struct Group<'a> {
    first: &'a TranscriptLine,
    texts: Vec<&'a str>,
    truncated: bool,
    end_ms: u64,
}

fn groups<'a>(lines: &'a [TranscriptLine], within_ms: u64) -> Vec<Group<'a>> {
    let mut out: Vec<Group<'a>> = Vec::new();
    for l in lines {
        let text = l.text.trim();
        if let Some(g) = out.last_mut() {
            let same = g.first.speaker_key == l.speaker_key && g.first.source == l.source;
            if same && l.offset_ms.saturating_sub(g.end_ms) < within_ms {
                if !text.is_empty() {
                    g.texts.push(text);
                }
                g.truncated |= l.truncated;
                g.end_ms = g.end_ms.max(l.end_ms());
                continue;
            }
        }
        out.push(Group {
            first: l,
            texts: if text.is_empty() { vec![] } else { vec![text] },
            truncated: l.truncated,
            end_ms: l.end_ms(),
        });
    }
    out
}

fn render_body(
    out: &mut String,
    speakers: &SpeakerTable,
    lines: &[TranscriptLine],
    frames: &FrameIndex,
    opts: &MarkdownOptions,
    gaps: &[&Gap],
) {
    out.push_str("## Transcript\n\n");
    let groups = groups(lines, opts.group_same_speaker_within_ms);
    if groups.is_empty() {
        out.push_str(EMPTY_TRANSCRIPT);
        out.push_str("\n\n");
    }
    let mut last_frame: Option<usize> = None;
    // Each gap is written once, before the first group that starts at or after the point capture stopped.
    let mut next_gap = 0;
    let mut marks = opts.marks.iter().peekable();
    for g in &groups {
        while let Some(gap) = gaps
            .get(next_gap)
            .filter(|gap| gap.from_ms <= g.first.offset_ms)
        {
            push_gap(out, gap);
            next_gap += 1;
        }
        while let Some(m) = marks.next_if(|m| m.offset_ms < g.first.offset_ms) {
            push_mark(out, m);
        }
        if opts.inline_frames
            && let Some((i, f)) = frames.frame_at(g.first.offset_ms)
            && last_frame != Some(i)
        {
            push_frame(out, opts, f);
            last_frame = Some(i);
        }
        let text = escape_text(&single_line(&g.texts.join(" ")));
        let _ = write!(
            out,
            "**[{}] {}** — {}",
            format_offset(g.first.offset_ms),
            escape_inline(&single_line(&speakers.display_name(&g.first.speaker_key))),
            text
        );
        if g.truncated {
            out.push_str(TRUNCATED_MARKER);
        }
        out.push_str("\n\n");
    }
    for gap in gaps.iter().skip(next_gap) {
        push_gap(out, gap);
    }
    for m in marks {
        push_mark(out, m);
    }
    if opts.inline_frames {
        let last_group_offset = groups.last().map(|g| g.first.offset_ms);
        let later: Vec<(usize, &FrameEntry)> = frames
            .frames
            .iter()
            .enumerate()
            .filter(|(i, f)| {
                last_frame.is_none_or(|lf| *i > lf)
                    && last_group_offset.is_none_or(|o| f.offset_ms > o)
            })
            .collect();
        if !later.is_empty() {
            let _ = writeln!(out, "{LATER_SNAPSHOTS_HEADING}\n");
            for (_, f) in later {
                push_frame(out, opts, f);
            }
        }
    }
}

/// `*[12:04] 2 min 10 s not captured (call audio restarted)*`
fn push_gap(out: &mut String, gap: &Gap) {
    let _ = writeln!(out, "*[{}] {}*\n", format_offset(gap.from_ms), gap.label());
}

/// `> **[12:34] Marked** — note` (a block quote, so a mark stands apart from speech).
fn push_mark(out: &mut String, m: &Mark) {
    let _ = write!(out, "> **[{}] {MARK_LABEL}**", format_offset(m.offset_ms));
    if let Some(note) = m.note.as_deref() {
        let _ = write!(out, " — {}", escape_text(&single_line(note)));
    }
    out.push_str("\n\n");
}

fn push_frame(out: &mut String, opts: &MarkdownOptions, f: &FrameEntry) {
    let _ = write!(
        out,
        "![{}]({}/{})\n\n",
        format_offset(f.offset_ms),
        opts.frames_rel_dir,
        escape_link_target(&f.file)
    );
}

/// Collapses CR/LF (and other line breaks) to spaces so a value cannot break the Markdown structure.
fn single_line(s: &str) -> String {
    if s.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        s.split(['\n', '\r', '\u{2028}', '\u{2029}'])
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        s.to_owned()
    }
}

/// Rule 5: Markdown-escape `* _ [ ] < >` only at the start of the text; nothing else is transformed.
fn escape_text(s: &str) -> String {
    match s.chars().next() {
        Some(c @ ('*' | '_' | '[' | ']' | '<' | '>')) => format!("\\{c}{}", &s[c.len_utf8()..]),
        _ => s.to_owned(),
    }
}

/// Speaker names sit inside `**…**`; escape the characters that would end or nest the emphasis.
fn escape_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '*' | '_' | '[' | ']' | '<' | '>' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Rule 5: `]` and `)` inside link text/targets are escaped.
fn escape_link_target(s: &str) -> String {
    s.replace(')', "%29").replace(' ', "%20")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_builder::{
        fixture_frames, fixture_lines, fixture_meeting, fixture_speakers,
    };
    use crate::ids::{MeetingId, SegmentId, SpeakerKey};
    use crate::ipc::{EngineKind, Source};

    fn golden_path() -> &'static str {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/golden/transcript-10min.md"
        )
    }

    #[test]
    fn golden_transcript_10min() {
        let md = render_transcript_md(
            &fixture_meeting().expect("meeting"),
            &fixture_speakers(),
            &fixture_lines(),
            &fixture_frames().expect("frames"),
            &MarkdownOptions::default(),
        );
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::write(golden_path(), &md).expect("write golden");
        }
        let golden = std::fs::read_to_string(golden_path()).expect("golden exists");
        pretty_assertions::assert_eq!(md, golden);
        assert!(md.ends_with('\n') && !md.ends_with("\n\n"));
        assert!(!md.contains('\r'));
    }

    fn line(n: u32, offset: u64, text: &str, truncated: bool) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(Source::System, n),
            offset_ms: offset,
            duration_ms: 1_000,
            source: Source::System,
            speaker_key: SpeakerKey::numbered(1),
            speaker: None,
            speaker_source: SpeakerSource::Diarization,
            text: text.into(),
            words: vec![],
            engine: "orukeet/online_ws".into(),
            truncated,
            asr_text: None,
        }
    }

    fn bare_meeting() -> MeetingJson {
        let started = chrono::DateTime::from_timestamp(1_793_282_531, 0).expect("ts");
        MeetingJson::new(
            MeetingId::parse("m1").expect("id"),
            App::Manual,
            started,
            None,
            EngineKind::Orukeet,
        )
    }

    #[test]
    fn grouping_hours_truncation_and_live_header() {
        let mut speakers = SpeakerTable::new();
        speakers.key_for_cluster("speaker_00");
        let lines = vec![
            line(0, 3_600_000, "first", false),
            line(1, 3_605_000, "second", true),
            // 15 s gap from the previous end (3 606 000) breaks the group.
            line(2, 3_621_000, "third", false),
        ];
        let frames = FrameIndex::new(MeetingId::parse("m1").expect("id"), 0);
        let md = render_transcript_md(
            &bare_meeting(),
            &speakers,
            &lines,
            &frames,
            &MarkdownOptions::default(),
        );
        assert!(md.starts_with("# Untitled meeting\n\n"));
        assert!(md.contains("UTC – (recording)"));
        assert!(md.contains("- **App:** Manual recording"));
        assert!(md.contains(&format!(
            "**[1:00:00] Speaker 1** — first second{TRUNCATED_MARKER}\n"
        )));
        assert!(md.contains("**[1:00:21] Speaker 1** — third\n"));
        assert!(md.ends_with("third\n"));
    }

    #[test]
    fn empty_transcript_and_escaping() {
        let speakers = SpeakerTable::new();
        let frames = FrameIndex::new(MeetingId::parse("m1").expect("id"), 0);
        let md = render_transcript_md(
            &bare_meeting(),
            &speakers,
            &[],
            &frames,
            &MarkdownOptions::default(),
        );
        assert!(md.contains(EMPTY_TRANSCRIPT));
        assert_eq!(escape_text("*bold*"), "\\*bold*");
        assert_eq!(escape_text("a*b"), "a*b");
        assert_eq!(escape_inline("A_B"), "A\\_B");
        assert_eq!(single_line("a\nb\r\nc"), "a b c");
        assert_eq!(format_duration(2_691_597), "44 min 51 s");
        assert_eq!(format_duration(3_723_000), "1 h 2 min 3 s");
        assert_eq!(format_offset(61_230), "01:01");
    }

    #[test]
    fn body_only_and_context_line() {
        let m = fixture_meeting().expect("meeting");
        let opts = MarkdownOptions {
            inline_frames: false,
            ..MarkdownOptions::default()
        };
        let body = render_transcript_body(
            &fixture_speakers(),
            &fixture_lines(),
            &fixture_frames().expect("frames"),
            &opts,
        );
        assert!(body.starts_with("## Transcript\n\n"));
        assert!(!body.contains("!["));
        assert_eq!(
            context_line(&m),
            "Meeting \"Q4 planning sync\" (2026-10-31, 10 min 1 s) — transcript follows."
        );
    }

    #[test]
    fn marks_follow_the_speech_they_fall_in() {
        let meeting = bare_meeting();
        let speakers = SpeakerTable::new();
        let lines = vec![line(0, 0, "first", false), line(1, 60_000, "second", false)];
        let at = |offset_ms: u64, note: Option<&str>| Mark {
            id: format!("m{offset_ms}"),
            offset_ms,
            note: note.map(str::to_owned),
            created_at: meeting.started_at,
        };
        let opts = MarkdownOptions {
            marks: vec![at(2_000, Some("decide this")), at(300_000, None)],
            ..MarkdownOptions::default()
        };
        let md = render_transcript_md(
            &meeting,
            &speakers,
            &lines,
            &FrameIndex::new(MeetingId::parse("m1").expect("id"), 0),
            &opts,
        );
        let first = md.find("first").unwrap();
        let mark = md.find("> **[00:02] Marked** — decide this").unwrap();
        let second = md.find("second").unwrap();
        assert!(first < mark && mark < second, "{md}");
        assert!(md.trim_end().ends_with("> **[05:00] Marked**"), "{md}");
    }
}
