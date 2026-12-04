//! Tests of paging, filters, the size budget, previews and the five newer tools, against the fixture root.

use mt_core::fixture_builder::FIXTURE_ID;
use rmcp::model::{CallToolResult, ErrorCode};

use crate::extra::{
    FindMentionsParams, GetRecentActivityParams, GetTranscriptContextParams, ListSpeakersParams,
    Matcher, MentionKind, contains_phrase, normalise,
};
use crate::tools::tests::{add_folder_meeting, fixture, text_of};
use crate::tools::{
    FrameSize, GetFrameParams, GetFramesParams, GetMeetingParams, ListMeetingsParams, McpMeeting,
    McpOutline, MeetingFormat, SearchTranscriptsParams,
};

fn images_of(r: &CallToolResult) -> Vec<Vec<u8>> {
    use base64::Engine as _;
    r.content
        .iter()
        .filter_map(|c| c.as_image())
        .map(|i| {
            base64::engine::general_purpose::STANDARD
                .decode(&i.data)
                .expect("base64")
        })
        .collect()
}

fn structured<T: serde::de::DeserializeOwned>(r: &CallToolResult) -> T {
    serde_json::from_value(r.structured_content.clone().expect("structured content"))
        .expect("shape")
}

#[tokio::test]
async fn list_meetings_pages_with_a_cursor_and_filters_by_participant() {
    let (_d, root, server) = fixture();
    add_folder_meeting(
        &root,
        "2026-11-02T09-00-00Z-aaaaaa",
        "Engine review",
        "2026-11-02T09:00:00Z",
    );
    add_folder_meeting(
        &root,
        "2026-11-03T09-00-00Z-bbbbbb",
        "Engine retro",
        "2026-11-03T09:00:00Z",
    );
    add_folder_meeting(
        &root,
        "2026-11-04T09-00-00Z-cccccc",
        "Engine plan",
        "2026-11-04T09:00:00Z",
    );
    let page = |cursor: Option<String>| ListMeetingsParams {
        limit: Some(2),
        cursor,
        ..Default::default()
    };
    let p1 = server.list_meetings(page(None)).await.expect("page 1");
    assert_eq!(p1.total, 4);
    assert_eq!(p1.items.len(), 2);
    assert_eq!(p1.items[0].title.as_deref(), Some("Engine plan"));
    assert!(!p1.timezone.is_empty());
    let local = chrono::DateTime::parse_from_rfc3339(&p1.items[0].started_at_local).expect("local");
    assert_eq!(local.with_timezone(&chrono::Utc), p1.items[0].started_at);
    let p2 = server
        .list_meetings(page(p1.next_cursor.clone()))
        .await
        .expect("page 2");
    assert_eq!(p2.items.len(), 2);
    assert_eq!(p2.items[1].id.as_str(), FIXTURE_ID);
    assert_eq!(p2.next_cursor, None);
    let mut seen: Vec<&str> = p1
        .items
        .iter()
        .chain(&p2.items)
        .map(|m| m.id.as_str())
        .collect();
    seen.dedup();
    assert_eq!(seen.len(), 4);

    let with = |name: &str| ListMeetingsParams {
        participant: Some(name.to_owned()),
        ..Default::default()
    };
    assert_eq!(
        server.list_meetings(with("ada")).await.expect("ada").total,
        3
    );
    let priya = server
        .list_meetings(with("natarajan priya"))
        .await
        .expect("priya");
    assert_eq!(priya.total, 1);
    assert_eq!(priya.items[0].id.as_str(), FIXTURE_ID);
    assert_eq!(
        server
            .list_meetings(with("nobody"))
            .await
            .expect("none")
            .total,
        0
    );

    let bad = ListMeetingsParams {
        cursor: Some("not-a-cursor".to_owned()),
        ..Default::default()
    };
    let e = server.list_meetings(bad).await.expect_err("bad cursor");
    assert_eq!(e.code, ErrorCode::INVALID_PARAMS);
}

#[tokio::test]
async fn get_meeting_filters_by_speaker() {
    let (_d, _root, server) = fixture();
    let r = server
        .get_meeting(GetMeetingParams {
            id: FIXTURE_ID.to_owned(),
            speaker: Some("tom".to_owned()),
            ..Default::default()
        })
        .await
        .expect("speaker");
    let md = text_of(&r);
    assert!(md.contains("They promised comments by Friday."), "{md}");
    assert!(!md.contains("Morning everyone"), "{md}");
    assert!(
        md.contains("**Speaker filter:** only lines by speakers matching \"tom\""),
        "{md}"
    );

    let r = server
        .get_meeting(GetMeetingParams {
            id: FIXTURE_ID.to_owned(),
            speaker: Some("zebedee".to_owned()),
            ..Default::default()
        })
        .await
        .expect("unknown speaker is a tool error");
    assert_eq!(r.is_error, Some(true));
    let msg = text_of(&r);
    assert!(
        msg.contains("Priya Natarajan") && msg.contains("Tom Reilly"),
        "{msg}"
    );
}

#[tokio::test]
async fn get_meeting_budget_cuts_at_a_turn_and_the_pieces_add_up() {
    let (_d, _root, server) = fixture();
    let whole: McpMeeting = structured(
        &server
            .get_meeting(GetMeetingParams {
                id: FIXTURE_ID.to_owned(),
                format: Some(MeetingFormat::Json),
                ..Default::default()
            })
            .await
            .expect("whole"),
    );
    assert_eq!(whole.next_from_ms, None);

    let mut from_ms = None;
    let mut collected = Vec::new();
    let mut calls = 0;
    loop {
        let part: McpMeeting = structured(
            &server
                .get_meeting(GetMeetingParams {
                    id: FIXTURE_ID.to_owned(),
                    format: Some(MeetingFormat::Json),
                    from_ms,
                    max_chars: Some(500),
                    ..Default::default()
                })
                .await
                .expect("part"),
        );
        let chars: usize = part.segments.iter().map(|s| s.text.chars().count()).sum();
        assert!(chars <= 500, "{chars}");
        collected.extend(part.segments);
        calls += 1;
        match part.next_from_ms {
            Some(next) => from_ms = Some(next),
            None => break,
        }
        assert!(calls < 50, "no progress");
    }
    assert!(calls > 1, "the fixture is longer than 500 characters");
    assert_eq!(collected, whole.segments);

    let md = text_of(
        &server
            .get_meeting(GetMeetingParams {
                id: FIXTURE_ID.to_owned(),
                max_chars: Some(500),
                ..Default::default()
            })
            .await
            .expect("markdown"),
    );
    assert!(md.contains("**Truncated:**"), "{md}");
    assert!(md.contains("call get_meeting with from_ms="), "{md}");
    assert!(!md.contains("Thanks all, talk soon."), "{md}");
}

#[tokio::test]
async fn get_meeting_outline_has_sections_without_the_text() {
    let (_d, _root, server) = fixture();
    let r = server
        .get_meeting(GetMeetingParams {
            id: FIXTURE_ID.to_owned(),
            format: Some(MeetingFormat::Outline),
            ..Default::default()
        })
        .await
        .expect("outline");
    let o: McpOutline = structured(&r);
    assert_eq!(o.frames.len(), 5);
    assert!(o.sections.len() >= 5, "{}", o.sections.len());
    assert_eq!(
        o.sections
            .iter()
            .map(|s| u64::from(s.segments))
            .sum::<u64>(),
        o.segment_count
    );
    assert_eq!(
        o.sections.iter().map(|s| s.chars).sum::<u64>(),
        o.char_count
    );
    assert_eq!(o.sections[0].from_ms, 0);
    assert_eq!(o.sections[0].span, "00:00–01:00");
    assert!(o.sections[0].opening_words.starts_with("Morning everyone"));
    assert!(
        o.sections[0]
            .speakers
            .contains(&"Priya Natarajan".to_owned())
    );
    assert!(o.word_count > 100);
    assert!(!text_of(&r).contains("rollback trigger"));
}

#[tokio::test]
async fn search_adds_context_and_filters_by_speaker_and_meeting() {
    let (_d, root, server) = fixture();
    let hits = server
        .search_transcripts(SearchTranscriptsParams {
            query: "rollback".to_owned(),
            context_lines: Some(1),
            ..Default::default()
        })
        .await
        .expect("context");
    assert_eq!(hits.total, 1);
    let h = &hits.items[0];
    assert_eq!(h.mm_ss, "07:25");
    assert_eq!(h.context_before.len(), 1);
    assert_eq!(
        h.context_before[0].text,
        "And we keep the old path warm for a week."
    );
    assert_eq!(
        h.context_after[0].text,
        "Error rate above two percent for ten minutes."
    );

    let by = |speaker: &str| SearchTranscriptsParams {
        query: "launch".to_owned(),
        speaker: Some(speaker.to_owned()),
        limit: Some(100),
        ..Default::default()
    };
    let all = server
        .search_transcripts(SearchTranscriptsParams {
            query: "launch".to_owned(),
            limit: Some(100),
            ..Default::default()
        })
        .await
        .expect("all");
    let me = server.search_transcripts(by("me")).await.expect("me");
    assert!(me.total >= 1 && me.total < all.total);
    assert!(me.items.iter().all(|h| h.speaker == "Me"));

    add_folder_meeting(
        &root,
        "2026-11-02T09-00-00Z-aaaaaa",
        "Engine review",
        "2026-11-02T09:00:00Z",
    );
    let in_meeting = |id: &str| SearchTranscriptsParams {
        query: "launch".to_owned(),
        meeting_id: Some(id.to_owned()),
        limit: Some(100),
        ..Default::default()
    };
    let one = server
        .search_transcripts(in_meeting("2026-11-02T09-00-00Z-aaaaaa"))
        .await
        .expect("one meeting");
    assert_eq!(one.total, 1);
    let e = server
        .search_transcripts(in_meeting("2026-01-01T00-00-00Z-zzzzzz"))
        .await
        .expect_err("unknown meeting");
    assert_eq!(e.code, ErrorCode::RESOURCE_NOT_FOUND);

    // Walk every hit one at a time.
    let mut cursor = None;
    let mut seen = Vec::new();
    loop {
        let page = server
            .search_transcripts(SearchTranscriptsParams {
                query: "launch".to_owned(),
                limit: Some(1),
                cursor,
                ..Default::default()
            })
            .await
            .expect("page");
        seen.extend(page.items);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    let total = server
        .search_transcripts(SearchTranscriptsParams {
            query: "launch".to_owned(),
            limit: Some(100),
            ..Default::default()
        })
        .await
        .expect("total");
    assert_eq!(seen, total.items);
}

#[tokio::test]
async fn frames_page_and_previews() {
    let (_d, _root, server) = fixture();
    let (p1, none) = server
        .get_frames_page(GetFramesParams {
            id: FIXTURE_ID.to_owned(),
            limit: Some(2),
            ..Default::default()
        })
        .await
        .expect("page 1");
    assert!(none.is_empty());
    assert_eq!((p1.items.len(), p1.total), (2, 5));
    let (p2, _) = server
        .get_frames_page(GetFramesParams {
            id: FIXTURE_ID.to_owned(),
            limit: Some(10),
            cursor: p1.next_cursor,
            ..Default::default()
        })
        .await
        .expect("page 2");
    assert_eq!(
        p2.items.iter().map(|f| f.index).collect::<Vec<_>>(),
        [2, 3, 4]
    );
    assert_eq!(p2.next_cursor, None);

    let r = server
        .get_frames(GetFramesParams {
            id: FIXTURE_ID.to_owned(),
            previews: Some(true),
            ..Default::default()
        })
        .await
        .expect("previews");
    let images = images_of(&r);
    assert_eq!(images.len(), 5);
    for jpeg in &images {
        let img = image::load_from_memory(jpeg).expect("jpeg");
        assert!(img.width() <= 512);
    }
    let page: crate::tools::FramesPage = structured(&r);
    assert_eq!(page.preview_indexes, [0, 1, 2, 3, 4]);

    let full = images_of(
        &server
            .get_frame(GetFrameParams {
                id: FIXTURE_ID.to_owned(),
                frame: 1,
                ..Default::default()
            })
            .await
            .expect("full"),
    );
    let small = images_of(
        &server
            .get_frame(GetFrameParams {
                id: FIXTURE_ID.to_owned(),
                frame: 1,
                size: Some(FrameSize::Preview),
            })
            .await
            .expect("preview"),
    );
    let (full, small) = (
        image::load_from_memory(&full[0]).expect("full"),
        image::load_from_memory(&small[0]).expect("small"),
    );
    // Fixture frames are 320 px wide: a preview never enlarges (images.rs tests the downscale).
    assert_eq!(
        (small.width(), small.height()),
        (full.width(), full.height())
    );
}

#[test]
fn spread_picks_evenly() {
    assert_eq!(crate::tools::spread(3, 12), [0, 1, 2]);
    let picked = crate::tools::spread(100, 12);
    assert_eq!(picked.len(), 12);
    assert_eq!(picked[0], 0);
    assert!(picked.windows(2).all(|w| w[1] > w[0]));
}

#[tokio::test]
async fn transcript_context_reads_around_a_moment() {
    let (_d, _root, server) = fixture();
    let r = server
        .get_transcript_context(GetTranscriptContextParams {
            id: FIXTURE_ID.to_owned(),
            offset_ms: 82_000,
            before_s: Some(10),
            after_s: Some(10),
            include_snapshot: Some(true),
        })
        .await
        .expect("context");
    let md = text_of(&r);
    assert!(
        md.contains("The vendor contract is still with legal."),
        "{md}"
    );
    assert!(md.contains("They promised comments by Friday."), "{md}");
    assert!(md.contains("What happens if Friday slips?"), "{md}");
    assert!(!md.contains("Morning everyone"), "{md}");
    assert!(!md.contains("Let's not plan for that yet."), "{md}");
    assert!(md.contains("On screen at 01:22"), "{md}");
    assert_eq!(images_of(&r).len(), 1);

    let r = server
        .get_transcript_context(GetTranscriptContextParams {
            id: "2026-01-01T00-00-00Z-zzzzzz".to_owned(),
            offset_ms: 0,
            ..Default::default()
        })
        .await
        .expect("tool error");
    assert_eq!(r.is_error, Some(true));
}

#[tokio::test]
async fn list_speakers_counts_people_across_meetings() {
    let (_d, root, server) = fixture();
    add_folder_meeting(
        &root,
        "2026-11-02T09-00-00Z-aaaaaa",
        "Engine review",
        "2026-11-02T09:00:00Z",
    );
    add_folder_meeting(
        &root,
        "2026-11-03T09-00-00Z-bbbbbb",
        "Engine retro",
        "2026-11-03T09:00:00Z",
    );
    let all = server
        .list_speakers(ListSpeakersParams::default())
        .await
        .expect("all");
    assert_eq!(all.meetings_scanned, 3);
    let names: Vec<&str> = all.items.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names[0], "Me", "{names:?}");
    assert!(
        names.contains(&"Priya Natarajan") && names.contains(&"Tom Reilly"),
        "{names:?}"
    );
    assert!(names.contains(&"Ada Lovelace"), "{names:?}");
    assert!(
        !names.iter().any(|n| n.starts_with("Speaker ")),
        "{names:?}"
    );
    let me = &all.items[0];
    assert_eq!((me.meetings, me.meetings_spoken), (3, 3));
    assert_eq!(me.last_meeting_title.as_deref(), Some("Engine retro"));
    assert_eq!(me.first_seen.to_rfc3339(), "2026-10-31T14:02:11.412+00:00");
    let ada = all
        .items
        .iter()
        .find(|p| p.name == "Ada Lovelace")
        .expect("ada");
    assert_eq!(
        (ada.meetings, ada.meetings_spoken, ada.speech_ms),
        (2, 0, 0)
    );

    let unnamed = server
        .list_speakers(ListSpeakersParams {
            include_unnamed: Some(true),
            ..Default::default()
        })
        .await
        .expect("unnamed");
    assert!(unnamed.items.iter().any(|p| p.name.starts_with("Speaker ")));

    let priya = server
        .list_speakers(ListSpeakersParams {
            query: Some("priya".to_owned()),
            ..Default::default()
        })
        .await
        .expect("query");
    assert_eq!(priya.total, 1);
    assert!(priya.items[0].speech_ms > 0);

    let later = server
        .list_speakers(ListSpeakersParams {
            from: Some("2026-11-01T00:00:00Z".to_owned()),
            ..Default::default()
        })
        .await
        .expect("range");
    assert!(!later.items.iter().any(|p| p.name == "Tom Reilly"));
}

#[test]
fn phrases_match_whole_words_only() {
    let hay = normalise("That is undue, but I’ll do it. Residue? Due on Friday");
    assert!(contains_phrase(&hay, "i'll"));
    assert!(contains_phrase(&hay, "due on"));
    assert!(!contains_phrase(&normalise("undue residue"), "due"));
    assert!(contains_phrase(&normalise("It is due."), "due"));
    assert!(!contains_phrase(&hay, ""));
    assert!(contains_phrase(&normalise("tbd"), "tbd"));
    assert!(!contains_phrase(&normalise("we shall see"), "we'll"));
}

#[test]
fn matcher_defaults_and_custom_phrases() {
    let all = Matcher::new(None, None).expect("defaults");
    let (kinds, matched) = all
        .find("Okay, I'll fold that into the contract thread.")
        .expect("hit");
    assert_eq!(kinds, [MentionKind::Commitment]);
    assert_eq!(matched, ["i'll"]);
    let (kinds, _) = all.find("Can you send it by Friday?").expect("hit");
    assert_eq!(
        kinds,
        [
            MentionKind::Request,
            MentionKind::Deadline,
            MentionKind::Question
        ]
    );
    assert!(
        all.find("The red boxes are the items that block the launch.")
            .is_none()
    );

    let custom = Matcher::new(None, Some(vec![" Runbook ".to_owned()])).expect("custom");
    assert!(
        custom.find("I'll do it").is_none(),
        "built-ins are off with only phrases"
    );
    let (kinds, matched) = custom.find("Support asked for a runbook.").expect("hit");
    assert_eq!(
        (kinds, matched),
        (vec![MentionKind::Custom], vec!["runbook".to_owned()])
    );

    let both = Matcher::new(
        Some(vec![MentionKind::Deadline]),
        Some(vec!["runbook".to_owned()]),
    )
    .expect("both");
    assert!(
        both.find("Draft is due next Wednesday? no: due date is set")
            .is_some()
    );
    assert!(Matcher::new(Some(vec![MentionKind::Custom]), None).is_err());
}

#[tokio::test]
async fn find_mentions_returns_lines_verbatim_with_context() {
    let (_d, _root, server) = fixture();
    let in_fixture = |kinds: Vec<MentionKind>| FindMentionsParams {
        meeting_id: Some(FIXTURE_ID.to_owned()),
        kinds: Some(kinds),
        ..Default::default()
    };
    let deadlines = server
        .find_mentions(in_fixture(vec![MentionKind::Deadline]))
        .await
        .expect("deadlines");
    let texts: Vec<&str> = deadlines.items.iter().map(|m| m.text.as_str()).collect();
    assert!(
        texts.contains(&"They promised comments by Friday."),
        "{texts:?}"
    );
    assert_eq!(deadlines.meetings_scanned, 1);
    let friday = deadlines
        .items
        .iter()
        .find(|m| m.text.starts_with("They promised"))
        .expect("friday");
    assert_eq!(friday.speaker, "Tom Reilly");
    assert_eq!(friday.mm_ss, "01:22");
    assert_eq!(friday.matched, ["by friday"]);
    assert_eq!(
        friday.context_before[0].text,
        "The vendor contract is still with legal."
    );
    assert_eq!(
        friday.context_after[0].text,
        "What happens if Friday slips?"
    );

    let mine = server
        .find_mentions(FindMentionsParams {
            meeting_id: Some(FIXTURE_ID.to_owned()),
            speaker: Some("me".to_owned()),
            kinds: Some(vec![MentionKind::Question]),
            context_lines: Some(0),
            ..Default::default()
        })
        .await
        .expect("mine");
    assert!(mine.total >= 3, "{}", mine.total);
    assert!(
        mine.items
            .iter()
            .all(|m| m.speaker == "Me" && m.context_before.is_empty())
    );

    let custom = server
        .find_mentions(FindMentionsParams {
            meeting_id: Some(FIXTURE_ID.to_owned()),
            phrases: Some(vec!["runbook".to_owned()]),
            ..Default::default()
        })
        .await
        .expect("custom");
    assert_eq!(custom.total, 1);
    assert_eq!(custom.items[0].kinds, [MentionKind::Custom]);

    // Without a meeting or a range only the last 7 days are read; the fixture is older.
    let recent = server
        .find_mentions(FindMentionsParams::default())
        .await
        .expect("recent");
    assert_eq!((recent.total, recent.meetings_scanned), (0, 0));
    let ranged = server
        .find_mentions(FindMentionsParams {
            from: Some("2026-10-01".to_owned()),
            to: Some("2026-11-01".to_owned()),
            limit: Some(3),
            ..Default::default()
        })
        .await
        .expect("ranged");
    assert_eq!(ranged.items.len(), 3);
    assert!(ranged.total > 3 && ranged.next_cursor.is_some());
    assert!(!ranged.scan_capped);

    let e = server
        .find_mentions(FindMentionsParams {
            meeting_id: Some("2026-01-01T00-00-00Z-zzzzzz".to_owned()),
            ..Default::default()
        })
        .await
        .expect_err("unknown meeting");
    assert_eq!(e.code, ErrorCode::RESOURCE_NOT_FOUND);
}

#[tokio::test]
async fn recent_activity_separates_recording_from_finished() {
    let (_d, root, server) = fixture();
    let quiet = server
        .get_recent_activity(GetRecentActivityParams::default())
        .await
        .expect("quiet");
    assert!(quiet.recording.is_empty() && quiet.finished.is_empty());
    assert!(!quiet.timezone.is_empty());

    // A folder without an end time that was written just now is a meeting in progress.
    let now = chrono::Utc::now();
    let id = format!("{}-live01", now.format("%Y-%m-%dT%H-%M-%SZ"));
    add_folder_meeting(&root, &id, "Standup", &now.to_rfc3339());
    let a = server
        .get_recent_activity(GetRecentActivityParams {
            since: Some("2026-10-31".to_owned()),
            ..Default::default()
        })
        .await
        .expect("activity");
    assert_eq!(a.recording.len(), 1);
    assert_eq!(a.recording[0].title.as_deref(), Some("Standup"));
    assert_eq!(a.finished.len(), 1);
    assert_eq!(a.finished[0].id.as_str(), FIXTURE_ID);
    assert!(a.unfinished.is_empty());

    let e = server
        .get_recent_activity(GetRecentActivityParams {
            since: Some("a while ago".to_owned()),
            ..Default::default()
        })
        .await
        .expect_err("bad since");
    assert_eq!(e.code, ErrorCode::INVALID_PARAMS);
}

#[tokio::test]
async fn status_reports_the_root_and_the_index() {
    let (_d, root, server) = fixture();
    let s = server.get_status().await.expect("status");
    assert!(s.ok, "{s:?}");
    assert_eq!(s.root, root.as_str());
    assert_eq!(s.meetings, 1);
    assert_eq!(s.index, "ok");
    assert_eq!(s.version, env!("CARGO_PKG_VERSION"));
    assert!(s.newest_meeting_started_at.is_some());

    std::fs::remove_file(root.join("meetings.sqlite")).expect("remove index");
    let server = crate::server::MeetingsServer::open(root.clone()).expect("open");
    let s = server.get_status().await.expect("status");
    assert_eq!((s.ok, s.index.as_str(), s.meetings), (true, "missing", 1));
}

#[test]
fn local_dates_are_read_in_the_given_zone() {
    use crate::tools::parse_bound_in;
    let nyc = chrono::FixedOffset::west_opt(5 * 3600).expect("offset");
    let t = parse_bound_in("from", "2026-12-03", false, &nyc).expect("date");
    assert_eq!(t.to_rfc3339(), "2026-12-03T05:00:00+00:00");
    let t = parse_bound_in("to", "2026-12-03", true, &nyc).expect("end of day");
    assert_eq!(t.to_rfc3339(), "2026-12-04T05:00:00+00:00");
    let t = parse_bound_in("from", "2026-12-03T09:30", false, &nyc).expect("naive");
    assert_eq!(t.to_rfc3339(), "2026-12-03T14:30:00+00:00");
    let t = parse_bound_in("from", "2026-12-03T09:30:00Z", false, &nyc).expect("explicit");
    assert_eq!(t.to_rfc3339(), "2026-12-03T09:30:00+00:00");
}
