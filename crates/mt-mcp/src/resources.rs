//! `meeting://{id}/transcript.md` and `meeting://{id}/frames/{n}.jpg` (BACKEND-SPEC 1.4 resources).
//!
//! `transcript.md` is the meeting's markdown exactly as the app writes it (rendered fresh while a meeting is still
//! being recorded). Its image links are relative (`frames/frame-000061230.jpg`); resolved against the transcript's
//! URI they become `meeting://<id>/frames/frame-000061230.jpg`, which this module also serves, so every link in the
//! document is readable.

use base64::Engine as _;
use mt_core::ids::MeetingId;
use mt_core::store::layout::{FRAME_FILE_EXT, FRAME_FILE_PREFIX};
use rmcp::ErrorData;
use rmcp::model::{
    ListResourceTemplatesResult, ListResourcesResult, ReadResourceResult, Resource,
    ResourceContents, ResourceTemplate,
};

use crate::catalog::{ListFilter, MAX_FRAME_BYTES};
use crate::server::MeetingsServer;
use crate::tools::JPEG_MIME;

pub const SCHEME: &str = "meeting://";
pub const LIST_MAX: usize = 200;
pub const TEMPLATE_TRANSCRIPT: &str = "meeting://{id}/transcript.md";
pub const TEMPLATE_FRAME: &str = "meeting://{id}/frames/{n}.jpg";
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
    let rest = uri.strip_prefix(SCHEME)?;
    let parts: Vec<&str> = rest.split('/').collect();
    let id = MeetingId::parse(parts.first()?).ok()?;
    if id.is_test() {
        return None;
    }
    match parts.as_slice() {
        [_, "transcript.md"] => Some(ResourceRef::TranscriptMd(id)),
        [_, "frames", file] => {
            let stem = file.strip_suffix(FRAME_FILE_EXT)?;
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
    /// Up to 200 newest meetings as `meeting://<id>/transcript.md` (`text/markdown`, `with_size`).
    pub async fn list_resources_impl(&self) -> Result<ListResourcesResult, rmcp::ErrorData> {
        let filter = ListFilter {
            limit: LIST_MAX,
            ..Default::default()
        };
        let resources = self
            .blocking(move |c| {
                let meetings = c.list(&filter)?;
                Ok(meetings
                    .into_iter()
                    .map(|m| {
                        let title = m
                            .title
                            .clone()
                            .unwrap_or_else(|| mt_core::store::markdown::UNTITLED.to_owned());
                        let when = m.started_at.format("%Y-%m-%d %H:%M UTC");
                        let mut description = format!(
                            "Transcript of \"{title}\" ({when}, {})",
                            mt_core::store::markdown::format_duration(m.duration_ms)
                        );
                        if !m.participants.is_empty() {
                            description.push_str(&format!(" with {}", m.participants.join(", ")));
                        }
                        let mut r = Resource::new(transcript_uri(&m.id), m.id.as_str())
                            .with_title(format!("{title} — {when}"))
                            .with_description(description)
                            .with_mime_type(MARKDOWN_MIME);
                        if let Some(size) =
                            c.transcript_md_size(&c.meetings_dir().join(m.id.as_str()))
                        {
                            r = r.with_size(size);
                        }
                        r
                    })
                    .collect::<Vec<_>>())
            })
            .await?;
        tracing::debug!(count = resources.len(), "resources/list");
        Ok(ListResourcesResult::with_all_items(resources))
    }

    /// The two `meeting://` templates.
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
        ]))
    }

    /// Reads a `meeting://` resource. An unknown URI, meeting or frame is a `resource_not_found` error.
    pub async fn read_resource_impl(
        &self,
        uri: &str,
    ) -> Result<ReadResourceResult, rmcp::ErrorData> {
        let Some(r) = parse_uri(uri) else {
            return Err(ErrorData::resource_not_found(
                format!(
                    "unknown resource {uri}; expected {TEMPLATE_TRANSCRIPT} or {TEMPLATE_FRAME}"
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
        Ok(ReadResourceResult::new(vec![contents]))
    }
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
        let list = server.list_resources_impl().await.expect("list");
        assert_eq!(list.resources.len(), 1);
        let r = &list.resources[0];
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
        assert_eq!(t, vec![TEMPLATE_TRANSCRIPT, TEMPLATE_FRAME]);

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
}
