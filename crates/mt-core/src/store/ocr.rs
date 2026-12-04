//! Text read off a snapshot (on-device OCR) and the rule that decides whether two snapshots show the same thing.
//!
//! The text lives in two places. `frames/frames.json` carries the plain text of each frame in
//! [`FrameEntry::ocr_text`](super::frames::FrameEntry) so search, the MCP server and the UI get it with the frame
//! list. `frames/ocr/<frame>.json` ([`OcrDoc`]) keeps the lines with their boxes for anything that wants layout.
//!
//! [`judge`] is the repeat-frame rule. The keyframes helper compares 64x36 grey thumbnails, so a person moving in a
//! video tile can look like a change and a new bullet on a slide can look like none. Once a frame's text is known,
//! "same picture and same words" is a much better test for "nothing new was shown".

use std::collections::HashMap;

use camino::{Utf8Path, Utf8PathBuf};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::atomic::{atomic_write_json, io_err, read_json_opt};
use super::frames::FrameReason;
use super::layout::{FRAMES_DIR, OCR_DIR};
use crate::Result;

/// Version of [`OcrDoc`].
pub const OCR_VERSION: u32 = 1;
/// `engine` written by `macos-frame-ocr`.
pub const OCR_ENGINE_VISION: &str = "apple-vision";

/// A frame with fewer content words than this is treated as a picture (camera tiles, a video, a diagram), and
/// only its look decides whether it repeats the previous frame.
pub const TEXT_FRAME_MIN_WORDS: usize = 12;
/// Two text frames whose pictures differ by more than this many of the 64 hash bits are different frames whatever
/// their words say (same slide text over a different chart).
pub const PHASH_SAME_TEXT_MAX_BITS: u32 = 14;
/// Two picture frames within this many hash bits look the same.
pub const PHASH_SAME_PICTURE_MAX_BITS: u32 = 8;
/// Share of the longer word list that may differ between two readings of the same slide (OCR jitter).
pub const TEXT_JITTER_SHARE: f64 = 0.04;
/// Word differences that are always allowed between two readings of the same slide.
pub const TEXT_JITTER_MIN_WORDS: usize = 2;

/// One recognised line. The box is normalised to 0..=1 with the origin at the top left of the image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OcrLine {
    pub text: String,
    /// 0..=1 as reported by the recogniser.
    #[serde(default)]
    pub confidence: f32,
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub w: f32,
    #[serde(default)]
    pub h: f32,
}

/// `frames/ocr/<frame basename>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OcrDoc {
    /// 1
    pub version: u32,
    /// "apple-vision"
    pub engine: String,
    /// The lines joined with `\n`, top to bottom.
    pub text: String,
    pub lines: Vec<OcrLine>,
}

impl OcrDoc {
    /// Builds the document from recognised lines: sorted into reading order, blank lines dropped.
    pub fn from_lines(engine: &str, mut lines: Vec<OcrLine>) -> Self {
        lines.retain(|l| !l.text.trim().is_empty());
        sort_reading_order(&mut lines);
        let text = lines
            .iter()
            .map(|l| l.text.trim())
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            version: OCR_VERSION,
            engine: engine.to_owned(),
            text,
            lines,
        }
    }

    /// `frames/ocr/<basename>.json` for a frame file name (`frame-000061230.jpg`).
    pub fn path(meeting_dir: &Utf8Path, frame_file: &str) -> Utf8PathBuf {
        meeting_dir
            .join(FRAMES_DIR)
            .join(OCR_DIR)
            .join(format!("{frame_file}.json"))
    }

    /// Atomic. Creates `frames/ocr/` when needed.
    pub fn save(&self, meeting_dir: &Utf8Path, frame_file: &str) -> Result<()> {
        let path = Self::path(meeting_dir, frame_file);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| io_err(dir, e))?;
        }
        atomic_write_json(&path, self)
    }

    /// `None` when the frame has not been read yet.
    pub fn load(meeting_dir: &Utf8Path, frame_file: &str) -> Result<Option<Self>> {
        read_json_opt(&Self::path(meeting_dir, frame_file))
    }

    /// Removes the file of a dropped frame. A missing file is fine.
    pub fn remove(meeting_dir: &Utf8Path, frame_file: &str) {
        let path = Self::path(meeting_dir, frame_file);
        if let Err(e) = std::fs::remove_file(&path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%path, error = %e, "ocr: could not remove");
        }
    }
}

/// Top to bottom, then left to right. Lines whose vertical centres are within half a line height of each other
/// count as one row, so two columns of a table read across.
fn sort_reading_order(lines: &mut [OcrLine]) {
    lines.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut row_start = 0;
    while row_start < lines.len() {
        let first = &lines[row_start];
        let centre = first.y + first.h / 2.0;
        let tolerance = (first.h / 2.0).max(0.004);
        let mut row_end = row_start + 1;
        while row_end < lines.len()
            && ((lines[row_end].y + lines[row_end].h / 2.0) - centre).abs() <= tolerance
        {
            row_end += 1;
        }
        lines[row_start..row_end].sort_by(|a, b| a.x.total_cmp(&b.x));
        row_start = row_end;
    }
}

/// Words of the Teams window itself (toolbar, banners). They are on every frame and say nothing about what is
/// being shown.
const CHROME_WORDS: &[&str] = &[
    "chat",
    "people",
    "raise",
    "react",
    "view",
    "notes",
    "rooms",
    "apps",
    "more",
    "camera",
    "mic",
    "share",
    "leave",
    "mute",
    "unmute",
    "teams",
    "microsoft",
    "meeting",
    "recording",
    "transcript",
    "copilot",
    "whiteboard",
    "participants",
    "stop",
    "sharing",
    "presenting",
    "take",
    "control",
    "give",
    "pop",
    "out",
    "join",
    "joined",
    "left",
    "the",
    "and",
    "is",
    "you",
    "are",
];

/// The words that describe what a frame shows: lower-cased alphanumeric runs of two or more characters, without
/// clock-like numbers (the call timer changes every second) and without the Teams window's own labels.
pub fn content_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .filter(|w| !w.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_lowercase)
        .filter(|w| !CHROME_WORDS.contains(&w.as_str()))
        .collect()
}

/// Number of whitespace-separated words, for display.
pub fn word_count(text: &str) -> u32 {
    u32::try_from(text.split_whitespace().count()).unwrap_or(u32::MAX)
}

/// How many words appear in one list and not the other, counting repeats.
pub fn word_difference(a: &[String], b: &[String]) -> usize {
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for w in a {
        *counts.entry(w.as_str()).or_default() += 1;
    }
    for w in b {
        *counts.entry(w.as_str()).or_default() -= 1;
    }
    counts
        .values()
        .map(|n| usize::try_from(n.unsigned_abs()).unwrap_or(usize::MAX))
        .sum()
}

/// Differing bits between two base64 8x8 hashes ([`process_new_frame`](super::frames::process_new_frame)).
/// `None` when either is missing or malformed.
pub fn phash_distance(a: Option<&str>, b: Option<&str>) -> Option<u32> {
    let decode = |s: &str| {
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, s)
            .ok()
            .filter(|v| v.len() == 8)
    };
    let (a, b) = (decode(a?)?, decode(b?)?);
    Some(a.iter().zip(&b).map(|(x, y)| (x ^ y).count_ones()).sum())
}

/// What the repeat rule needs to know about a frame.
#[derive(Clone, Debug)]
pub struct Seen<'a> {
    pub reason: FrameReason,
    pub phash: Option<&'a str>,
    /// `None`: the frame could not be read (no helper, error). Such a frame is never called a repeat.
    pub words: Option<&'a [String]>,
}

/// Outcome of [`judge`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Shows something the previous kept frame did not.
    Keep,
    /// Same picture and same words as the previous kept frame.
    Repeat,
}

/// Is `new` a repeat of `prev`, the last frame that was kept?
///
/// - A frame the user asked for (`manual`) is always kept.
/// - Without text for both, or without both hashes, there is no evidence: keep.
/// - Text frames (at least [`TEXT_FRAME_MIN_WORDS`] content words on either side) repeat when the words are the
///   same within OCR jitter and the picture is not clearly different.
/// - Picture frames (little text on both sides) repeat when they look the same.
pub fn judge(prev: &Seen<'_>, new: &Seen<'_>) -> Verdict {
    if new.reason == FrameReason::Manual {
        return Verdict::Keep;
    }
    let (Some(prev_words), Some(new_words)) = (prev.words, new.words) else {
        return Verdict::Keep;
    };
    let Some(bits) = phash_distance(prev.phash, new.phash) else {
        return Verdict::Keep;
    };
    let longest = prev_words.len().max(new_words.len());
    let differing = word_difference(prev_words, new_words);
    if longest >= TEXT_FRAME_MIN_WORDS {
        let allowed = ((longest as f64 * TEXT_JITTER_SHARE) as usize).max(TEXT_JITTER_MIN_WORDS);
        if differing <= allowed && bits <= PHASH_SAME_TEXT_MAX_BITS {
            Verdict::Repeat
        } else {
            Verdict::Keep
        }
    } else if bits <= PHASH_SAME_PICTURE_MAX_BITS && differing <= TEXT_JITTER_MIN_WORDS {
        Verdict::Repeat
    } else {
        Verdict::Keep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f32, y: f32) -> OcrLine {
        OcrLine {
            text: text.into(),
            confidence: 1.0,
            x,
            y,
            w: 0.2,
            h: 0.04,
        }
    }

    fn hash(bytes: [u8; 8]) -> String {
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes)
    }

    const SLIDE: &str = "Q4 roadmap\nShip the importer by November\nMove billing to the new ledger\n\
                         Hire two support engineers\nRetire the legacy export job";

    #[test]
    fn lines_are_put_in_reading_order() {
        let doc = OcrDoc::from_lines(
            OCR_ENGINE_VISION,
            vec![
                line("Total", 0.1, 0.50),
                line("  ", 0.1, 0.3),
                line("Title", 0.1, 0.10),
                line("42", 0.6, 0.505),
            ],
        );
        assert_eq!(doc.text, "Title\nTotal\n42");
        assert_eq!(doc.lines.len(), 3);
    }

    #[test]
    fn doc_round_trips_and_removes() {
        let d = tempfile::tempdir().expect("tempdir");
        let dir = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        let file = "frame-000061230.jpg";
        assert!(OcrDoc::load(&dir, file).expect("load").is_none());
        let doc = OcrDoc::from_lines(OCR_ENGINE_VISION, vec![line("Hello", 0.1, 0.1)]);
        doc.save(&dir, file).expect("save");
        assert!(dir.join("frames/ocr/frame-000061230.jpg.json").is_file());
        assert_eq!(OcrDoc::load(&dir, file).expect("load"), Some(doc));
        OcrDoc::remove(&dir, file);
        OcrDoc::remove(&dir, file);
        assert!(OcrDoc::load(&dir, file).expect("load").is_none());
    }

    #[test]
    fn content_words_skip_chrome_and_clocks() {
        let w = content_words("12:34  Chat People Raise React  Leave\nQ4 Roadmap — ship v2");
        assert_eq!(w, ["q4", "roadmap", "ship", "v2"]);
        assert_eq!(word_count("a b\n c"), 3);
    }

    #[test]
    fn word_difference_counts_repeats() {
        let a = content_words("alpha beta beta gamma");
        let b = content_words("alpha beta delta");
        assert_eq!(word_difference(&a, &b), 3);
        assert_eq!(word_difference(&a, &a), 0);
    }

    #[test]
    fn phash_distance_needs_both() {
        let a = hash([0; 8]);
        let b = hash([0b0000_0111, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(phash_distance(Some(&a), Some(&b)), Some(4));
        assert_eq!(phash_distance(Some(&a), None), None);
        assert_eq!(phash_distance(Some(&a), Some("nope")), None);
    }

    fn seen<'a>(reason: FrameReason, phash: &'a str, words: &'a [String]) -> Seen<'a> {
        Seen {
            reason,
            phash: Some(phash),
            words: Some(words),
        }
    }

    #[test]
    fn same_slide_with_a_moving_video_tile_is_a_repeat() {
        let words = content_words(SLIDE);
        let jitter = content_words(&SLIDE.replace("ledger", "ledqer"));
        let (a, b) = (hash([0; 8]), hash([0b11, 0, 0, 0, 0, 0, 0, 0]));
        assert_eq!(
            judge(
                &seen(FrameReason::Change, &a, &words),
                &seen(FrameReason::Heartbeat, &b, &jitter)
            ),
            Verdict::Repeat
        );
    }

    #[test]
    fn a_new_bullet_is_kept_even_when_the_picture_barely_moves() {
        let before = content_words(SLIDE);
        let after = content_words(&format!("{SLIDE}\nFreeze the schema before the holidays"));
        let a = hash([0; 8]);
        assert_eq!(
            judge(
                &seen(FrameReason::Change, &a, &before),
                &seen(FrameReason::Change, &a, &after)
            ),
            Verdict::Keep
        );
    }

    #[test]
    fn same_words_over_a_different_picture_is_kept() {
        let words = content_words(SLIDE);
        let (a, b) = (hash([0; 8]), hash([0xff, 0xff, 0, 0, 0, 0, 0, 0]));
        assert_eq!(
            judge(
                &seen(FrameReason::Change, &a, &words),
                &seen(FrameReason::Change, &b, &words)
            ),
            Verdict::Keep
        );
    }

    #[test]
    fn picture_frames_go_by_their_look() {
        let names = content_words("Mihir Shilpi\nAda Lovelace");
        let (a, near, far) = (
            hash([0; 8]),
            hash([0b111, 0, 0, 0, 0, 0, 0, 0]),
            hash([0xff, 0x0f, 0, 0, 0, 0, 0, 0]),
        );
        let prev = seen(FrameReason::Change, &a, &names);
        assert_eq!(
            judge(&prev, &seen(FrameReason::Change, &near, &names)),
            Verdict::Repeat
        );
        assert_eq!(
            judge(&prev, &seen(FrameReason::Change, &far, &names)),
            Verdict::Keep
        );
    }

    #[test]
    fn no_evidence_and_manual_frames_are_kept() {
        let words = content_words(SLIDE);
        let a = hash([0; 8]);
        let prev = seen(FrameReason::Change, &a, &words);
        assert_eq!(
            judge(&prev, &seen(FrameReason::Manual, &a, &words)),
            Verdict::Keep
        );
        let unread = Seen {
            reason: FrameReason::Change,
            phash: Some(&a),
            words: None,
        };
        assert_eq!(judge(&prev, &unread), Verdict::Keep);
        let unhashed = Seen {
            reason: FrameReason::Change,
            phash: None,
            words: Some(&words),
        };
        assert_eq!(judge(&prev, &unhashed), Verdict::Keep);
    }
}
