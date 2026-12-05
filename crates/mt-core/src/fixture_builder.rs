//! Test fixture: a complete storage root with one indexed meeting (BACKEND-SPEC 8.4). Feature `test-util`.
//!
//! The data is a deterministic 10-minute Teams call ("Q4 planning sync") with four speakers (an AX name, an
//! unnamed voice cluster, a user-renamed guest and "me"), five snapshots, a truncated final segment and a few
//! segments that exercise escaping. The same data renders the golden `tests/golden/transcript-10min.md`.

use camino::Utf8Path;
use chrono::{DateTime, Duration, TimeZone, Utc};

use crate::Result;
use crate::ids::{CallId, MeetingId, SegmentId, SpeakerKey};
use crate::index::Index;
use crate::ipc::{App, EngineKind, Source, SpeakerSource};
use crate::paths::AppPaths;
use crate::store::frames::{FrameEntry, FrameIndex, FrameReason, FrameSource, process_new_frame};
use crate::store::layout::{FRAMES_DIR, THUMBS_DIR, frame_file_name};
use crate::store::meeting_json::{
    DiarizationInfo, DiarizationStatus, MeetingJson, SpeakerRecord, StreamsSeen, TitleSource,
};
use crate::store::speakers::{SpeakerStats, SpeakerTable};
use crate::store::transcript::{TranscriptLine, Word, rewrite_transcript};
use crate::store::{LoadedMeeting, MeetingStore, dir_size};

/// Folder name of the fixture meeting.
pub const FIXTURE_ID: &str = "2026-10-31T14-02-11Z-k7m2qz";
/// Title of the fixture meeting.
pub const FIXTURE_TITLE: &str = "Q4 planning sync";
/// Window title the observer reported for the call.
pub const FIXTURE_WINDOW_TITLE: &str = "Q4 planning sync | Microsoft Teams";

/// `started_at` of the fixture meeting (2026-10-31T14:02:11.412Z).
pub fn fixture_started_at() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 31, 14, 2, 11)
        .single()
        .map_or_else(Utc::now, |t| t + Duration::milliseconds(412))
}

/// The fixture meeting id.
pub fn fixture_id() -> Result<MeetingId> {
    MeetingId::parse(FIXTURE_ID)
}

fn record(
    key: SpeakerKey,
    name: Option<&str>,
    source: SpeakerSource,
    colour: u8,
    cluster: Option<&str>,
    ax: Option<&str>,
) -> SpeakerRecord {
    SpeakerRecord {
        key,
        name: name.map(str::to_owned),
        source,
        colour_index: colour,
        cluster: cluster.map(str::to_owned),
        ax_name: ax.map(str::to_owned),
    }
}

/// The fixture's speaker table: me, s1 Priya (AX), s2 unnamed cluster, s3 Tom (renamed by the user).
pub fn fixture_speakers() -> SpeakerTable {
    SpeakerTable::from_records(vec![
        record(
            SpeakerKey::me(),
            Some("Me"),
            SpeakerSource::Mic,
            0,
            None,
            None,
        ),
        record(
            SpeakerKey::numbered(1),
            Some("Priya Natarajan"),
            SpeakerSource::Ax,
            1,
            Some("speaker_00"),
            Some("Priya Natarajan"),
        ),
        record(
            SpeakerKey::numbered(2),
            None,
            SpeakerSource::Diarization,
            2,
            Some("speaker_01"),
            None,
        ),
        record(
            SpeakerKey::numbered(3),
            Some("Tom Reilly"),
            SpeakerSource::User,
            3,
            Some("speaker_02"),
            Some("Tom R. (Guest)"),
        ),
    ])
}

/// `(speaker n (0 = me), offset_ms, duration_ms, text)` of every fixture segment, in time order.
const SCRIPT: &[(u32, u64, u64, &str)] = &[
    (0, 400, 2_600, "Morning everyone, let's get started."),
    (1, 4_100, 3_900, "Thanks. First item is the launch date."),
    (
        1,
        8_300,
        5_200,
        "We're tracking three blockers for the November launch.",
    ),
    (
        1,
        14_000,
        4_400,
        "Legal, the vendor contract, and the load test.",
    ),
    (0, 19_200, 2_100, "Can we take them one at a time?"),
    (
        1,
        22_000,
        6_000,
        "Sure. The load test is scheduled for Thursday.",
    ),
    (
        2,
        29_500,
        4_800,
        "Infra has the cluster ready, we just need the final build.",
    ),
    (
        2,
        35_000,
        3_000,
        "I'll ping release engineering after this call.",
    ),
    (0, 41_000, 1_800, "Great, thanks."),
    (1, 62_000, 5_500, "This slide has the dependency chart."),
    (
        1,
        68_200,
        4_700,
        "The red boxes are the items that block the launch.",
    ),
    (3, 75_000, 6_200, "The vendor contract is still with legal."),
    (3, 82_000, 3_300, "They promised comments by Friday."),
    (0, 90_000, 2_500, "What happens if Friday slips?"),
    (
        3,
        94_000,
        5_800,
        "Then the launch moves to the second week of November.",
    ),
    (1, 101_000, 4_000, "Let's not plan for that yet."),
    (
        2,
        130_000,
        6_600,
        "On the load test: we saw p99 latency <300 ms & no errors.",
    ),
    (2, 137_500, 2_000, "That was with half the traffic."),
    (0, 160_000, 3_000, "*Full* traffic is the real question."),
    (2, 164_000, 5_000, "Agreed, the full run is Thursday night."),
    (
        1,
        185_000,
        6_400,
        "Moving on. Marketing wants a launch blog post.",
    ),
    (1, 192_000, 3_700, "Draft is due next Wednesday."),
    (0, 200_000, 2_800, "I can review it Wednesday afternoon."),
    (
        1,
        240_000,
        5_000,
        "Next, pricing. Finance approved the new tiers.",
    ),
    (3, 247_000, 4_200, "Do the tiers need legal review as well?"),
    (1, 252_000, 3_100, "Only the enterprise terms."),
    (
        3,
        256_000,
        4_000,
        "Okay, I'll fold that into the contract thread.",
    ),
    (
        2,
        300_000,
        5_600,
        "Support asked for a runbook before the launch.",
    ),
    (2, 306_100, 3_400, "I'll write it with the on-call team."),
    (0, 320_000, 2_400, "Let's make that a launch blocker too."),
    (1, 330_000, 4_500, "Fine, that makes four blockers."),
    (
        1,
        421_000,
        5_100,
        "I'm sharing the rollout plan from my desktop now.",
    ),
    (
        1,
        427_000,
        6_000,
        "Phase one is ten percent of accounts on the Monday.",
    ),
    (
        2,
        434_000,
        4_100,
        "And we keep the old path warm for a week.",
    ),
    (0, 445_000, 2_600, "What's the rollback trigger?"),
    (
        2,
        448_500,
        5_400,
        "Error rate above two percent for ten minutes.",
    ),
    (3, 480_000, 3_900, "I'll send the legal follow-up today."),
    (0, 500_000, 3_000, "Perfect. Anything else?"),
    (
        1,
        540_000,
        4_400,
        "Just a reminder about the retro next Friday.",
    ),
    (0, 560_000, 2_000, "Thanks all, talk soon."),
    (
        3,
        575_000,
        3_000,
        "Bye everyone, I'll take the legal follow-up and",
    ),
];

/// The fixture transcript (sorted, display names filled, the last line truncated).
pub fn fixture_lines() -> Vec<TranscriptLine> {
    let speakers = fixture_speakers();
    let mut seq_mic = 0u32;
    let mut seq_sys = 0u32;
    let last = SCRIPT.len() - 1;
    SCRIPT
        .iter()
        .enumerate()
        .map(|(i, (n, offset, dur, text))| {
            let (source, key, speaker_source) = if *n == 0 {
                (Source::Mic, SpeakerKey::me(), SpeakerSource::Mic)
            } else {
                let source = if *n == 2 {
                    SpeakerSource::Diarization
                } else {
                    SpeakerSource::Ax
                };
                (Source::System, SpeakerKey::numbered(*n), source)
            };
            let seq = match source {
                Source::Mic => {
                    seq_mic += 1;
                    seq_mic - 1
                }
                Source::System => {
                    seq_sys += 1;
                    seq_sys - 1
                }
            };
            // Word timings on the first line only: enough to exercise the field without bloating the fixture.
            let words = if i == 0 {
                text.split_whitespace()
                    .enumerate()
                    .map(|(w, t)| Word {
                        t: t.to_owned(),
                        start_ms: offset + w as u64 * 500,
                        end_ms: offset + w as u64 * 500 + 450,
                    })
                    .collect()
            } else {
                vec![]
            };
            TranscriptLine {
                id: SegmentId::new(source, seq),
                offset_ms: *offset,
                duration_ms: *dur,
                source,
                speaker: Some(speakers.display_name(&key)),
                speaker_key: key,
                speaker_source,
                text: (*text).to_owned(),
                words,
                engine: "orukeet/online_ws".to_owned(),
                truncated: i == last,
                asr_text: None,
            }
        })
        .collect()
}

/// `(offset_ms, source, reason, window_title, width, height, rgb)` of every fixture snapshot.
type FrameSpec = (
    u64,
    FrameSource,
    FrameReason,
    Option<&'static str>,
    u32,
    u32,
    [u8; 3],
);

const FRAMES: &[FrameSpec] = &[
    (
        0,
        FrameSource::TeamsWindow,
        FrameReason::First,
        Some(FIXTURE_WINDOW_TITLE),
        320,
        207,
        [40, 60, 120],
    ),
    (
        61_230,
        FrameSource::TeamsWindow,
        FrameReason::Change,
        Some(FIXTURE_WINDOW_TITLE),
        320,
        207,
        [200, 60, 40],
    ),
    (
        182_000,
        FrameSource::TeamsWindow,
        FrameReason::Change,
        Some(FIXTURE_WINDOW_TITLE),
        320,
        207,
        [40, 160, 80],
    ),
    (
        420_500,
        FrameSource::Display,
        FrameReason::SourceSwitch,
        None,
        400,
        225,
        [230, 230, 230],
    ),
    (
        598_000,
        FrameSource::Display,
        FrameReason::Heartbeat,
        None,
        400,
        225,
        [20, 20, 20],
    ),
];

/// Text "read" off the fixture's second snapshot.
pub const FIXTURE_SLIDE_TEXT: &str =
    "Q4 planning\nShip the importer by November\nMove billing to the new ledger\nOwner: Priya";

/// The fixture's frame index without image files (thumb paths set, `phash` empty). Enough for rendering.
pub fn fixture_frames() -> Result<FrameIndex> {
    let mut idx = FrameIndex::new(fixture_id()?, fixture_started_at().timestamp_millis());
    for (offset, source, reason, title, w, h, _) in FRAMES {
        let file = frame_file_name(*offset);
        idx.upsert(FrameEntry {
            offset_ms: *offset,
            thumb: format!("{THUMBS_DIR}/{file}"),
            file,
            source: *source,
            reason: *reason,
            change_score: (*reason == FrameReason::Change).then_some(0.21),
            width: *w,
            height: *h,
            window_title: title.map(str::to_owned),
            app: (*source == FrameSource::TeamsWindow).then(|| "Microsoft Teams".to_owned()),
            phash: None,
            ocr_text: None,
            ocr_words: None,
        });
    }
    // The second snapshot is a slide that has been read; the first was read and shows no text.
    if let Some(f) = idx.frames.get_mut(0) {
        f.ocr_text = Some(String::new());
        f.ocr_words = Some(0);
    }
    if let Some(f) = idx.frames.get_mut(1) {
        f.ocr_text = Some(FIXTURE_SLIDE_TEXT.to_owned());
        f.ocr_words = Some(crate::store::ocr::word_count(FIXTURE_SLIDE_TEXT));
    }
    Ok(idx)
}

/// The fixture `meeting.json` (participants derived from the transcript and roster).
pub fn fixture_meeting() -> Result<MeetingJson> {
    let started = fixture_started_at();
    let ended = started + Duration::milliseconds(601_597);
    let mut m = MeetingJson::new(
        fixture_id()?,
        App::Teams,
        started,
        None,
        EngineKind::Orukeet,
    );
    // A fixed call id keeps the fixture byte-for-byte deterministic.
    m.call_id = serde_json::from_value::<CallId>(serde_json::Value::String(
        "call-0192f3a0-7c1e-7b6a-9f0e-1a2b3c4d5e6f".to_owned(),
    ))
    .ok();
    m.title = Some(FIXTURE_TITLE.to_owned());
    m.title_source = TitleSource::AxWindow;
    m.ended_at = Some(ended);
    m.duration_ms = 601_597;
    m.roster = vec![
        "Priya Natarajan".to_owned(),
        "Tom R. (Guest)".to_owned(),
        "Mihir Shilpi".to_owned(),
    ];
    m.streams = StreamsSeen {
        mic: true,
        system: true,
        snapshots: true,
        names: true,
    };
    m.frame_count = u32::try_from(FRAMES.len()).unwrap_or(u32::MAX);
    m.truncated = true;
    m.engine_mode = Some("online_ws".to_owned());
    m.diarization = DiarizationInfo {
        status: DiarizationStatus::Done,
        clusters: 3,
        ran_at: Some(ended + Duration::milliseconds(97_091)),
        elapsed_ms: Some(61_230),
    };
    m.notes = vec!["tap restart #1 at 03:00 (no_audio_delivered), recovered in 1.1 s".to_owned()];
    let speakers = fixture_speakers();
    m.speakers = speakers.records().to_vec();
    m.participants = speakers.participants(&SpeakerStats::from_lines(&fixture_lines()), &m.roster);
    Ok(m)
}

/// Writes a solid-colour JPEG (the keyframes helper's output stand-in).
fn write_frame_jpeg(path: &Utf8Path, w: u32, h: u32, rgb: [u8; 3]) -> Result<()> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        // A diagonal stripe so each frame has some structure for the hash.
        if (x + y) % 40 < 4 {
            image::Rgb([255, 255, 255])
        } else {
            image::Rgb(rgb)
        }
    });
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 85)
        .encode_image(&img)
        .map_err(|e| crate::store::atomic::io_err(path, std::io::Error::other(e.to_string())))?;
    crate::store::atomic::atomic_write(path, &bytes)
}

/// Builds `<dir>/meetings/<id>/{meeting.json,transcript.jsonl,transcript.md,frames/...}` and `<dir>/meetings.sqlite`
/// from deterministic fixture data (the 10-minute Teams call of section 7.1) and returns the meeting id.
///
/// `dir` is used as support dir and storage root at once. An existing fixture meeting folder is replaced.
pub fn build_fixture_root(dir: &Utf8Path) -> Result<MeetingId> {
    let paths = AppPaths::for_root(dir);
    paths.ensure_dirs()?;
    let id = fixture_id()?;
    let meeting_dir = paths.meeting_dir(&id);
    if meeting_dir.exists() {
        std::fs::remove_dir_all(&meeting_dir)
            .map_err(|e| crate::store::atomic::io_err(&meeting_dir, e))?;
    }
    let store = MeetingStore::new(paths.clone());
    let meeting = fixture_meeting()?;
    store.create(&meeting)?;

    let lines = fixture_lines();
    rewrite_transcript(&meeting_dir, &lines)?;

    let mut frames = fixture_frames()?;
    let frames_dir = meeting_dir.join(FRAMES_DIR);
    for (offset, _, _, _, w, h, rgb) in FRAMES {
        let jpg = frames_dir.join(frame_file_name(*offset));
        write_frame_jpeg(&jpg, *w, *h, *rgb)?;
        let (_thumb, phash) = process_new_frame(&meeting_dir, &jpg)?;
        if let Some(e) = frames.frames.iter_mut().find(|f| f.offset_ms == *offset) {
            e.phash = Some(phash);
        }
    }
    frames.save(&meeting_dir)?;

    let loaded = LoadedMeeting {
        id: id.clone(),
        dir: meeting_dir.clone(),
        speakers: SpeakerTable::from_json(&meeting),
        meeting,
        lines,
        torn_tail: false,
        frames,
        marks: Vec::new(),
    };
    store.render_markdown(&loaded)?;

    let mut index = Index::open_rw(&paths.db_path)?;
    index.upsert_meeting(&loaded.meeting, &meeting_dir, false)?;
    index.replace_segments(&id, &loaded.lines, &loaded.speakers)?;
    index.replace_frames(&id, &loaded.frames)?;
    index.set_folder_bytes(&id, dir_size(&meeting_dir))?;
    tracing::info!(root = %dir, meeting = %id, "fixture root built");
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::SidebarScope;

    #[test]
    fn fixture_is_consistent() {
        let lines = fixture_lines();
        let speakers = fixture_speakers();
        assert!(lines.len() >= 40);
        assert!(lines.iter().all(|l| speakers.contains(&l.speaker_key)));
        assert!(lines.windows(2).all(|w| w[0].offset_ms <= w[1].offset_ms));
        let m = fixture_meeting().expect("meeting");
        assert_eq!(
            m.participants,
            vec![
                "Priya Natarajan",
                "Tom Reilly",
                "Speaker 1",
                "Mihir Shilpi",
                "Me"
            ]
        );
    }

    #[test]
    fn builds_an_indexed_root() {
        let d = tempfile::tempdir().expect("tempdir");
        let root = Utf8Path::from_path(d.path()).expect("utf8");
        let id = build_fixture_root(root).expect("build");
        // Building twice is fine.
        assert_eq!(build_fixture_root(root).expect("rebuild"), id);
        let index = Index::open_ro(&root.join("meetings.sqlite")).expect("ro");
        let rows = index
            .list_meetings(SidebarScope::All, fixture_started_at(), 0)
            .expect("list");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title.as_deref(), Some(FIXTURE_TITLE));
        let r = index
            .search("launch", SidebarScope::All, 50, fixture_started_at(), 0)
            .expect("search");
        assert!(r.hits >= 5);
        let store = MeetingStore::new(AppPaths::for_root(root));
        let loaded = store.open(&id).expect("open");
        assert_eq!(loaded.frames.len(), 5);
        assert!(
            loaded
                .frames
                .frames
                .iter()
                .all(|f| f.phash.as_ref().is_some_and(|p| p.len() == 12))
        );
        assert!(
            root.join("meetings")
                .join(FIXTURE_ID)
                .join("transcript.md")
                .is_file()
        );
        let detail = store.detail(&loaded);
        assert_eq!(detail.speakers.len(), 4);
        assert!(!detail.has_audio);
    }
}
