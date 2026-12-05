//! Folder and file names of a meeting folder and the support dir (BACKEND-SPEC 1.1.7).

pub const MEETINGS_DIR: &str = "meetings";
pub const DB_FILE: &str = "meetings.sqlite";

pub const MEETING_JSON: &str = "meeting.json";
pub const TRANSCRIPT_JSONL: &str = "transcript.jsonl";
pub const TRANSCRIPT_MD: &str = "transcript.md";
pub const TRANSCRIPT_EDITS_JSONL: &str = "transcript.edits.jsonl";
pub const MARKS_JSONL: &str = "marks.jsonl";
pub const EXPORT_STATE_JSON: &str = ".export.json";
pub const FRAMES_DIR: &str = "frames";
pub const FRAMES_JSON: &str = "frames.json";
pub const THUMBS_DIR: &str = "thumbs";
/// `frames/ocr/<frame basename>.json`: the text read off each snapshot.
pub const OCR_DIR: &str = "ocr";
pub const AUDIO_DIR: &str = "audio";
pub const SYSTEM_WAV: &str = "system.wav";
pub const MIC_WAV: &str = "mic.wav";
pub const RECORDING_JOURNAL: &str = ".recording.json";
pub const PROCESSING_JOURNAL: &str = ".processing.json";

pub const SETTINGS_JSON: &str = "settings.json";
pub const UI_STATE_JSON: &str = "ui-state.json";
pub const AUTOMATION_JSON: &str = "automation.json";
pub const VOCABULARY_JSON: &str = "vocabulary.json";
pub const PEOPLE_JSON: &str = "people.json";
pub const CORRECTIONS_JSON: &str = "corrections.json";
pub const MODELS_DIR: &str = "models";
pub const STATE_DIR: &str = "state";
pub const ACTIVE_JSON: &str = "active.json";
pub const PERMISSIONS_JSON: &str = "permissions.json";
pub const ENGINES_JSON: &str = "engines.json";
pub const TMP_DIR: &str = "tmp";
pub const TRASH_DIR: &str = ".trash";

/// Helper output name: `frame-<offset_ms zero-padded 9>.jpg`.
pub const FRAME_FILE_PREFIX: &str = "frame-";
pub const FRAME_FILE_EXT: &str = ".jpg";
pub const TMP_FILE_PREFIX: &str = ".tmp-";

pub const THUMB_W: u32 = crate::consts::THUMB_W;
pub const THUMB_H: u32 = crate::consts::THUMB_H;
pub const THUMB_JPEG_QUALITY: u8 = 80;

/// `frame-000061230.jpg` for offset 61 230 ms.
pub fn frame_file_name(offset_ms: u64) -> String {
    format!("{FRAME_FILE_PREFIX}{offset_ms:09}{FRAME_FILE_EXT}")
}

/// True for a half-written atomic-write target (`<name>.tmp-<pid>-<rand>`) or a temp dir (`.tmp-<rand>`).
pub fn is_tmp_file_name(name: &str) -> bool {
    name.contains(TMP_FILE_PREFIX)
}

/// Parses the offset out of a helper frame name (`frame-000061230.jpg` → 61 230). `None` for anything else.
pub fn parse_frame_file_name(name: &str) -> Option<u64> {
    let digits = name
        .strip_prefix(FRAME_FILE_PREFIX)?
        .strip_suffix(FRAME_FILE_EXT)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_names_round_trip() {
        assert_eq!(frame_file_name(61_230), "frame-000061230.jpg");
        assert_eq!(parse_frame_file_name("frame-000061230.jpg"), Some(61_230));
        assert_eq!(parse_frame_file_name("frame-.jpg"), None);
        assert_eq!(parse_frame_file_name("thumb-000061230.jpg"), None);
        assert!(is_tmp_file_name("meeting.json.tmp-42-abcdef"));
        assert!(!is_tmp_file_name("meeting.json"));
    }
}
