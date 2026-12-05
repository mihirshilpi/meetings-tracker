use camino::Utf8Path;
use chrono::TimeZone;

use super::*;
use crate::ids::{SegmentId, SpeakerKey};
use crate::index::semantic::HashEmbedder;
use crate::ipc::{App, EngineKind, SearchFilters, Source, SpeakerSource};
use crate::store::frames::{FrameEntry, FrameIndex, FrameReason, FrameSource};
use crate::store::meeting_json::MeetingJson;
use crate::store::transcript::TranscriptLine;

fn at(mo: u32, d: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, mo, d, 10, 0, 0)
        .single()
        .expect("date")
}

fn now() -> DateTime<Utc> {
    at(12, 4)
}

fn add_meeting(
    idx: &mut Index,
    id: &str,
    started: DateTime<Utc>,
    title: &str,
    app: App,
    people: &[&str],
) -> MeetingId {
    let mut m = MeetingJson::new(
        MeetingId::parse(id).expect("id"),
        app,
        started,
        None,
        EngineKind::Orukeet,
    );
    m.title = Some(title.to_owned());
    m.participants = people.iter().map(|p| (*p).to_owned()).collect();
    idx.upsert_meeting(&m, Utf8Path::new("/nonexistent"), false)
        .expect("upsert");
    m.id
}

fn say(idx: &mut Index, id: &MeetingId, seq: u32, offset_s: u64, speaker: &str, text: &str) {
    let line = TranscriptLine {
        id: SegmentId::new(Source::System, seq),
        offset_ms: offset_s * 1000,
        duration_ms: 4_000,
        source: Source::System,
        speaker_key: SpeakerKey::numbered(1),
        speaker: None,
        speaker_source: SpeakerSource::Ax,
        text: text.into(),
        words: vec![],
        engine: "orukeet/online_ws".into(),
        truncated: false,
        asr_text: None,
    };
    idx.append_segment(id, &line, speaker).expect("append");
}

fn show(idx: &mut Index, id: &MeetingId, titles: &[(u64, &str)]) {
    let mut frames = FrameIndex::new(id.clone(), 0);
    for (o, title) in titles {
        frames.upsert(FrameEntry {
            offset_ms: o * 1000,
            file: format!("frame-{o:09}.jpg"),
            thumb: format!("thumbs/frame-{o:09}.jpg"),
            source: FrameSource::TeamsWindow,
            reason: FrameReason::Change,
            change_score: None,
            width: 10,
            height: 10,
            window_title: Some((*title).to_owned()),
            app: None,
            phash: None,
            ocr_text: None,
            ocr_words: None,
        });
    }
    idx.replace_frames(id, &frames).expect("frames");
}

/// Three meetings: a November roadmap review, a late-November customer call, and a manual note from yesterday.
fn library() -> (Index, MeetingId, MeetingId, MeetingId) {
    let mut idx = Index::open_memory().expect("index");
    let roadmap = add_meeting(
        &mut idx,
        "m-roadmap",
        at(11, 3),
        "Roadmap review",
        App::Teams,
        &["Priya Natarajan", "Dana Kim"],
    );
    say(
        &mut idx,
        &roadmap,
        1,
        10,
        "Priya Natarajan",
        "The first flag on the roadmap is the migration date",
    );
    say(
        &mut idx,
        &roadmap,
        2,
        15,
        "Priya Natarajan",
        "we decided to move it to the second week of January",
    );
    say(
        &mut idx,
        &roadmap,
        3,
        40,
        "Dana Kim",
        "I am worried about the cost of running both systems",
    );
    say(
        &mut idx,
        &roadmap,
        4,
        45,
        "Dana Kim",
        "the budget only covers one quarter of overlap",
    );
    show(
        &mut idx,
        &roadmap,
        &[
            (20, "Q3 roadmap.pptx | Microsoft Teams"),
            (80, "Q3 roadmap.pptx | Microsoft Teams"),
        ],
    );

    let customer = add_meeting(
        &mut idx,
        "m-customer",
        at(11, 28),
        "Acme onboarding",
        App::Teams,
        &["Sam Ortiz"],
    );
    say(
        &mut idx,
        &customer,
        1,
        5,
        "Sam Ortiz",
        "our team is deciding between the two pricing plans",
    );
    say(
        &mut idx,
        &customer,
        2,
        12,
        "Sam Ortiz",
        "the migration draft looks fine to us",
    );
    say(
        &mut idx,
        &customer,
        3,
        30,
        "Me",
        "I will send the budget summary tomorrow",
    );

    let note = add_meeting(
        &mut idx,
        "m-note",
        at(12, 3),
        "Voice note",
        App::Manual,
        &[],
    );
    say(
        &mut idx,
        &note,
        1,
        0,
        "Me",
        "remember to book the offsite venue and order lunch",
    );
    (idx, roadmap, customer, note)
}

fn run(idx: &Index, query: &str) -> ipc::SearchResult {
    idx.search_query(
        &SearchRequest {
            query,
            ..Default::default()
        },
        now(),
        &Utc,
    )
    .expect("search")
}

fn ids(r: &ipc::SearchResult) -> Vec<&str> {
    r.groups.iter().map(|g| g.meeting.id.as_str()).collect()
}

fn snippets(r: &ipc::SearchResult) -> Vec<&str> {
    r.groups
        .iter()
        .flat_map(|g| g.hits.iter().map(|h| h.snippet_html.as_str()))
        .collect()
}

#[test]
fn word_forms_match_and_are_highlighted() {
    let (idx, ..) = library();
    let r = run(&idx, "decide");
    assert_eq!(ids(&r).len(), 2, "decided + deciding");
    assert!(snippets(&r).iter().any(|s| s.contains("<b>decided</b>")));
    assert!(snippets(&r).iter().any(|s| s.contains("<b>deciding</b>")));
    assert_eq!(r.hits, 2);
    let info = r.info.expect("info");
    assert!(info.terms.contains(&"decid".to_owned()) && !info.semantic);
}

#[test]
fn phrases_exclusions_and_or() {
    let (idx, roadmap, customer, _) = library();
    assert_eq!(
        ids(&run(&idx, "\"migration date\"")),
        vec![roadmap.as_str()]
    );
    assert_eq!(ids(&run(&idx, "migration -draft")), vec![roadmap.as_str()]);
    let r = run(&idx, "venue OR pricing");
    assert_eq!(ids(&r).len(), 2);
    assert!(ids(&r).contains(&customer.as_str()));
    assert!(run(&idx, "-draft").groups.is_empty());
    assert!(run(&idx, "   ").groups.is_empty());
    // Punctuation and quotes cannot break the expression.
    assert_eq!(ids(&run(&idx, "\"migration da")), vec![roadmap.as_str()]);
    assert!(run(&idx, "(migration) [date]").hits >= 1);
    assert!(run(&idx, "AND NOT NEAR(").groups.is_empty());
}

#[test]
fn speaker_filter_limits_hits_to_what_they_said() {
    let (idx, roadmap, customer, _) = library();
    let r = run(&idx, "budget speaker:dana");
    assert_eq!(ids(&r), vec![roadmap.as_str()]);
    assert_eq!(r.groups[0].hits.len(), 1);
    assert_eq!(r.groups[0].hits[0].speaker, "Dana Kim");
    assert_eq!(r.groups[0].hits[0].offset_ms, 45_000);
    assert_eq!(ids(&run(&idx, "budget by:me")), vec![customer.as_str()]);
    assert!(run(&idx, "budget speaker:nobody").groups.is_empty());
    // LIKE wildcards in the value are literal.
    assert!(run(&idx, "budget speaker:%").groups.is_empty());
    let info = run(&idx, "budget speaker:dana").info.expect("info");
    assert_eq!(
        (info.chips[0].key.as_str(), info.chips[0].raw.as_str()),
        ("speaker", "speaker:dana")
    );
}

#[test]
fn date_app_and_kind_filters() {
    let (idx, roadmap, customer, note) = library();
    assert_eq!(
        ids(&run(&idx, "migration after:2026-11-10")),
        vec![customer.as_str()]
    );
    assert_eq!(
        ids(&run(&idx, "migration before:2026-11-10")),
        vec![roadmap.as_str()]
    );
    assert_eq!(
        ids(&run(&idx, "migration on:2026-11-03")),
        vec![roadmap.as_str()]
    );
    assert_eq!(ids(&run(&idx, "lunch app:manual")), vec![note.as_str()]);
    assert!(run(&idx, "lunch app:teams").groups.is_empty());
    assert_eq!(ids(&run(&idx, "lunch date:yesterday")), vec![note.as_str()]);

    let r = run(&idx, "roadmap in:slides");
    assert_eq!(ids(&r), vec![roadmap.as_str()]);
    let hits = &r.groups[0].hits;
    assert_eq!(
        hits.len(),
        1,
        "same window title twice is one hit: {hits:?}"
    );
    assert_eq!(hits[0].kind, SearchHitKind::Frame);
    assert_eq!(hits[0].frame_file.as_deref(), Some("frame-000000020.jpg"));
    assert!(hits[0].snippet_html.contains("<b>roadmap</b>"));
    let r = run(&idx, "roadmap in:title");
    assert_eq!(r.groups[0].hits[0].kind, SearchHitKind::Title);
    assert_eq!(r.groups[0].hits.len(), 1);

    // Structured filters behave like typed ones.
    let req = SearchRequest {
        query: "migration",
        filters: SearchFilters {
            after: Some("2026-11-10".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(
        ids(&idx.search_query(&req, now(), &Utc).expect("s")),
        vec![customer.as_str()]
    );
    // Sidebar scope.
    let req = SearchRequest {
        query: "migration",
        scope: Some(SidebarScope::Today),
        ..Default::default()
    };
    assert!(
        idx.search_query(&req, now(), &Utc)
            .expect("s")
            .groups
            .is_empty()
    );
}

#[test]
fn group_filter_without_groups_matches_nothing_and_says_so() {
    let (idx, ..) = library();
    let r = run(&idx, "budget group:customers");
    assert!(r.groups.is_empty());
    assert_eq!(r.info.expect("info").notes.len(), 1);
}

#[test]
fn group_filter_uses_the_groups_tables_when_present() {
    let (idx, _, customer, _) = library();
    // The shape the groups feature adds (see docs/SEARCH.md).
    idx.connection()
        .execute_batch(
            "ALTER TABLE meetings ADD COLUMN group_id TEXT;
             CREATE TABLE groups (id TEXT PRIMARY KEY, name TEXT NOT NULL);
             INSERT INTO groups VALUES ('g-1', 'Customer calls');
             UPDATE meetings SET group_id = 'g-1' WHERE id = 'm-customer';",
        )
        .expect("groups");
    assert_eq!(
        ids(&run(&idx, "budget group:customer")),
        vec![customer.as_str()]
    );
    assert_eq!(ids(&run(&idx, "budget group:g-1")), vec![customer.as_str()]);
    assert_eq!(run(&idx, "budget group:none").groups.len(), 1);
    assert_eq!(
        ids(&run(&idx, "group:\"customer calls\"")),
        vec![customer.as_str()]
    );
    let facets = idx.search_facets().expect("facets");
    assert_eq!(
        facets.groups,
        vec![ipc::SearchFacet {
            value: "Customer calls".into(),
            meetings: 1
        }]
    );
}

#[test]
fn title_and_participant_words_combine_with_spoken_words() {
    let (idx, roadmap, customer, _) = library();
    // "acme" is only in the title, "pricing" only spoken.
    let r = run(&idx, "acme pricing");
    assert_eq!(ids(&r), vec![customer.as_str()]);
    assert!(r.groups[0].hits[0].snippet_html.contains("<b>pricing</b>"));
    // Participant + spoken word.
    let r = run(&idx, "priya budget");
    assert_eq!(ids(&r), vec![roadmap.as_str()]);
    assert_eq!(r.groups[0].total, 1);
}

#[test]
fn filters_alone_list_meetings() {
    let (idx, roadmap, customer, _) = library();
    let r = run(&idx, "after:2026-11-01 before:2026-12-01");
    assert_eq!(ids(&r), vec![customer.as_str(), roadmap.as_str()]);
    let r = run(&idx, "speaker:priya");
    assert_eq!(ids(&r), vec![roadmap.as_str()]);
    assert_eq!(r.groups[0].total, 2);
    assert_eq!(r.groups[0].hits.len(), 2);
    assert!(
        r.groups[0]
            .hits
            .iter()
            .all(|h| h.speaker == "Priya Natarajan")
    );
}

#[test]
fn title_hits_rank_the_meeting_first_and_newest_order_is_available() {
    let (idx, roadmap, customer, _) = library();
    // "migration" is said in both; only one meeting is *about* the roadmap.
    let r = run(&idx, "roadmap");
    assert_eq!(ids(&r)[0], roadmap.as_str());
    assert_eq!(r.groups[0].hits[0].kind, SearchHitKind::Title);
    let req = SearchRequest {
        query: "migration",
        order: SearchOrder::Newest,
        ..Default::default()
    };
    let r = idx.search_query(&req, now(), &Utc).expect("s");
    assert_eq!(ids(&r), vec![customer.as_str(), roadmap.as_str()]);
}

#[test]
fn hits_per_meeting_are_capped_but_counted() {
    let mut idx = Index::open_memory().expect("index");
    let a = add_meeting(&mut idx, "m-a", at(11, 1), "A", App::Teams, &[]);
    let b = add_meeting(&mut idx, "m-b", at(11, 2), "B", App::Teams, &[]);
    for i in 0..20 {
        say(
            &mut idx,
            &a,
            i,
            u64::from(i) * 10,
            "Priya",
            "the widget broke again",
        );
    }
    say(&mut idx, &b, 1, 0, "Priya", "one widget");
    let r = run(&idx, "widget");
    let ga = r.groups.iter().find(|g| g.meeting.id == a).expect("a");
    assert_eq!((ga.hits.len(), ga.total), (HITS_PER_MEETING, 20));
    assert_eq!(r.hits, 21);
    // Restricted to one meeting, everything comes back, in ranking order.
    let req = SearchRequest {
        query: "widget",
        filters: SearchFilters {
            meeting_id: Some(a.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let r = idx.search_query(&req, now(), &Utc).expect("s");
    assert_eq!(r.groups[0].hits.len(), 20);
    let req = SearchRequest {
        query: "widget",
        limit: 3,
        ..Default::default()
    };
    let r = idx.search_query(&req, now(), &Utc).expect("s");
    assert_eq!(r.groups.iter().map(|g| g.hits.len()).sum::<usize>(), 3);
}

#[test]
fn meaning_search_adds_passages_keywords_miss_and_merges_the_rest() {
    let (mut idx, roadmap, _, note) = library();
    let embedder = HashEmbedder::default();
    let stats = idx.embed_pending(&embedder, 10).expect("embed");
    assert_eq!((stats.meetings, stats.remaining), (3, 0));
    assert!(idx.chunk_count(&roadmap).expect("count") >= 2);
    // Nothing to do the second time.
    assert_eq!(idx.embed_pending(&embedder, 10).expect("embed").meetings, 0);

    // No single segment has all of these words, so keywords alone find nothing...
    let q = "order lunch for the offsite venue booking";
    assert!(run(&idx, q).groups.is_empty());
    // ...but the passage is close in meaning (here: shares most words).
    let req = SearchRequest {
        query: q,
        embedder: Some(&embedder),
        ..Default::default()
    };
    let r = idx.search_query(&req, now(), &Utc).expect("s");
    assert_eq!(ids(&r)[0], note.as_str());
    let hit = &r.groups[0].hits[0];
    assert_eq!(hit.matched, SearchMatch::Semantic);
    assert!(
        hit.snippet_html.contains("<b>lunch</b>"),
        "{}",
        hit.snippet_html
    );
    assert!(r.info.expect("info").semantic);

    // A keyword hit inside a passage found by meaning is one hit, marked as found both ways.
    let req = SearchRequest {
        query: "worried about cost",
        embedder: Some(&embedder),
        ..Default::default()
    };
    let r = idx.search_query(&req, now(), &Utc).expect("s");
    let g = r
        .groups
        .iter()
        .find(|g| g.meeting.id == roadmap)
        .expect("roadmap");
    assert_eq!(g.hits.len(), 1, "{:?}", g.hits);
    assert_eq!(g.hits[0].matched, SearchMatch::Both);
    assert_eq!(g.hits[0].offset_ms, 40_000);

    // Filters apply to meaning search too.
    let req = SearchRequest {
        query: "order lunch offsite venue app:teams",
        embedder: Some(&embedder),
        ..Default::default()
    };
    assert!(
        idx.search_query(&req, now(), &Utc)
            .expect("s")
            .groups
            .iter()
            .all(|g| g.meeting.id != note)
    );
    let req = SearchRequest {
        query: "order lunch offsite -venue",
        embedder: Some(&embedder),
        ..Default::default()
    };
    assert!(
        idx.search_query(&req, now(), &Utc)
            .expect("s")
            .groups
            .is_empty()
    );
}

#[test]
fn embeddings_follow_the_transcript_and_the_model() {
    let (mut idx, roadmap, ..) = library();
    let embedder = HashEmbedder::default();
    idx.embed_pending(&embedder, 10).expect("embed");
    assert_eq!(idx.embed_pending_count(embedder.id()).expect("n"), 0);
    // New speech makes the meeting stale.
    say(
        &mut idx,
        &roadmap,
        9,
        300,
        "Dana Kim",
        "let us also revisit the hiring plan for the platform team",
    );
    idx.connection()
        .execute(
            "UPDATE meetings SET segment_count = segment_count + 1 WHERE id = 'm-roadmap'",
            [],
        )
        .expect("count");
    assert_eq!(idx.embed_pending_count(embedder.id()).expect("n"), 1);
    assert_eq!(idx.embed_pending(&embedder, 10).expect("embed").meetings, 1);
    // Another model re-embeds everything; vectors of the old model are never compared with the new query.
    assert_eq!(idx.embed_pending_count("other-model").expect("n"), 3);
    struct Other;
    impl Embedder for Other {
        fn id(&self) -> &str {
            "other-model"
        }
        fn embed(&self, texts: &[String]) -> Vec<Vec<f32>> {
            texts.iter().map(|_| vec![1.0, 0.0]).collect()
        }
    }
    let req = SearchRequest {
        query: "hiring plan platform",
        embedder: Some(&Other),
        ..Default::default()
    };
    let r = idx.search_query(&req, now(), &Utc).expect("s");
    assert!(!r.info.expect("info").semantic);
    // Deleting a meeting removes its passages.
    idx.delete_meeting(&roadmap).expect("delete");
    assert_eq!(idx.chunk_count(&roadmap).expect("count"), 0);
}

#[test]
fn on_screen_text_is_searched_when_the_index_has_it() {
    let (mut idx, roadmap, ..) = library();
    // The shape the snapshot OCR feature adds: a text column on `frames`, indexed by `frames_fts`.
    idx.connection()
        .execute_batch(
            "ALTER TABLE frames ADD COLUMN ocr_text TEXT;
             DROP TRIGGER frames_ai; DROP TRIGGER frames_ad; DROP TRIGGER frames_au; DROP TABLE frames_fts;
             CREATE VIRTUAL TABLE frames_fts USING fts5(window_title, ocr_text, meeting_id UNINDEXED,
               content='frames', content_rowid='rowid', tokenize='unicode61 remove_diacritics 2');
             UPDATE frames SET ocr_text = 'Rollout timeline: pilot in February, general availability in April'
               WHERE meeting_id = 'm-roadmap';
             INSERT INTO frames_fts(frames_fts) VALUES ('rebuild');",
        )
        .expect("ocr");
    let r = run(&idx, "pilot february");
    assert_eq!(ids(&r), vec![roadmap.as_str()]);
    let hit = &r.groups[0].hits[0];
    assert_eq!(hit.kind, SearchHitKind::Frame);
    assert!(
        hit.snippet_html.contains("<b>pilot</b>"),
        "{}",
        hit.snippet_html
    );
    assert_eq!(
        r.groups[0].hits.len(),
        1,
        "two snapshots of one slide are one hit"
    );

    let embedder = HashEmbedder::default();
    idx.embed_pending(&embedder, 10).expect("embed");
    let req = SearchRequest {
        query: "general availability rollout in:screen",
        embedder: Some(&embedder),
        ..Default::default()
    };
    let r = idx.search_query(&req, now(), &Utc).expect("s");
    let hit = &r.groups[0].hits[0];
    assert_eq!(
        (hit.kind, hit.frame_file.as_deref()),
        (SearchHitKind::Frame, Some("frame-000000020.jpg"))
    );
}

#[test]
fn facets_list_named_speakers_and_apps() {
    let (idx, ..) = library();
    let f = idx.search_facets().expect("facets");
    let names: Vec<&str> = f.speakers.iter().map(|s| s.value.as_str()).collect();
    assert!(names.contains(&"Priya Natarajan") && names.contains(&"Sam Ortiz"));
    assert_eq!(
        f.apps[0],
        ipc::SearchFacet {
            value: "teams".into(),
            meetings: 2
        }
    );
    assert!(f.groups.is_empty());
}

#[test]
fn read_only_index_without_passages_still_searches() {
    let d = tempfile::tempdir().expect("tmp");
    let path = Utf8Path::from_path(d.path())
        .expect("utf8")
        .join("meetings.sqlite");
    {
        let mut rw = Index::open_rw(&path).expect("rw");
        let id = add_meeting(&mut rw, "m-x", at(11, 1), "X", App::Teams, &[]);
        say(&mut rw, &id, 1, 0, "Priya", "the widget broke again");
        rw.connection()
            .execute_batch("DROP TABLE search_chunks; DROP TABLE search_embed_state;")
            .expect("drop");
    }
    let ro = Index::open_ro(&path).expect("ro");
    assert!(!ro.has_semantic_tables());
    let embedder = HashEmbedder::default();
    let req = SearchRequest {
        query: "widget",
        embedder: Some(&embedder),
        ..Default::default()
    };
    assert_eq!(ro.search_query(&req, now(), &Utc).expect("s").hits, 1);
}
