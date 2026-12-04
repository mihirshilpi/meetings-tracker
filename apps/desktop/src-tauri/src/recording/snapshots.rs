//! Reading the text off a meeting's snapshots and dropping the ones that repeat the frame before them.
//!
//! Runs after a meeting (inside the indexing stage, before the index rows are written) and, for meetings recorded
//! before this existed, in the background after launch. The text comes from `macos-frame-ocr` (Apple Vision, on
//! device). Everything here degrades to "leave the frames as they are": no helper, a helper that dies, an image
//! that cannot be read.
//!
//! Dropping deletes files, so it is narrow on purpose: a frame goes only when
//! [`judge`](mt_core::store::ocr::judge) says it shows the same picture and the same words as the last frame that
//! was kept, from the same source. The first frame of a meeting and frames the user asked for always stay.

use camino::{Utf8Path, Utf8PathBuf};
use futures::future::BoxFuture;
use mt_capture::frame_ocr::{FrameOcrClient, FrameOcrProtocol};
use mt_core::paths::SidecarPaths;
use mt_core::store::frames::{FrameEntry, FrameIndex};
use mt_core::store::layout::{FRAMES_DIR, MEETINGS_DIR, PROCESSING_JOURNAL, RECORDING_JOURNAL};
use mt_core::store::ocr::{OcrDoc, Seen, Verdict, content_words, judge, word_count};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

/// Something that can read snapshots (the app uses [`VisionText`]; tests script the text).
pub trait FrameTextBackend: Send + Sync + 'static {
    /// The helper is installed.
    fn available(&self) -> bool;
    /// Starts a reader. One reader serves one pass over one or more meetings.
    fn open(&self) -> BoxFuture<'_, crate::Result<Box<dyn FrameTextReader>>>;
}

/// A started reader.
pub trait FrameTextReader: Send {
    /// `Ok(None)`: this image could not be read, carry on. `Err`: the reader is gone.
    fn read<'a>(&'a mut self, image: &'a Utf8Path) -> BoxFuture<'a, crate::Result<Option<OcrDoc>>>;
    /// Stops the helper.
    fn close(self: Box<Self>) -> BoxFuture<'static, ()>;
}

/// `macos-frame-ocr`.
pub struct VisionText {
    sidecars: SidecarPaths,
}

impl VisionText {
    /// Looks the helper up in `sidecars` when a pass starts.
    pub fn new(sidecars: SidecarPaths) -> Self {
        Self { sidecars }
    }
}

impl FrameTextBackend for VisionText {
    fn available(&self) -> bool {
        FrameOcrClient::available(&self.sidecars)
    }

    fn open(&self) -> BoxFuture<'_, crate::Result<Box<dyn FrameTextReader>>> {
        Box::pin(async move {
            let client =
                FrameOcrClient::start(self.sidecars.clone(), FrameOcrProtocol::default()).await?;
            Ok(Box::new(VisionReader(client)) as Box<dyn FrameTextReader>)
        })
    }
}

struct VisionReader(FrameOcrClient);

impl FrameTextReader for VisionReader {
    fn read<'a>(&'a mut self, image: &'a Utf8Path) -> BoxFuture<'a, crate::Result<Option<OcrDoc>>> {
        Box::pin(async move { Ok(self.0.read(image).await?) })
    }

    fn close(self: Box<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            if let Err(e) = self.0.stop().await {
                tracing::debug!(error = %e, "frame ocr: stop");
            }
        })
    }
}

/// No helper (tests, and builds without it).
pub struct NoFrameText;

impl FrameTextBackend for NoFrameText {
    fn available(&self) -> bool {
        false
    }

    fn open(&self) -> BoxFuture<'_, crate::Result<Box<dyn FrameTextReader>>> {
        Box::pin(async {
            Err(crate::Error::Internal(
                "frame text reader not installed".into(),
            ))
        })
    }
}

/// What one pass may do.
#[derive(Clone, Copy, Debug, Default)]
pub struct PassOptions {
    /// Delete frames that repeat the previous kept frame.
    pub drop_repeats: bool,
    /// Report what `drop_repeats` would delete without touching anything on disk (text is still read and saved).
    pub dry_run: bool,
}

/// What one pass did (or, for a dry run, would do).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PassStats {
    /// Frames whose text was read in this pass.
    pub read: u32,
    /// Frames that still have no text (no helper, or it stopped).
    pub unread: u32,
    /// Repeated frames removed.
    pub dropped: u32,
    /// Bytes of the removed images and thumbnails.
    pub bytes_freed: u64,
}

impl PassStats {
    /// Sum of two passes.
    pub fn add(&mut self, other: PassStats) {
        self.read += other.read;
        self.unread += other.unread;
        self.dropped += other.dropped;
        self.bytes_freed += other.bytes_freed;
    }
}

fn file_len(path: &Utf8Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn seen_of<'a>(entry: &'a FrameEntry, words: &'a Option<Vec<String>>) -> Seen<'a> {
    Seen {
        reason: entry.reason,
        phash: entry.phash.as_deref(),
        words: words.as_deref(),
    }
}

fn words_of(entry: &FrameEntry) -> Option<Vec<String>> {
    entry
        .ocr_words
        .map(|_| content_words(entry.ocr_text.as_deref().unwrap_or_default()))
}

/// Reads the frames of one meeting that have no text yet, then (when asked) drops the repeats. `frames` is updated
/// in place and written back when anything changed. Never fails: problems are logged and the frames stay.
pub async fn tidy_frames(
    meeting_dir: &Utf8Path,
    frames: &mut FrameIndex,
    mut reader: Option<&mut Box<dyn FrameTextReader>>,
    opts: PassOptions,
    cancel: &CancellationToken,
) -> PassStats {
    let mut stats = PassStats::default();
    let frames_dir = meeting_dir.join(FRAMES_DIR);
    let mut changed = false;

    for entry in &mut frames.frames {
        if entry.ocr_words.is_some() {
            continue;
        }
        let Some(r) = reader.as_mut() else {
            stats.unread += 1;
            continue;
        };
        if cancel.is_cancelled() {
            stats.unread += 1;
            continue;
        }
        match r.read(&frames_dir.join(&entry.file)).await {
            Ok(doc) => {
                let text = doc.as_ref().map(|d| d.text.clone()).unwrap_or_default();
                if let Some(doc) = &doc
                    && let Err(e) = doc.save(meeting_dir, &entry.file)
                {
                    tracing::warn!(file = %entry.file, error = %e, "snapshot text: could not save the lines");
                }
                entry.ocr_words = Some(word_count(&text));
                entry.ocr_text = Some(text);
                stats.read += 1;
                changed = true;
            }
            Err(e) => {
                tracing::warn!(error = %e, "snapshot text: reader stopped; the remaining frames stay unread");
                reader = None;
                stats.unread += 1;
            }
        }
    }

    if opts.drop_repeats && !cancel.is_cancelled() {
        let all = std::mem::take(&mut frames.frames);
        let mut kept: Vec<FrameEntry> = Vec::with_capacity(all.len());
        let mut kept_words: Option<Vec<String>> = None;
        for entry in all {
            let words = words_of(&entry);
            let repeat = kept.last().is_some_and(|prev| {
                prev.source == entry.source
                    && judge(&seen_of(prev, &kept_words), &seen_of(&entry, &words))
                        == Verdict::Repeat
            });
            if !repeat {
                kept_words = words;
                kept.push(entry);
                continue;
            }
            let image = frames_dir.join(&entry.file);
            let thumb = frames_dir.join(&entry.thumb);
            stats.dropped += 1;
            stats.bytes_freed += file_len(&image) + file_len(&thumb);
            if opts.dry_run {
                kept.push(entry);
                continue;
            }
            for path in [&image, &thumb] {
                if let Err(e) = std::fs::remove_file(path)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!(%path, error = %e, "snapshot: could not remove a repeated frame");
                }
            }
            OcrDoc::remove(meeting_dir, &entry.file);
            changed = true;
        }
        frames.frames = kept;
    }

    if changed && let Err(e) = frames.save(meeting_dir) {
        tracing::error!(%meeting_dir, error = %e, "frames.json write failed after the snapshot pass");
    }
    stats
}

/// One library-wide pass at a time (the launch backfill and the Storage pane's clean-up).
static LIBRARY_PASS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Writes a meeting's new frame count to `meeting.json` and refreshes its index rows from the folder.
fn refresh_meeting(
    paths: &mt_core::paths::AppPaths,
    index: &parking_lot::Mutex<mt_core::index::Index>,
    dir: &Utf8Path,
    frames: &FrameIndex,
) -> crate::Result<()> {
    let id = frames.meeting_id.clone();
    let store = mt_core::store::MeetingStore::new(paths.clone());
    let mut loaded = store.open(&id)?;
    let count = u32::try_from(loaded.frames.len()).unwrap_or(u32::MAX);
    if loaded.meeting.frame_count != count {
        loaded.meeting.frame_count = count;
        let stats = loaded.stats();
        store.save_meeting_json(dir, &mut loaded.meeting, &loaded.speakers, &stats)?;
    }
    index.lock().index_folder(dir)?;
    Ok(())
}

/// The library-wide pass the app runs: text for every snapshot that has none, and with `drop_repeats` the
/// clean-up. Index rows and `meeting.json` follow each meeting that changed. Waits for a pass already running.
pub async fn library_pass(
    paths: mt_core::paths::AppPaths,
    index: std::sync::Arc<parking_lot::Mutex<mt_core::index::Index>>,
    backend: std::sync::Arc<dyn FrameTextBackend>,
    opts: PassOptions,
    cancel: CancellationToken,
) -> (PassStats, u32) {
    let _one = LIBRARY_PASS.lock().await;
    let root = paths.storage_root.clone();
    let result = tidy_all(&root, backend.as_ref(), opts, &cancel, |dir, frames| {
        if let Err(e) = refresh_meeting(&paths, &index, dir, frames) {
            tracing::warn!(%dir, error = %e, "snapshot pass: index not refreshed");
        }
    })
    .await;
    tracing::info!(stats = ?result.0, meetings = result.1, ?opts, "library snapshot pass");
    result
}

/// Meeting folders under `storage_root/meetings` that are neither being recorded nor being processed.
pub fn idle_meeting_dirs(meetings_dir: &Utf8Path) -> Vec<Utf8PathBuf> {
    let Ok(entries) = meetings_dir.read_dir_utf8() else {
        return Vec::new();
    };
    let mut dirs: Vec<Utf8PathBuf> = entries
        .flatten()
        .map(|e| e.path().to_owned())
        .filter(|d| {
            d.is_dir() && mt_core::ids::MeetingId::parse(d.file_name().unwrap_or_default()).is_ok()
        })
        .filter(|d| !d.join(RECORDING_JOURNAL).exists() && !d.join(PROCESSING_JOURNAL).exists())
        .collect();
    dirs.sort();
    dirs.reverse();
    dirs
}

/// One pass over every idle meeting, newest first. `on_meeting` is called after each meeting whose frames changed
/// on disk (the caller refreshes its index rows). Returns the totals and the number of meetings that changed (for a
/// dry run: that would change).
pub async fn tidy_all(
    storage_root: &Utf8Path,
    backend: &dyn FrameTextBackend,
    opts: PassOptions,
    cancel: &CancellationToken,
    mut on_meeting: impl FnMut(&Utf8Path, &FrameIndex) + Send,
) -> (PassStats, u32) {
    let mut total = PassStats::default();
    let mut meetings = 0u32;
    let mut reader: Option<Box<dyn FrameTextReader>> = None;
    let mut reader_failed = !backend.available();
    for dir in idle_meeting_dirs(&storage_root.join(MEETINGS_DIR)) {
        if cancel.is_cancelled() {
            break;
        }
        let mut frames = match FrameIndex::load(&dir) {
            Ok(f) if !f.is_empty() => f,
            Ok(_) => continue,
            Err(e) => {
                tracing::debug!(%dir, error = %e, "snapshot pass: frames.json unreadable, skipped");
                continue;
            }
        };
        let needs_text = frames.frames.iter().any(|f| f.ocr_words.is_none());
        if !needs_text && !opts.drop_repeats {
            continue;
        }
        if needs_text && reader.is_none() && !reader_failed {
            match backend.open().await {
                Ok(r) => reader = Some(r),
                Err(e) => {
                    tracing::warn!(error = %e, "snapshot pass: the text reader did not start");
                    reader_failed = true;
                }
            }
        }
        // The folder may have started recording (a resumed meeting) while the previous one was read.
        if dir.join(RECORDING_JOURNAL).exists() || dir.join(PROCESSING_JOURNAL).exists() {
            continue;
        }
        let stats = tidy_frames(&dir, &mut frames, reader.as_mut(), opts, cancel).await;
        if stats.read > 0 || stats.dropped > 0 {
            meetings += 1;
            if !opts.dry_run || stats.read > 0 {
                on_meeting(&dir, &frames);
            }
        }
        total.add(stats);
        tokio::task::yield_now().await;
    }
    if let Some(r) = reader {
        r.close().await;
    }
    (total, meetings)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use mt_core::ids::MeetingId;
    use mt_core::store::frames::{FrameReason, FrameSource, process_new_frame};
    use mt_core::store::layout::frame_file_name;
    use mt_core::store::ocr::OcrLine;

    use super::*;

    const ID: &str = "2026-10-31T14-02-11Z-k7m2qz";
    const SLIDE_A: &str = "Q4 roadmap\nShip the importer by November\nMove billing to the new ledger\n\
                           Hire two support engineers\nRetire the legacy export job";
    const SLIDE_B: &str = "Budget\nCloud spend is up nine percent on last quarter\n\
                           Storage moves to the cheaper tier in January\nNo new vendors before the audit";

    /// Text by file name; a file listed in `fail_at` kills the reader.
    struct Scripted {
        text: HashMap<String, String>,
        fail_at: Option<String>,
    }

    impl FrameTextBackend for Scripted {
        fn available(&self) -> bool {
            true
        }
        fn open(&self) -> BoxFuture<'_, crate::Result<Box<dyn FrameTextReader>>> {
            Box::pin(async move {
                Ok(Box::new(ScriptedReader {
                    text: self.text.clone(),
                    fail_at: self.fail_at.clone(),
                }) as Box<dyn FrameTextReader>)
            })
        }
    }

    struct ScriptedReader {
        text: HashMap<String, String>,
        fail_at: Option<String>,
    }

    impl FrameTextReader for ScriptedReader {
        fn read<'a>(
            &'a mut self,
            image: &'a Utf8Path,
        ) -> BoxFuture<'a, crate::Result<Option<OcrDoc>>> {
            Box::pin(async move {
                let name = image.file_name().unwrap_or_default();
                if self.fail_at.as_deref() == Some(name) {
                    return Err(crate::Error::Internal("reader died".into()));
                }
                let lines = self
                    .text
                    .get(name)
                    .map(|t| {
                        t.lines()
                            .enumerate()
                            .map(|(i, l)| OcrLine {
                                text: l.to_owned(),
                                confidence: 1.0,
                                x: 0.1,
                                y: 0.1 * (i as f32 + 1.0),
                                w: 0.5,
                                h: 0.05,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(Some(OcrDoc::from_lines("apple-vision", lines)))
            })
        }
        fn close(self: Box<Self>) -> BoxFuture<'static, ()> {
            Box::pin(async {})
        }
    }

    /// A meeting folder with one frame per `(offset, picture, reason)`; equal `picture` values look the same.
    fn meeting(
        root: &Utf8Path,
        id: &str,
        frames: &[(u64, u8, FrameReason)],
    ) -> (Utf8PathBuf, FrameIndex) {
        let dir = root.join(MEETINGS_DIR).join(id);
        std::fs::create_dir_all(dir.join(FRAMES_DIR)).expect("mkdir");
        let mut idx = FrameIndex::new(MeetingId::parse(id).expect("id"), 0);
        for &(offset, picture, reason) in frames {
            let file = frame_file_name(offset);
            let jpg = dir.join(FRAMES_DIR).join(&file);
            // Blocks whose layout depends on `picture`, so different pictures hash far apart.
            let img = image::RgbImage::from_fn(320, 200, |x, y| {
                let cell = (x / 40 + (y / 40) * 8) as u8;
                let on = cell.wrapping_mul(picture.wrapping_mul(37).wrapping_add(11)) % 3 == 0;
                image::Rgb(if on { [240, 240, 240] } else { [20, 20, 20] })
            });
            img.save(&jpg).expect("jpeg");
            let (thumb, phash) = process_new_frame(&dir, &jpg).expect("thumb");
            idx.upsert(FrameEntry {
                offset_ms: offset,
                file,
                thumb,
                source: FrameSource::TeamsWindow,
                reason,
                change_score: None,
                width: 320,
                height: 200,
                window_title: None,
                app: None,
                phash: Some(phash),
                ocr_text: None,
                ocr_words: None,
            });
        }
        idx.save(&dir).expect("save");
        (dir, idx)
    }

    fn root() -> (tempfile::TempDir, Utf8PathBuf) {
        let d = tempfile::tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(d.path().to_path_buf()).expect("utf8");
        (d, root)
    }

    fn script(pairs: &[(u64, &str)]) -> Scripted {
        Scripted {
            text: pairs
                .iter()
                .map(|(o, t)| (frame_file_name(*o), (*t).to_owned()))
                .collect(),
            fail_at: None,
        }
    }

    const DROP: PassOptions = PassOptions {
        drop_repeats: true,
        dry_run: false,
    };

    #[tokio::test]
    async fn reads_text_and_drops_only_repeats() {
        let (_d, root) = root();
        use FrameReason::{Change, First, Heartbeat, Manual};
        let (dir, mut frames) = meeting(
            &root,
            ID,
            &[
                (0, 1, First),
                (5_000, 1, Change),     // same slide, a video tile moved
                (60_000, 1, Heartbeat), // still the same slide
                (65_000, 2, Change),    // next slide
                (70_000, 2, Manual),    // the user asked for this one
                (90_000, 3, Change),    // camera view, no text
                (95_000, 3, Change),    // camera view again
            ],
        );
        let backend = script(&[
            (0, SLIDE_A),
            (5_000, SLIDE_A),
            (60_000, SLIDE_A),
            (65_000, SLIDE_B),
            (70_000, SLIDE_B),
        ]);
        let mut reader = backend.open().await.expect("open");
        let stats = tidy_frames(
            &dir,
            &mut frames,
            Some(&mut reader),
            DROP,
            &CancellationToken::new(),
        )
        .await;
        assert_eq!(
            (stats.read, stats.unread, stats.dropped),
            (7, 0, 3),
            "{stats:?}"
        );
        assert!(stats.bytes_freed > 0);
        let kept: Vec<u64> = frames.frames.iter().map(|f| f.offset_ms).collect();
        assert_eq!(kept, [0, 65_000, 70_000, 90_000]);
        assert_eq!(frames.frames[0].ocr_text.as_deref(), Some(SLIDE_A));
        assert_eq!(frames.frames[3].ocr_words, Some(0));

        // Disk agrees: images, thumbnails and text files of the dropped frames are gone, frames.json is saved.
        let on_disk = FrameIndex::load(&dir).expect("load");
        assert_eq!(on_disk.frames, frames.frames);
        for (offset, present) in [
            (0, true),
            (5_000, false),
            (60_000, false),
            (65_000, true),
            (95_000, false),
        ] {
            let file = frame_file_name(offset);
            assert_eq!(dir.join(FRAMES_DIR).join(&file).exists(), present, "{file}");
            assert_eq!(
                dir.join(FRAMES_DIR).join("thumbs").join(&file).exists(),
                present,
                "{file}"
            );
            assert_eq!(OcrDoc::path(&dir, &file).exists(), present, "{file}");
        }

        // A second pass has nothing to read and nothing to drop.
        let again = tidy_frames(&dir, &mut frames, None, DROP, &CancellationToken::new()).await;
        assert_eq!(again, PassStats::default());
    }

    #[tokio::test]
    async fn without_a_reader_nothing_is_dropped() {
        let (_d, root) = root();
        let (dir, mut frames) = meeting(
            &root,
            ID,
            &[(0, 1, FrameReason::First), (5_000, 1, FrameReason::Change)],
        );
        let stats = tidy_frames(&dir, &mut frames, None, DROP, &CancellationToken::new()).await;
        assert_eq!((stats.read, stats.unread, stats.dropped), (0, 2, 0));
        assert_eq!(frames.len(), 2);
    }

    #[tokio::test]
    async fn a_reader_that_dies_leaves_the_rest_unread_and_kept() {
        let (_d, root) = root();
        let (dir, mut frames) = meeting(
            &root,
            ID,
            &[
                (0, 1, FrameReason::First),
                (5_000, 1, FrameReason::Change),
                (9_000, 1, FrameReason::Change),
            ],
        );
        let mut backend = script(&[(0, SLIDE_A), (5_000, SLIDE_A), (9_000, SLIDE_A)]);
        backend.fail_at = Some(frame_file_name(5_000));
        let mut reader = backend.open().await.expect("open");
        let stats = tidy_frames(
            &dir,
            &mut frames,
            Some(&mut reader),
            DROP,
            &CancellationToken::new(),
        )
        .await;
        assert_eq!((stats.read, stats.unread, stats.dropped), (1, 2, 0));
        assert_eq!(frames.len(), 3);
    }

    #[tokio::test]
    async fn dry_run_counts_without_deleting_and_tidy_all_skips_busy_meetings() {
        let (_d, root) = root();
        let frames = [
            (0, 1, FrameReason::First),
            (5_000, 1, FrameReason::Change),
            (9_000, 2, FrameReason::Change),
        ];
        let (dir, _) = meeting(&root, ID, &frames);
        let (busy, _) = meeting(&root, "2026-11-02T09-00-00Z-abc234", &frames);
        std::fs::write(busy.join(RECORDING_JOURNAL), b"{}").expect("journal");
        let backend = script(&[(0, SLIDE_A), (5_000, SLIDE_A), (9_000, SLIDE_B)]);
        let cancel = CancellationToken::new();

        let mut touched = Vec::new();
        let dry = PassOptions {
            drop_repeats: true,
            dry_run: true,
        };
        let (stats, meetings) = tidy_all(&root, &backend, dry, &cancel, |d, _| {
            touched.push(d.to_owned())
        })
        .await;
        assert_eq!((stats.read, stats.dropped, meetings), (3, 1, 1));
        assert_eq!(
            touched,
            [dir.clone()],
            "text was saved, so the index is refreshed"
        );
        assert_eq!(FrameIndex::load(&dir).expect("load").len(), 3);
        assert!(
            FrameIndex::load(&busy).expect("load").frames[0]
                .ocr_words
                .is_none()
        );

        touched.clear();
        let (stats, meetings) = tidy_all(&root, &backend, DROP, &cancel, |d, f| {
            assert_eq!(f.len(), 2);
            touched.push(d.to_owned());
        })
        .await;
        assert_eq!((stats.read, stats.dropped, meetings), (0, 1, 1));
        assert_eq!(touched, [dir.clone()]);

        // Text only (the launch backfill) has nothing left to do.
        let (stats, meetings) =
            tidy_all(&root, &backend, PassOptions::default(), &cancel, |_, _| {
                panic!("unchanged")
            })
            .await;
        assert_eq!((stats, meetings), (PassStats::default(), 0));
    }
}
