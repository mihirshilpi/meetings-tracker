//! `meeting://{id}/transcript.md` and `meeting://{id}/frames/{n}.jpg` (BACKEND-SPEC 1.4 resources).

use mt_core::ids::MeetingId;
use rmcp::model::{ListResourceTemplatesResult, ListResourcesResult, ReadResourceResult};

use crate::server::MeetingsServer;

pub const SCHEME: &str = "meeting://";
pub const LIST_MAX: usize = 200;
pub const TEMPLATE_TRANSCRIPT: &str = "meeting://{id}/transcript.md";
pub const TEMPLATE_FRAME: &str = "meeting://{id}/frames/{n}.jpg";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceRef {
    TranscriptMd(MeetingId),
    FrameJpg(MeetingId, u32),
}

/// Hand-written matcher: `meeting://` prefix, split on `/`.
pub fn parse_uri(uri: &str) -> Option<ResourceRef> {
    todo!()
}

impl MeetingsServer {
    /// Up to 200 newest meetings as `meeting://<id>/transcript.md` (`text/markdown`, `with_size`).
    pub async fn list_resources_impl(&self) -> Result<ListResourcesResult, rmcp::ErrorData> {
        todo!()
    }

    pub async fn list_resource_templates_impl(
        &self,
    ) -> Result<ListResourceTemplatesResult, rmcp::ErrorData> {
        todo!()
    }

    pub async fn read_resource_impl(
        &self,
        uri: &str,
    ) -> Result<ReadResourceResult, rmcp::ErrorData> {
        todo!()
    }
}
