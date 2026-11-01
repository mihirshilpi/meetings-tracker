//! Export helpers (BACKEND-SPEC 1.1 module list; used by `export_markdown` and `copy_transcript`).

use camino::{Utf8Path, Utf8PathBuf};

use crate::Result;
use crate::store::atomic::{atomic_write, io_err};
use crate::store::frames::FrameIndex;
use crate::store::layout::{FRAMES_DIR, TRANSCRIPT_MD};
use crate::store::markdown::{
    MarkdownOptions, context_line, render_transcript_body, render_transcript_md,
    render_transcript_md_in,
};
use crate::store::meeting_json::MeetingJson;
use crate::store::speakers::SpeakerTable;
use crate::store::transcript::read_transcript;

/// Longest file stem the export writes (bytes); longer titles are cut on a char boundary.
const MAX_STEM_BYTES: usize = 120;

/// A title made safe for a file name on macOS and Linux: path separators, `:` and control characters become
/// spaces, whitespace is collapsed, leading dots are dropped, and the result is at most 120 bytes.
pub fn sanitise_file_stem(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut stem = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    while stem.starts_with('.') {
        stem.remove(0);
    }
    if stem.len() > MAX_STEM_BYTES {
        let mut cut = MAX_STEM_BYTES;
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        stem.truncate(cut);
        stem = stem.trim_end().to_owned();
    }
    if stem.is_empty() {
        "Meeting".to_owned()
    } else {
        stem
    }
}

/// `path`, or `<stem> (2)<ext>`, `<stem> (3)<ext>`… — the first that does not exist yet.
pub fn dedupe_path(path: &Utf8Path) -> Utf8PathBuf {
    if !path.exists() {
        return path.to_owned();
    }
    let stem = path.file_stem().unwrap_or("file");
    let ext = path
        .extension()
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    (2..10_000)
        .map(|n| path.with_file_name(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or_else(|| path.to_owned())
}

/// Copies `transcript.md` to `<dest_dir>/<title or "Meeting"> — <date>.md` and the `frames/` directory beside it
/// (full-size JPEGs only). Returns the markdown path.
///
/// The frames go to `<dest_dir>/<same stem> frames/` (not a shared `frames/`, so two exports into one folder never
/// mix images) and the image links in the copy are rewritten to point there. Existing files are never overwritten:
/// the markdown name gets ` (2)`, ` (3)`… as needed. `transcript.md` is rendered from the folder when missing.
// Revision R4: the stub says "the frames/ directory beside it"; a per-export frames dir avoids clobbering a previous
// export's images in the same destination, and the links are rewritten to match.
pub fn export_markdown_bundle(meeting_dir: &Utf8Path, dest_dir: &Utf8Path) -> Result<Utf8PathBuf> {
    let meeting = MeetingJson::read(meeting_dir)?;
    let markdown = match std::fs::read_to_string(meeting_dir.join(TRANSCRIPT_MD)) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            render_from_folder(meeting_dir, &meeting)?
        }
        Err(e) => return Err(io_err(&meeting_dir.join(TRANSCRIPT_MD), e)),
    };
    let base = format!(
        "{} — {}",
        sanitise_file_stem(meeting.title.as_deref().unwrap_or("Meeting")),
        meeting.started_at.format("%Y-%m-%d")
    );
    std::fs::create_dir_all(dest_dir).map_err(|e| io_err(dest_dir, e))?;
    let md_path = dedupe_path(&dest_dir.join(format!("{base}.md")));
    let stem = md_path.file_stem().unwrap_or(&base).to_owned();
    let frames_dir_name = format!("{stem} frames");

    let frames = FrameIndex::load(meeting_dir)?;
    let src_frames = meeting_dir.join(FRAMES_DIR);
    if !frames.is_empty() {
        let dest_frames = dest_dir.join(&frames_dir_name);
        std::fs::create_dir_all(&dest_frames).map_err(|e| io_err(&dest_frames, e))?;
        for f in &frames.frames {
            let from = src_frames.join(&f.file);
            let to = dest_frames.join(&f.file);
            std::fs::copy(&from, &to).map_err(|e| io_err(&from, e))?;
        }
    }
    let rewritten = markdown.replace(
        &format!("]({FRAMES_DIR}/"),
        &format!("]({}/", frames_dir_name.replace(' ', "%20")),
    );
    atomic_write(&md_path, rewritten.as_bytes())?;
    tracing::info!(src = %meeting_dir, dest = %md_path, frames = frames.len(), "markdown exported");
    Ok(md_path)
}

fn render_from_folder(meeting_dir: &Utf8Path, meeting: &MeetingJson) -> Result<String> {
    let (lines, _) = read_transcript(meeting_dir)?;
    let frames = FrameIndex::load(meeting_dir)?;
    let speakers = SpeakerTable::from_json(meeting);
    Ok(render_transcript_md_in(
        meeting,
        &speakers,
        &lines,
        &frames,
        &MarkdownOptions::default(),
        Some(meeting_dir),
    ))
}

/// Text for `copy_transcript{for_claude}`: `for_claude = true` is `transcript.md` verbatim (inline frame links);
/// `false` drops the header and image lines (BACKEND-SPEC 1.5.2).
///
/// As built (BACKEND-SPEC 5.4): `for_claude = true` is the one-line context header, a blank line, then the full
/// rendering (metadata + transcript) without image lines, since local image links mean nothing in a pasted prompt;
/// `false` is the transcript body only, without images.
// Revision R4: 1.5.2, 5.4 and this stub disagree on whether for_claude includes images; 5.4 (no images, plus a context
// line) is followed.
pub fn copy_transcript_text(meeting_dir: &Utf8Path, for_claude: bool) -> Result<String> {
    let meeting = MeetingJson::read(meeting_dir)?;
    let (lines, _) = read_transcript(meeting_dir)?;
    let frames = FrameIndex::load(meeting_dir)?;
    let speakers = SpeakerTable::from_json(&meeting);
    let opts = MarkdownOptions {
        inline_frames: false,
        ..MarkdownOptions::default()
    };
    if for_claude {
        let body = render_transcript_md(&meeting, &speakers, &lines, &frames, &opts);
        Ok(format!("{}\n\n{body}", context_line(&meeting)))
    } else {
        Ok(render_transcript_body(&speakers, &lines, &frames, &opts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_are_safe() {
        assert_eq!(
            sanitise_file_stem("Q4 / planning: sync"),
            "Q4 planning sync"
        );
        assert_eq!(sanitise_file_stem("..hidden"), "hidden");
        assert_eq!(sanitise_file_stem("   "), "Meeting");
        assert_eq!(sanitise_file_stem(&"é".repeat(200)).len(), 120);
    }

    #[test]
    fn dedupe_adds_suffix() {
        let d = tempfile::tempdir().expect("tempdir");
        let dir = Utf8Path::from_path(d.path()).expect("utf8");
        let p = dir.join("a.md");
        assert_eq!(dedupe_path(&p), p);
        std::fs::write(&p, "x").expect("write");
        assert_eq!(dedupe_path(&p), dir.join("a (2).md"));
    }
}
