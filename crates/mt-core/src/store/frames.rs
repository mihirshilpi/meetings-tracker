//! `frames/frames.json` and thumbnails (BACKEND-SPEC 1.1.11, 5.3).

use camino::Utf8Path;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::atomic::{
    Durability, atomic_write_json, atomic_write_json_with, atomic_write_with, io_err, read_json_opt,
};
use super::layout::{FRAMES_DIR, FRAMES_JSON, THUMB_H, THUMB_JPEG_QUALITY, THUMB_W, THUMBS_DIR};
use crate::Result;
use crate::ids::MeetingId;
use crate::ipc;

pub const FRAMES_VERSION: u32 = 2;
/// Hash algorithm name written by the keyframes helper.
pub const HASH_ALG: &str = "thumb64x36-delta24";

/// `frames/frames.json` (version 2): the kept snapshots of one meeting, sorted by offset.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct FrameIndex {
    /// 2
    pub version: u32,
    pub meeting_id: MeetingId,
    pub start_epoch_ms: i64,
    /// "thumb64x36-delta24" (helper)
    pub hash_alg: String,
    pub frames: Vec<FrameEntry>,
}

/// One kept snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrameEntry {
    pub offset_ms: u64,
    /// basename
    pub file: String,
    /// `"thumbs/<basename>"`
    pub thumb: String,
    pub source: FrameSource,
    pub reason: FrameReason,
    pub change_score: Option<f64>,
    pub width: u32,
    pub height: u32,
    /// From the observer's last known call-window title at capture time (BACKEND-SPEC 2.3).
    pub window_title: Option<String>,
    /// "Microsoft Teams" when source == teams_window
    pub app: Option<String>,
    /// base64 image_hasher 8x8 DCT, computed by mt-core on insert (not used for decisions in v1).
    pub phash: Option<String>,
    /// Text read off the frame on device (`store::ocr`), lines joined with `\n`. Absent until the frame has been
    /// read; empty when it was read and showed no text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr_text: Option<String>,
    /// Words in `ocr_text`. `Some` marks the frame as read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr_words: Option<u32>,
}

/// What the keyframes helper captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FrameSource {
    TeamsWindow,
    Display,
}

/// Why the keyframes helper kept a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FrameReason {
    First,
    SourceSwitch,
    Manual,
    Change,
    Heartbeat,
}

impl FrameIndex {
    /// An empty index for a meeting whose helper clock starts at `start_epoch_ms`.
    pub fn new(meeting_id: MeetingId, start_epoch_ms: i64) -> Self {
        Self {
            version: FRAMES_VERSION,
            meeting_id,
            start_epoch_ms,
            hash_alg: HASH_ALG.to_owned(),
            frames: Vec::new(),
        }
    }

    /// Missing file -> empty index (the `meeting_id` is taken from the folder name).
    ///
    /// Entries are sorted and deduplicated by offset (the last entry for an offset wins), and an entry whose JPEG is
    /// missing is dropped with a warning (BACKEND-SPEC 5.3).
    pub fn load(meeting_dir: &Utf8Path) -> Result<Self> {
        let path = meeting_dir.join(FRAMES_DIR).join(FRAMES_JSON);
        let Some(mut idx) = read_json_opt::<FrameIndex>(&path)? else {
            let name = meeting_dir.file_name().unwrap_or_default();
            let id = MeetingId::parse(name)?;
            return Ok(Self::new(id, 0));
        };
        let frames_dir = meeting_dir.join(FRAMES_DIR);
        let raw = std::mem::take(&mut idx.frames);
        for entry in raw {
            if !is_safe_rel(&entry.file) || !frames_dir.join(&entry.file).is_file() {
                tracing::warn!(%path, file = %entry.file, "frames: dropping entry whose image is missing");
                continue;
            }
            idx.upsert(entry);
        }
        Ok(idx)
    }

    /// Atomic. Creates `frames/` when needed.
    pub fn save(&self, meeting_dir: &Utf8Path) -> Result<()> {
        let dir = meeting_dir.join(FRAMES_DIR);
        std::fs::create_dir_all(&dir).map_err(|e| io_err(&dir, e))?;
        atomic_write_json(&dir.join(FRAMES_JSON), self)
    }

    /// [`FrameIndex::save`] for the save after every kept frame of a live recording: atomic, at
    /// [`Durability::Barrier`]. The full sync of `meeting.json` when the recording stops makes the last one durable
    /// too (a full sync empties the drive's whole cache).
    pub fn save_live(&self, meeting_dir: &Utf8Path) -> Result<()> {
        let dir = meeting_dir.join(FRAMES_DIR);
        std::fs::create_dir_all(&dir).map_err(|e| io_err(&dir, e))?;
        atomic_write_json_with(&dir.join(FRAMES_JSON), self, Durability::Barrier)
    }

    /// Insert or replace by offset_ms, keep sorted. Returns the index of the entry.
    pub fn upsert(&mut self, entry: FrameEntry) -> usize {
        match self
            .frames
            .binary_search_by_key(&entry.offset_ms, |f| f.offset_ms)
        {
            Ok(i) => {
                self.frames[i] = entry;
                i
            }
            Err(i) => {
                self.frames.insert(i, entry);
                i
            }
        }
    }

    /// Latest with offset <= t, else first.
    pub fn frame_at(&self, offset_ms: u64) -> Option<(usize, &FrameEntry)> {
        let after = self.frames.partition_point(|f| f.offset_ms <= offset_ms);
        let i = after.saturating_sub(1);
        self.frames.get(i).map(|f| (i, f))
    }

    /// Absolute paths for path/thumb_path; `index` is the position in `frames`.
    pub fn to_ipc(&self, meeting_dir: &Utf8Path) -> Vec<ipc::Frame> {
        let dir = meeting_dir.join(FRAMES_DIR);
        self.frames
            .iter()
            .enumerate()
            .map(|(i, f)| ipc::Frame {
                index: u32::try_from(i).unwrap_or(u32::MAX),
                offset_ms: f.offset_ms,
                path: dir.join(&f.file).into_string(),
                thumb_path: dir.join(&f.thumb).into_string(),
                window_title: f.window_title.clone(),
                text: f.ocr_text.clone().filter(|t| !t.is_empty()),
                width: f.width,
                height: f.height,
            })
            .collect()
    }

    /// Number of frames.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// True when no frame was kept.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

/// A relative path inside `frames/` with no traversal (`file` and `thumb` come from disk and may be hand-edited).
fn is_safe_rel(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains('\\')
        && rel
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
}

/// Builds the 192x120 letterboxed thumbnail and the phash for a freshly written frame. Blocking; call via
/// `spawn_blocking`. Returns `(thumb relative path, phash base64)`.
///
/// The thumbnail keeps the aspect ratio, is centred on a black 192x120 canvas and written atomically as
/// `frames/thumbs/<basename>` (JPEG quality 80). The phash is image_hasher's 8x8 DCT mean hash, base64 (12 chars).
pub fn process_new_frame(meeting_dir: &Utf8Path, jpg_abs: &Utf8Path) -> Result<(String, String)> {
    let basename = jpg_abs
        .file_name()
        .filter(|n| is_safe_rel(n))
        .ok_or_else(|| {
            io_err(
                jpg_abs,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "frame path has no file name",
                ),
            )
        })?;
    let full = image::open(jpg_abs).map_err(|e| image_err(jpg_abs, e))?;
    // One cheap box-filter pass down to twice the thumbnail size; the smooth resize and the hash then work on
    // about 90 000 pixels instead of the frame's 2 million (three quarters of this function's time went there).
    let img = if full.width() > THUMB_W * 2 || full.height() > THUMB_H * 2 {
        full.thumbnail(THUMB_W * 2, THUMB_H * 2)
    } else {
        full
    };

    let thumb = letterbox(&img, THUMB_W, THUMB_H);
    let mut jpeg = Vec::with_capacity(16 * 1024);
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, THUMB_JPEG_QUALITY);
    thumb
        .write_with_encoder(encoder)
        .map_err(|e| image_err(jpg_abs, e))?;
    let thumbs_dir = meeting_dir.join(FRAMES_DIR).join(THUMBS_DIR);
    std::fs::create_dir_all(&thumbs_dir).map_err(|e| io_err(&thumbs_dir, e))?;
    // A thumbnail can be rebuilt from its frame, and frames.json (written after it) orders behind it.
    atomic_write_with(&thumbs_dir.join(basename), &jpeg, Durability::Barrier)?;

    let hasher = image_hasher::HasherConfig::new()
        .hash_size(8, 8)
        .hash_alg(image_hasher::HashAlg::Mean)
        .preproc_dct()
        .to_hasher();
    // Padded standard base64 of the 8 hash bytes (12 chars), as in BACKEND-SPEC 5.3; image_hasher's own
    // `to_base64` omits the padding.
    let phash = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        hasher.hash_image(&img).as_bytes(),
    );
    Ok((format!("{THUMBS_DIR}/{basename}"), phash))
}

/// Scales `img` to fit `w`x`h` keeping its aspect ratio and centres it on a black canvas of exactly `w`x`h`.
fn letterbox(img: &image::DynamicImage, w: u32, h: u32) -> image::RgbImage {
    let fitted = img
        .resize(w, h, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mut canvas = image::RgbImage::from_pixel(w, h, image::Rgb([0, 0, 0]));
    let x = i64::from(w.saturating_sub(fitted.width()) / 2);
    let y = i64::from(h.saturating_sub(fitted.height()) / 2);
    image::imageops::overlay(&mut canvas, &fitted, x, y);
    canvas
}

fn image_err(path: &Utf8Path, e: image::ImageError) -> crate::Error {
    let source = match e {
        image::ImageError::IoError(io) => io,
        other => std::io::Error::new(std::io::ErrorKind::InvalidData, other.to_string()),
    };
    io_err(path, source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino::Utf8PathBuf;

    fn entry(offset: u64) -> FrameEntry {
        let file = super::super::layout::frame_file_name(offset);
        FrameEntry {
            offset_ms: offset,
            thumb: format!("thumbs/{file}"),
            file,
            source: FrameSource::TeamsWindow,
            reason: FrameReason::Change,
            change_score: Some(0.2),
            width: 1728,
            height: 1117,
            window_title: Some("Q4 planning sync | Microsoft Teams".into()),
            app: Some("Microsoft Teams".into()),
            phash: None,
            ocr_text: None,
            ocr_words: None,
        }
    }

    fn id() -> MeetingId {
        MeetingId::parse("2026-10-31T14-02-11Z-k7m2qz").expect("id")
    }

    #[test]
    fn upsert_keeps_sorted_unique() {
        let mut idx = FrameIndex::new(id(), 0);
        assert_eq!(idx.upsert(entry(5_000)), 0);
        assert_eq!(idx.upsert(entry(1_000)), 0);
        assert_eq!(idx.upsert(entry(9_000)), 2);
        let mut replaced = entry(5_000);
        replaced.reason = FrameReason::Manual;
        assert_eq!(idx.upsert(replaced), 1);
        assert_eq!(idx.len(), 3);
        let offs: Vec<u64> = idx.frames.iter().map(|f| f.offset_ms).collect();
        assert_eq!(offs, vec![1_000, 5_000, 9_000]);
        assert_eq!(idx.frames[1].reason, FrameReason::Manual);
    }

    #[test]
    fn frame_at_latest_before_else_first() {
        let mut idx = FrameIndex::new(id(), 0);
        assert!(idx.frame_at(0).is_none());
        for o in [1_000, 5_000, 9_000] {
            idx.upsert(entry(o));
        }
        assert_eq!(idx.frame_at(0).map(|(i, _)| i), Some(0));
        assert_eq!(idx.frame_at(1_000).map(|(i, _)| i), Some(0));
        assert_eq!(idx.frame_at(4_999).map(|(i, _)| i), Some(0));
        assert_eq!(idx.frame_at(5_000).map(|(i, _)| i), Some(1));
        assert_eq!(idx.frame_at(u64::MAX).map(|(i, _)| i), Some(2));
    }

    fn write_jpeg(path: &Utf8Path, w: u32, h: u32) {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
        });
        img.save(path).expect("save jpeg");
    }

    #[test]
    fn process_new_frame_letterboxes_and_hashes() {
        let d = tempfile::tempdir().expect("tempdir");
        let dir = Utf8PathBuf::from_path_buf(d.path().join(id().as_str())).expect("utf8");
        std::fs::create_dir_all(dir.join(FRAMES_DIR)).expect("mkdir");
        let jpg = dir.join(FRAMES_DIR).join("frame-000061230.jpg");
        write_jpeg(&jpg, 640, 200);
        let (thumb, phash) = process_new_frame(&dir, &jpg).expect("process");
        assert_eq!(thumb, "thumbs/frame-000061230.jpg");
        assert_eq!(phash.len(), 12, "{phash}");
        let t = image::open(dir.join(FRAMES_DIR).join(&thumb))
            .expect("thumb")
            .to_rgb8();
        assert_eq!((t.width(), t.height()), (THUMB_W, THUMB_H));
        // 640x200 scales to 192x60: rows above and below are black bars.
        let top = t.get_pixel(96, 2);
        assert!(top.0.iter().all(|c| *c < 16), "{top:?}");
    }

    #[test]
    fn save_load_drops_missing_images() {
        let d = tempfile::tempdir().expect("tempdir");
        let dir = Utf8PathBuf::from_path_buf(d.path().join(id().as_str())).expect("utf8");
        std::fs::create_dir_all(dir.join(FRAMES_DIR)).expect("mkdir");
        // Missing frames.json: empty index named after the folder.
        let empty = FrameIndex::load(&dir).expect("load empty");
        assert!(empty.is_empty());
        assert_eq!(empty.meeting_id, id());

        let mut idx = FrameIndex::new(id(), 1_793_282_531_412);
        for o in [0, 61_230] {
            let e = entry(o);
            write_jpeg(&dir.join(FRAMES_DIR).join(&e.file), 32, 32);
            idx.upsert(e);
        }
        idx.upsert(entry(99_000)); // no image on disk
        let mut evil = entry(100_000);
        evil.file = "../meeting.json".into();
        idx.frames.push(evil);
        idx.save(&dir).expect("save");
        let back = FrameIndex::load(&dir).expect("load");
        assert_eq!(back.len(), 2);
        let ipc = back.to_ipc(&dir);
        assert_eq!(ipc[1].index, 1);
        assert!(ipc[1].path.ends_with("frames/frame-000061230.jpg"));
        assert!(
            ipc[1]
                .thumb_path
                .ends_with("frames/thumbs/frame-000061230.jpg")
        );
    }
}
