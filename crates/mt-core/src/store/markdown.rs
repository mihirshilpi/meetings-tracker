//! `transcript.md` rendering (BACKEND-SPEC 1.1.10, 5.4).

use super::frames::FrameIndex;
use super::meeting_json::MeetingJson;
use super::speakers::SpeakerTable;
use super::transcript::TranscriptLine;

#[derive(Clone, Debug)]
pub struct MarkdownOptions {
    /// true for transcript.md, false for copy_transcript(for_claude=false)
    pub inline_frames: bool,
    /// "frames"
    pub frames_rel_dir: &'static str,
    /// 15_000
    pub group_same_speaker_within_ms: u64,
}

impl Default for MarkdownOptions {
    fn default() -> Self {
        Self {
            inline_frames: true,
            frames_rel_dir: "frames",
            group_same_speaker_within_ms: 15_000,
        }
    }
}

/// Header `# <title or "Untitled meeting">`, metadata block, `## Transcript`, then speaker groups with frame images
/// inserted when the active frame changes; lines with `truncated` get ` ⟨cut⟩` once per group; ends with one `\n`.
pub fn render_transcript_md(
    meeting: &MeetingJson,
    speakers: &SpeakerTable,
    lines: &[TranscriptLine],
    frames: &FrameIndex,
    opts: &MarkdownOptions,
) -> String {
    todo!()
}

/// "mm:ss", or "h:mm:ss" when >= 1 h; floor to seconds; zero-padded.
pub fn format_offset(ms: u64) -> String {
    todo!()
}

pub const UNTITLED: &str = "Untitled meeting";
pub const CUT_MARKER: &str = " ⟨cut⟩";
