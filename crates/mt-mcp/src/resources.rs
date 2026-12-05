//! `meeting://{id}/transcript.md` and `meeting://{id}/frames/{n}.jpg` (BACKEND-SPEC 1.4 resources).
//!
//! `transcript.md` is the meeting's markdown exactly as the app writes it (rendered fresh while a meeting is still
//! being recorded). Its image links are relative (`frames/frame-000061230.jpg`); resolved against the transcript's
//! URI they become `meeting://<id>/frames/frame-000061230.jpg`, which this module also serves, so every link in the
//! document is readable.
//!
//! Beyond the two templates of the spec: `meeting://latest/transcript.md` (the newest meeting, so "my last meeting"
//! needs no lookup), `meeting://today` (today's meetings as a linked list), `meeting://{id}/outline.json` (who spoke
//! when, without the text) and `meeting://{id}/frames/{n}.preview.jpg` (a 512 px snapshot). `resources/list` is
//! paged with the same cursors as the tools.

use base64::Engine as _;
use mt_core::ids::MeetingId;
use mt_core::store::layout::{FRAME_FILE_EXT, FRAME_FILE_PREFIX};
use rmcp::ErrorData;
use rmcp::model::{
    CacheScope, ListResourceTemplatesResult, ListResourcesResult, ReadResourceResult, Resource,
    ResourceContents, ResourceTemplate,
};

use crate::catalog::{Catalog, ListFilter, MAX_FRAME_BYTES};
use crate::paging::paginate;
use crate::server::MeetingsServer;
use crate::tools::{JPEG_MIME, McpMeetingSummary};

pub const SCHEME: &str = "meeting://";
/// Resources per `resources/list` page.
pub const LIST_PAGE: usize = 100;
pub const TEMPLATE_TRANSCRIPT: &str = "meeting://{id}/transcript.md";
pub const TEMPLATE_FRAME: &str = "meeting://{id}/frames/{n}.jpg";
pub const TEMPLATE_FRAME_PREVIEW: &str = "meeting://{id}/frames/{n}.preview.jpg";
pub const TEMPLATE_OUTLINE: &str = "meeting://{id}/outline.json";
pub const URI_LATEST: &str = "meeting://latest/transcript.md";
pub const URI_TODAY: &str = "meeting://today";
pub const JSON_MIME: &str = "application/json";
/// How long a client may reuse a list or a read before asking again (a meeting may be growing).
pub const TTL_MS: u64 = 5_000;
/// MIME type of `transcript.md`.
pub const MARKDOWN_MIME: &str = "text/markdown";

/// A parsed `meeting://` URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceRef {
    /// `meeting://<id>/transcript.md`
    TranscriptMd(MeetingId),
    /// `meeting://<id>/frames/<n>.jpg` (`n` = index in `get_frames`)
    FrameJpg(MeetingId, u32),
    /// `meeting://<id>/frames/frame-<offset9>.jpg`: a relative image link of `transcript.md`, by file name.
    FrameFile(MeetingId, String),
    /// `meeting://<id>/frames/<n>.preview.jpg`
    FramePreview(MeetingId, u32),
    /// `meeting://<id>/outline.json`
    Outline(MeetingId),
    /// `meeting://latest/transcript.md`
    LatestTranscript,
    /// `meeting://today`
    Today,
}

/// `meeting://<id>/transcript.md` for `id`.
pub fn transcript_uri(id: &MeetingId) -> String {
    format!("{SCHEME}{id}/transcript.md")
}

/// `meeting://<id>/frames/<n>.jpg` for frame index `n`.
pub fn frame_uri(id: &MeetingId, n: usize) -> String {
    format!("{SCHEME}{id}/frames/{n}.jpg")
}

/// Hand-written matcher: `meeting://` prefix, split on `/`.
///
/// Accepts exactly `<id>/transcript.md`, `<id>/frames/<n>.jpg` (decimal `n`, no sign, no leading `+`) and
/// `<id>/frames/frame-<digits>.jpg`; the id must parse as a `MeetingId` (which rejects traversal). A query string or
/// fragment, an empty segment or any other shape is `None`.
pub fn parse_uri(uri: &str) -> Option<ResourceRef> {
    match uri {
        URI_LATEST => return Some(ResourceRef::LatestTranscript),
        URI_TODAY => return Some(ResourceRef::Today),
        _ => {}
    }
    let rest = uri.strip_prefix(SCHEME)?;
    let parts: Vec<&str> = rest.split('/').collect();
    let id = MeetingId::parse(parts.first()?).ok()?;
    if id.is_test() {
        return None;
    }
    match parts.as_slice() {
        [_, "transcript.md"] => Some(ResourceRef::TranscriptMd(id)),
        [_, "outline.json"] => Some(ResourceRef::Outline(id)),
        [_, "frames", file] => {
            let stem = file.strip_suffix(FRAME_FILE_EXT)?;
            if let Some(n) = stem.strip_suffix(".preview") {
                let digits_ok = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
                return digits_ok
                    .then(|| n.parse::<u32>().ok())
                    .flatten()
                    .map(|n| ResourceRef::FramePreview(id, n));
            }
            if let Some(offset) = stem.strip_prefix(FRAME_FILE_PREFIX) {
                let digits_ok = !offset.is_empty() && offset.bytes().all(|b| b.is_ascii_digit());
                return digits_ok.then(|| ResourceRef::FrameFile(id, (*file).to_owned()));
            }
            if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            stem.parse::<u32>()
                .ok()
                .map(|n| ResourceRef::FrameJpg(id, n))
        }
        _ => None,
    }
}

/// Maps a caller error (unknown meeting, bad frame) to `resource_not_found`; others stay as they are.
fn as_resource_error(uri: &str, e: ErrorData) -> ErrorData {
    if crate::tools::is_caller_error(&e) {
        ErrorData::resource_not_found(
            format!("{uri}: {}", e.message),
            Some(serde_json::json!({ "uri": uri })),
        )
    } else {
        e
    }
}

impl MeetingsServer {
    /// One page of resources: `meeting://latest/transcript.md` and `meeting://today` first (when there is at least
    /// one meeting), then every meeting's `transcript.md`, newest first (`text/markdown`, `with_size`).
    pub async fn list_resources_impl(
        &self,
        cursor: Option<String>,
    ) -> Result<ListResourcesResult, rmcp::ErrorData> {
        let (resources, next_cursor) = self
            .blocking(move |c| {
                let meetings = c.list(&ListFilter {
                    limit: usize::MAX,
                    ..Default::default()
                })?;
                let mut all: Vec<Resource> = Vec::with_capacity(meetings.len() + 2);
                if let Some(newest) = meetings.first() {
                    all.push(
                        Resource::new(URI_LATEST, "latest-meeting")
                            .with_title("Latest meeting")
                            .with_description(format!(
                                "Transcript of the most recent meeting (now: {})",
                                describe(newest)
                            ))
                            .with_mime_type(MARKDOWN_MIME),
                    );
                    all.push(
                        Resource::new(URI_TODAY, "meetings-today")
                            .with_title("Today's meetings")
                            .with_description(
                                "Meetings recorded today (this Mac's local date), with links to their transcripts",
                            )
                            .with_mime_type(MARKDOWN_MIME),
                    );
                }
                all.extend(meetings.iter().map(|m| {
                    let title = display_title(m);
                    let when = m.started_at.format("%Y-%m-%d %H:%M UTC");
                    let mut r = Resource::new(transcript_uri(&m.id), m.id.as_str())
                        .with_title(format!("{title} — {when}"))
                        .with_description(format!("Transcript of {}", describe(m)))
                        .with_mime_type(MARKDOWN_MIME);
                    if let Some(size) = c.transcript_md_size(&c.meetings_dir().join(m.id.as_str()))
                    {
                        r = r.with_size(size);
                    }
                    r
                }));
                let page = paginate(all, cursor.as_deref(), LIST_PAGE, "resources", |r| {
                    r.uri.clone()
                })?;
                Ok((page.items, page.next_cursor))
            })
            .await?;
        tracing::debug!(
            count = resources.len(),
            more = next_cursor.is_some(),
            "resources/list"
        );
        let mut result = ListResourcesResult::with_all_items(resources)
            .with_ttl_ms(TTL_MS)
            .with_cache_scope(CacheScope::Private);
        result.next_cursor = next_cursor;
        Ok(result)
    }

    /// The `meeting://` templates.
    pub async fn list_resource_templates_impl(
        &self,
    ) -> Result<ListResourceTemplatesResult, rmcp::ErrorData> {
        Ok(ListResourceTemplatesResult::with_all_items(vec![
            ResourceTemplate::new(TEMPLATE_TRANSCRIPT, "meeting-transcript")
                .with_title("Meeting transcript")
                .with_description(
                    "A meeting's transcript as markdown: header (title, time, participants), speaker paragraphs \
                     stamped [mm:ss], and image links to the screen snapshots. {id} is a meeting id from \
                     list_meetings.",
                )
                .with_mime_type(MARKDOWN_MIME),
            ResourceTemplate::new(TEMPLATE_FRAME, "meeting-frame")
                .with_title("Meeting screen snapshot")
                .with_description(
                    "One screen snapshot of a meeting as a JPEG. {n} is the frame index from get_frames.",
                )
                .with_mime_type(JPEG_MIME),
            ResourceTemplate::new(TEMPLATE_FRAME_PREVIEW, "meeting-frame-preview")
                .with_title("Meeting screen snapshot (small)")
                .with_description(
                    "The same snapshot scaled to 512 px wide, about 30 KB: enough to tell slides apart.",
                )
                .with_mime_type(JPEG_MIME),
            ResourceTemplate::new(TEMPLATE_OUTLINE, "meeting-outline")
                .with_title("Meeting outline")
                .with_description(
                    "Who spoke when in a meeting, as JSON: speakers with talk time, snapshot times and a table of \
                     sections with their speakers and size. No transcript text beyond each section's opening words.",
                )
                .with_mime_type(JSON_MIME),
        ])
        .with_ttl_ms(60_000)
        .with_cache_scope(CacheScope::Private))
    }

    /// Reads a `meeting://` resource. An unknown URI, meeting or frame is a `resource_not_found` error.
    pub async fn read_resource_impl(
        &self,
        uri: &str,
    ) -> Result<ReadResourceResult, rmcp::ErrorData> {
        let Some(r) = parse_uri(uri) else {
            return Err(ErrorData::resource_not_found(
                format!(
                    "unknown resource {uri}; expected {TEMPLATE_TRANSCRIPT}, {TEMPLATE_OUTLINE}, {TEMPLATE_FRAME}, {TEMPLATE_FRAME_PREVIEW}, {URI_LATEST} or {URI_TODAY}"
                ),
                Some(serde_json::json!({ "uri": uri })),
            ));
        };
        let owned_uri = uri.to_owned();
        let contents = self
            .blocking(move |c| match r {
                ResourceRef::TranscriptMd(id) => {
                    let md = c.transcript_md(id.as_str())?;
                    Ok(ResourceContents::text(md, owned_uri).with_mime_type(MARKDOWN_MIME))
                }
                ResourceRef::FrameJpg(id, n) => {
                    let (_, _, bytes, _) = c.frame_jpeg(id.as_str(), n)?;
                    Ok(jpeg_contents(&bytes, owned_uri))
                }
                ResourceRef::FramePreview(id, n) => {
                    let (_, _, bytes, _) = c.frame_jpeg(id.as_str(), n)?;
                    let small = crate::images::preview_jpeg(&bytes).unwrap_or(bytes);
                    Ok(jpeg_contents(&small, owned_uri))
                }
                ResourceRef::Outline(id) => {
                    let outline = crate::tools::meeting_outline(&c.load(id.as_str())?, &c.groups());
                    let json = serde_json::to_string_pretty(&outline)
                        .map_err(|e| crate::catalog::internal("serialising outline", e))?;
                    Ok(ResourceContents::text(json, owned_uri).with_mime_type(JSON_MIME))
                }
                ResourceRef::LatestTranscript => {
                    let newest = c.list(&ListFilter {
                        limit: 1,
                        ..Default::default()
                    })?;
                    let Some(m) = newest.first() else {
                        return Err(ErrorData::resource_not_found(
                            "no meetings have been recorded yet",
                            None,
                        ));
                    };
                    let md = c.transcript_md(m.id.as_str())?;
                    Ok(ResourceContents::text(md, owned_uri).with_mime_type(MARKDOWN_MIME))
                }
                ResourceRef::Today => Ok(ResourceContents::text(today_markdown(c)?, owned_uri)
                    .with_mime_type(MARKDOWN_MIME)),
                ResourceRef::FrameFile(id, file) => {
                    let (_, _, frames) = c.frames(id.as_str())?;
                    let n = frames
                        .frames
                        .iter()
                        .position(|f| f.file == file)
                        .and_then(|i| u32::try_from(i).ok())
                        .ok_or_else(|| {
                            ErrorData::invalid_params(
                                format!("meeting {id} has no frame {file}"),
                                None,
                            )
                        })?;
                    let (_, _, bytes, _) = c.frame_jpeg(id.as_str(), n)?;
                    Ok(jpeg_contents(&bytes, owned_uri))
                }
            })
            .await
            .map_err(|e| as_resource_error(uri, e))?;
        tracing::debug!(uri, "resources/read");
        Ok(ReadResourceResult::new(vec![contents])
            .with_ttl_ms(TTL_MS)
            .with_cache_scope(CacheScope::Private))
    }
}

/// The title to show for a meeting.
fn display_title(m: &McpMeetingSummary) -> String {
    m.title
        .clone()
        .unwrap_or_else(|| mt_core::store::markdown::UNTITLED.to_owned())
}

/// `"Title" (2026-10-31 14:02 UTC, 10 min) with A, B`.
fn describe(m: &McpMeetingSummary) -> String {
    let mut out = format!(
        "\"{}\" ({}, {})",
        display_title(m),
        m.started_at.format("%Y-%m-%d %H:%M UTC"),
        mt_core::store::markdown::format_duration(m.duration_ms)
    );
    if !m.participants.is_empty() {
        out.push_str(&format!(" with {}", m.participants.join(", ")));
    }
    out
}

/// `meeting://today`: the meetings that started on the local calendar day, oldest first.
fn today_markdown(c: &Catalog) -> Result<String, ErrorData> {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let from = crate::tools::parse_bound("from", &today, false)?;
    let to = crate::tools::parse_bound("to", &today, true)?;
    let mut meetings = c.list(&ListFilter {
        from: Some(from),
        to: Some(to),
        query: None,
        limit: usize::MAX,
        group: None,
    })?;
    meetings.reverse();
    let mut md = format!(
        "# Meetings on {today}\n\n- **Time zone:** {}\n- **Meetings:** {}\n",
        crate::tools::local_timezone(),
        meetings.len()
    );
    if meetings.is_empty() {
        md.push_str("\nNo meetings have been recorded today.\n");
    }
    for m in &meetings {
        let start = m.started_at.with_timezone(&chrono::Local).format("%H:%M");
        let state = match m.ended_at {
            Some(_) => mt_core::store::markdown::format_duration(m.duration_ms),
            None if c.is_recording(m) => "recording now".to_owned(),
            None => "not finished".to_owned(),
        };
        md.push_str(&format!(
            "\n## {start} {}\n\n- **Transcript:** [{}]({})\n- **Length:** {state}\n- **Participants:** {}\n- **Snapshots:** {}\n",
            display_title(m),
            m.id,
            transcript_uri(&m.id),
            if m.participants.is_empty() {
                "none recorded".to_owned()
            } else {
                m.participants.join(", ")
            },
            m.frame_count
        ));
    }
    Ok(md)
}

fn jpeg_contents(bytes: &[u8], uri: String) -> ResourceContents {
    debug_assert!(bytes.len() as u64 <= MAX_FRAME_BYTES);
    ResourceContents::blob(base64::engine::general_purpose::STANDARD.encode(bytes), uri)
        .with_mime_type(JPEG_MIME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mt_core::fixture_builder::FIXTURE_ID;
    use rmcp::model::ErrorCode;

    fn id() -> MeetingId {
        MeetingId::parse(FIXTURE_ID).expect("id")
    }

    #[test]
    fn parse_uri_accepts_the_templates() {
        assert_eq!(
            parse_uri(&format!("meeting://{FIXTURE_ID}/transcript.md")),
            Some(ResourceRef::TranscriptMd(id()))
        );
        assert_eq!(
            parse_uri(&format!("meeting://{FIXTURE_ID}/frames/3.jpg")),
            Some(ResourceRef::FrameJpg(id(), 3))
        );
        assert_eq!(
            parse_uri(&format!(
                "meeting://{FIXTURE_ID}/frames/frame-000061230.jpg"
            )),
            Some(ResourceRef::FrameFile(id(), "frame-000061230.jpg".into()))
        );
        assert_eq!(
            parse_uri(&transcript_uri(&id())),
            Some(ResourceRef::TranscriptMd(id()))
        );
        assert_eq!(
            parse_uri(&frame_uri(&id(), 7)),
            Some(ResourceRef::FrameJpg(id(), 7))
        );
    }

    #[test]
    fn parse_uri_rejects_everything_else() {
        for bad in [
            "",
            "meeting://",
            "file:///etc/passwd",
            "meeting://../transcript.md",
            "meeting://test/transcript.md",
            "meeting://not an id/transcript.md",
            &format!("meeting://{FIXTURE_ID}"),
            &format!("meeting://{FIXTURE_ID}/"),
            &format!("meeting://{FIXTURE_ID}/transcript.txt"),
            &format!("meeting://{FIXTURE_ID}/transcript.md/x"),
            &format!("meeting://{FIXTURE_ID}/transcript.md?x=1"),
            &format!("meeting://{FIXTURE_ID}/frames/-1.jpg"),
            &format!("meeting://{FIXTURE_ID}/frames/+1.jpg"),
            &format!("meeting://{FIXTURE_ID}/frames/.jpg"),
            &format!("meeting://{FIXTURE_ID}/frames/1.png"),
            &format!("meeting://{FIXTURE_ID}/frames/99999999999.jpg"),
            &format!("meeting://{FIXTURE_ID}/frames/frame-.jpg"),
            &format!("meeting://{FIXTURE_ID}/frames/frame-../x.jpg"),
            &format!("meeting://{FIXTURE_ID}/frames/thumbs/frame-000000000.jpg"),
            &format!("meeting://{FIXTURE_ID}//transcript.md"),
        ] {
            assert_eq!(parse_uri(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn list_and_read_resources() {
        let (_d, root, server) = crate::tools::tests::fixture();
        let list = server.list_resources_impl(None).await.expect("list");
        assert_eq!(list.resources.len(), 3);
        assert_eq!(list.resources[0].uri, URI_LATEST);
        assert_eq!(list.resources[1].uri, URI_TODAY);
        assert_eq!(list.next_cursor, None);
        let r = &list.resources[2];
        assert_eq!(r.uri, transcript_uri(&id()));
        assert_eq!(r.mime_type.as_deref(), Some(MARKDOWN_MIME));
        let on_disk =
            std::fs::read_to_string(root.join("meetings").join(FIXTURE_ID).join("transcript.md"))
                .expect("transcript.md");
        assert_eq!(r.size, Some(on_disk.len() as u64));

        let templates = server
            .list_resource_templates_impl()
            .await
            .expect("templates");
        let t: Vec<&str> = templates
            .resource_templates
            .iter()
            .map(|t| t.uri_template.as_str())
            .collect();
        assert_eq!(
            t,
            vec![
                TEMPLATE_TRANSCRIPT,
                TEMPLATE_FRAME,
                TEMPLATE_FRAME_PREVIEW,
                TEMPLATE_OUTLINE
            ]
        );

        let read = server.read_resource_impl(&r.uri).await.expect("read md");
        match &read.contents[..] {
            [
                ResourceContents::TextResourceContents {
                    text, mime_type, ..
                },
            ] => {
                assert_eq!(text, &on_disk, "the file as the app wrote it");
                assert_eq!(mime_type.as_deref(), Some(MARKDOWN_MIME));
            }
            other => panic!("unexpected contents {other:?}"),
        }

        let read = server
            .read_resource_impl(&frame_uri(&id(), 0))
            .await
            .expect("read jpg");
        match &read.contents[..] {
            [
                ResourceContents::BlobResourceContents {
                    blob, mime_type, ..
                },
            ] => {
                assert_eq!(mime_type.as_deref(), Some(JPEG_MIME));
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(blob)
                    .expect("b64");
                assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
            }
            other => panic!("unexpected contents {other:?}"),
        }

        // A relative image link of transcript.md resolves to a readable resource.
        let link = on_disk
            .split("](frames/")
            .nth(1)
            .and_then(|s| s.split(')').next())
            .expect("an image link");
        let uri = format!("meeting://{FIXTURE_ID}/frames/{link}");
        assert!(server.read_resource_impl(&uri).await.is_ok(), "{uri}");
    }

    #[tokio::test]
    async fn read_errors_are_resource_not_found() {
        let (_d, root, server) = crate::tools::tests::fixture();
        for uri in [
            format!("meeting://{FIXTURE_ID}/frames/5.jpg"),
            format!("meeting://{FIXTURE_ID}/frames/frame-000000001.jpg"),
            "meeting://2020-01-01T00-00-00Z-zzzzzz/transcript.md".to_owned(),
            "meeting://nope".to_owned(),
        ] {
            let e = server.read_resource_impl(&uri).await.expect_err(&uri);
            assert_eq!(e.code, ErrorCode::RESOURCE_NOT_FOUND, "{uri}: {e:?}");
        }

        // A stale transcript.md (older than the jsonl) is re-rendered from the folder.
        let dir = root.join("meetings").join(FIXTURE_ID);
        std::fs::write(dir.join("transcript.md"), "stale").expect("write");
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(dir.join("transcript.md"))
            .and_then(|f| f.set_modified(old))
            .expect("set mtime");
        let read = server
            .read_resource_impl(&transcript_uri(&id()))
            .await
            .expect("read");
        match &read.contents[..] {
            [ResourceContents::TextResourceContents { text, .. }] => {
                assert!(text.starts_with("# Q4 planning sync"), "{text}");
            }
            other => panic!("unexpected contents {other:?}"),
        }
    }

    #[test]
    fn parse_uri_accepts_the_newer_addresses() {
        assert_eq!(parse_uri(URI_LATEST), Some(ResourceRef::LatestTranscript));
        assert_eq!(parse_uri(URI_TODAY), Some(ResourceRef::Today));
        assert_eq!(
            parse_uri(&format!("meeting://{FIXTURE_ID}/outline.json")),
            Some(ResourceRef::Outline(id()))
        );
        assert_eq!(
            parse_uri(&format!("meeting://{FIXTURE_ID}/frames/3.preview.jpg")),
            Some(ResourceRef::FramePreview(id(), 3))
        );
        for bad in [
            "meeting://today/",
            "meeting://latest",
            &format!("meeting://{FIXTURE_ID}/frames/.preview.jpg"),
            &format!("meeting://{FIXTURE_ID}/frames/x.preview.jpg"),
            &format!("meeting://{FIXTURE_ID}/frames/99999999999.preview.jpg"),
            &format!("meeting://{FIXTURE_ID}/outline.json/x"),
        ] {
            assert_eq!(parse_uri(bad), None, "{bad}");
        }
    }

    fn text_of(r: &ReadResourceResult) -> String {
        match &r.contents[..] {
            [ResourceContents::TextResourceContents { text, .. }] => text.clone(),
            other => panic!("not one text content: {other:?}"),
        }
    }

    #[tokio::test]
    async fn latest_today_outline_and_preview_read() {
        let (_d, root, server) = crate::tools::tests::fixture();
        let latest = server.read_resource_impl(URI_LATEST).await.expect("latest");
        assert!(text_of(&latest).starts_with("# Q4 planning sync"));
        assert_eq!(latest.ttl_ms, Some(TTL_MS));

        let today = text_of(&server.read_resource_impl(URI_TODAY).await.expect("today"));
        assert!(
            today.contains("No meetings have been recorded today."),
            "{today}"
        );
        let now = chrono::Utc::now();
        let live = format!("{}-live01", now.format("%Y-%m-%dT%H-%M-%SZ"));
        crate::tools::tests::add_folder_meeting(&root, &live, "Standup", &now.to_rfc3339());
        let today = text_of(&server.read_resource_impl(URI_TODAY).await.expect("today"));
        assert!(
            today.contains("Standup") && today.contains("recording now"),
            "{today}"
        );
        assert!(
            today.contains(&format!("(meeting://{live}/transcript.md)")),
            "{today}"
        );
        let latest = text_of(&server.read_resource_impl(URI_LATEST).await.expect("latest"));
        assert!(latest.starts_with("# Standup"), "{latest}");

        let outline = text_of(
            &server
                .read_resource_impl(&format!("meeting://{FIXTURE_ID}/outline.json"))
                .await
                .expect("outline"),
        );
        let outline: crate::tools::McpOutline = serde_json::from_str(&outline).expect("json");
        assert_eq!(outline.frames.len(), 5);

        let preview = server
            .read_resource_impl(&format!("meeting://{FIXTURE_ID}/frames/1.preview.jpg"))
            .await
            .expect("preview");
        assert!(matches!(
            &preview.contents[..],
            [ResourceContents::BlobResourceContents { mime_type: Some(m), .. }] if m == JPEG_MIME
        ));
    }

    #[tokio::test]
    async fn the_list_is_paged() {
        let (_d, root, server) = crate::tools::tests::fixture();
        for i in 0..LIST_PAGE {
            let day = 1 + i / 24;
            let hour = i % 24;
            crate::tools::tests::add_folder_meeting(
                &root,
                &format!("2026-11-{day:02}T{hour:02}-00-00Z-aaaaaa"),
                "Filler",
                &format!("2026-11-{day:02}T{hour:02}:00:00Z"),
            );
        }
        let p1 = server.list_resources_impl(None).await.expect("page 1");
        assert_eq!(p1.resources.len(), LIST_PAGE);
        let cursor = p1.next_cursor.clone().expect("more");
        let p2 = server
            .list_resources_impl(Some(cursor))
            .await
            .expect("page 2");
        // 2 fixed entries + 101 meetings = 103.
        assert_eq!(p2.resources.len(), 3);
        assert_eq!(p2.next_cursor, None);
        assert_eq!(p2.resources[2].uri, transcript_uri(&id()));
        assert!(
            server
                .list_resources_impl(Some("junk".into()))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn an_empty_root_lists_nothing_and_latest_is_not_found() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8Path::from_path(dir.path())
            .expect("utf8")
            .to_owned();
        let server = MeetingsServer::open(root).expect("open");
        assert!(
            server
                .list_resources_impl(None)
                .await
                .expect("list")
                .resources
                .is_empty()
        );
        let e = server
            .read_resource_impl(URI_LATEST)
            .await
            .expect_err("none");
        assert_eq!(e.code, ErrorCode::RESOURCE_NOT_FOUND);
        let today = text_of(&server.read_resource_impl(URI_TODAY).await.expect("today"));
        assert!(today.contains("**Meetings:** 0"));
    }
}
