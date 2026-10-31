//! Export helpers (BACKEND-SPEC 1.1 module list; used by `export_markdown` and `copy_transcript`).

use camino::{Utf8Path, Utf8PathBuf};

use crate::Result;

/// Copies `transcript.md` to `<dest_dir>/<title or "Meeting"> — <date>.md` and the `frames/` directory beside it
/// (full-size JPEGs only). Returns the markdown path.
pub fn export_markdown_bundle(meeting_dir: &Utf8Path, dest_dir: &Utf8Path) -> Result<Utf8PathBuf> {
    todo!()
}

/// Text for `copy_transcript{for_claude}`: `for_claude = true` is `transcript.md` verbatim (inline frame links);
/// `false` drops the header and image lines (BACKEND-SPEC 1.5.2).
pub fn copy_transcript_text(meeting_dir: &Utf8Path, for_claude: bool) -> Result<String> {
    todo!()
}
