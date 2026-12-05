//! `MeetingsServer`: rmcp `ServerHandler` with the six tools and the `meeting://` resources (BACKEND-SPEC 1.4).

use std::sync::Arc;

use camino::Utf8PathBuf;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::IntoCallToolResult;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResponse, CallToolResult, ContentBlock, Implementation, ListResourceTemplatesResult,
    ListResourcesResult, PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse,
    ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{
    ErrorData, Json, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router,
};

use crate::catalog::{Catalog, internal};
use crate::tools::{
    GET_AUDIO_CLIP_DESCRIPTION, GET_FRAME_DESCRIPTION, GET_FRAMES_DESCRIPTION,
    GET_MEETING_DESCRIPTION, GetAudioClipParams, GetFrameParams, GetFramesParams, GetMeetingParams,
    LIST_GROUPS_DESCRIPTION, LIST_MEETINGS_DESCRIPTION, ListGroupsParams, ListMeetingsParams,
    McpFrame, McpGroupList, McpMeetingSummary, McpSearchHit, SEARCH_TRANSCRIPTS_DESCRIPTION,
    SearchTranscriptsParams, is_caller_error,
};

/// Server instructions (BACKEND-SPEC 1.4 `get_info`), followed by a short usage guide for the model.
pub const INSTRUCTIONS: &str = "Read-only access to meetings recorded on this Mac by Meetings Tracker. Transcripts are plain text with speaker names and [mm:ss] offsets; frames are screen-share snapshots aligned to the same clock. \
Typical use: find meetings with list_meetings (by date, title, participant or the user's own groups from list_groups) or search_transcripts (by what was said), \
read one with get_meeting (markdown by default; use from_ms/to_ms for part of a long meeting), and look at what was \
shared on screen with get_frames and get_frame. get_audio_clip returns up to a minute of the recording when the \
exact wording or tone matters. Offsets are milliseconds from the start of each meeting; times are UTC. \
During a call in progress (needs the Live Feed switched on in the app's settings): get_live_status says whether a \
meeting is being recorded, get_live_transcript returns what has been said since a cursor and can wait for the next \
speech, and show_card puts a short note on the user's screen.";

/// The MCP server: a read-only catalog over one storage root plus the tool router.
pub struct MeetingsServer {
    root: Utf8PathBuf,
    /// Read-only index (opened lazily, `None` while `meetings.sqlite` is missing) and folder readers.
    catalog: Arc<Catalog>,
    tool_router: ToolRouter<MeetingsServer>,
}

/// A tool failure: caller errors (unknown meeting, bad parameter) become `CallToolResult::error` so the model can
/// read and correct them; everything else is a protocol-level error.
pub(crate) struct ToolFailure(ErrorData);

impl From<ErrorData> for ToolFailure {
    fn from(e: ErrorData) -> Self {
        Self(e)
    }
}

impl IntoCallToolResult for ToolFailure {
    fn into_call_tool_result(self) -> Result<CallToolResponse, ErrorData> {
        if is_caller_error(&self.0) {
            Ok(CallToolResult::error(vec![ContentBlock::text(self.0.message.to_string())]).into())
        } else {
            Err(self.0)
        }
    }
}

impl MeetingsServer {
    /// Opens `Index::open_ro(root/meetings.sqlite)`; a missing DB is not an error (tools read the folders), nor is a
    /// missing root (tools then find no meetings and the reason is logged).
    pub fn open(root: Utf8PathBuf) -> anyhow::Result<Self> {
        if !root.is_dir() {
            tracing::warn!(%root, "storage root does not exist; no meetings will be found until it does");
        }
        Ok(Self {
            catalog: Arc::new(Catalog::open(root.clone())),
            root,
            tool_router: Self::tool_router() + Self::live_tool_router(),
        })
    }

    /// The storage root this server reads.
    pub fn root(&self) -> &Utf8PathBuf {
        &self.root
    }

    /// Tool table of 1.4 (`list_meetings`, `get_meeting`, `search_transcripts`, `get_frames`, `get_frame`) plus `get_audio_clip`, all
    /// `read_only_hint = true, open_world_hint = false`.
    pub fn tool_names() -> [&'static str; 10] {
        let [status, transcript, card] = crate::live::LIVE_TOOL_NAMES;
        [
            "list_meetings",
            "list_groups",
            "get_meeting",
            "search_transcripts",
            "get_frames",
            "get_frame",
            "get_audio_clip",
            // Live tools (docs/LIVE-FEED.md): they talk to the running app.
            status,
            transcript,
            card,
        ]
    }

    #[cfg(test)]
    pub(crate) fn catalog_for_tests(&self) -> &Catalog {
        &self.catalog
    }

    /// The tool definitions exactly as `tools/list` returns them.
    pub fn tools(&self) -> Vec<rmcp::model::Tool> {
        self.tool_router.list_all()
    }

    /// Runs `f` on the blocking pool with the catalog (SQLite and file I/O never run on the async workers).
    pub(crate) async fn blocking<T, F>(&self, f: F) -> Result<T, ErrorData>
    where
        T: Send + 'static,
        F: FnOnce(&Catalog) -> Result<T, ErrorData> + Send + 'static,
    {
        let catalog = Arc::clone(&self.catalog);
        tokio::task::spawn_blocking(move || f(&catalog))
            .await
            .map_err(|e| internal("worker task failed", e))?
    }
}

#[tool_router(router = tool_router)]
impl MeetingsServer {
    #[tool(
        name = "list_meetings",
        description = LIST_MEETINGS_DESCRIPTION,
        annotations(title = "List meetings", read_only_hint = true, open_world_hint = false)
    )]
    async fn list_meetings_tool(
        &self,
        params: Parameters<ListMeetingsParams>,
    ) -> Result<Json<Vec<McpMeetingSummary>>, ToolFailure> {
        Ok(Json(self.list_meetings(params.0).await?))
    }

    #[tool(
        name = "list_groups",
        description = LIST_GROUPS_DESCRIPTION,
        annotations(title = "List meeting groups", read_only_hint = true, open_world_hint = false)
    )]
    async fn list_groups_tool(
        &self,
        _params: Parameters<ListGroupsParams>,
    ) -> Result<Json<McpGroupList>, ToolFailure> {
        Ok(Json(self.list_groups().await?))
    }

    #[tool(
        name = "get_meeting",
        description = GET_MEETING_DESCRIPTION,
        annotations(title = "Read a meeting transcript", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_meeting_tool(
        &self,
        params: Parameters<GetMeetingParams>,
    ) -> Result<CallToolResult, ToolFailure> {
        Ok(self.get_meeting(params.0).await?)
    }

    #[tool(
        name = "search_transcripts",
        description = SEARCH_TRANSCRIPTS_DESCRIPTION,
        annotations(title = "Search meetings", read_only_hint = true, open_world_hint = false)
    )]
    async fn search_transcripts_tool(
        &self,
        params: Parameters<SearchTranscriptsParams>,
    ) -> Result<Json<Vec<McpSearchHit>>, ToolFailure> {
        Ok(Json(self.search_transcripts(params.0).await?))
    }

    #[tool(
        name = "get_frames",
        description = GET_FRAMES_DESCRIPTION,
        annotations(title = "List screen snapshots", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_frames_tool(
        &self,
        params: Parameters<GetFramesParams>,
    ) -> Result<Json<Vec<McpFrame>>, ToolFailure> {
        Ok(Json(self.get_frames(params.0).await?))
    }

    #[tool(
        name = "get_frame",
        description = GET_FRAME_DESCRIPTION,
        annotations(title = "View a screen snapshot", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_frame_tool(
        &self,
        params: Parameters<GetFrameParams>,
    ) -> Result<CallToolResult, ToolFailure> {
        Ok(self.get_frame(params.0).await?)
    }

    #[tool(
        name = "get_audio_clip",
        description = GET_AUDIO_CLIP_DESCRIPTION,
        annotations(title = "Listen to part of a meeting", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_audio_clip_tool(
        &self,
        params: Parameters<GetAudioClipParams>,
    ) -> Result<CallToolResult, ToolFailure> {
        Ok(self.get_audio_clip(params.0).await?)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for MeetingsServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new(
            "meetings-mcp",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(INSTRUCTIONS)
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        self.list_resources_impl().await
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        self.list_resource_templates_impl().await
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        self.read_resource_impl(&request.uri).await.map(Into::into)
    }
}

/// Resolves when the process is asked to stop (Ctrl-C, or SIGTERM on Unix).
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::warn!(error = %e, "cannot listen for Ctrl-C");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(e) => {
                tracing::warn!(error = %e, "cannot listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => tracing::info!("Ctrl-C received"),
        () = term => tracing::info!("SIGTERM received"),
    }
}

/// `MeetingsServer::open(root)?.serve(rmcp::transport::stdio()).await?.waiting().await`, stopping cleanly on Ctrl-C
/// or SIGTERM and when the client closes stdin.
pub async fn serve_stdio(root: Utf8PathBuf) -> anyhow::Result<()> {
    let server = MeetingsServer::open(root)?;
    let mut served: Vec<String> = server.tools().iter().map(|t| t.name.to_string()).collect();
    served.sort();
    let mut expected: Vec<&str> = MeetingsServer::tool_names().to_vec();
    expected.sort_unstable();
    if served != expected {
        tracing::error!(
            ?served,
            ?expected,
            "tool router does not match the specified tool table"
        );
    }
    tracing::info!(
        root = %server.root(),
        version = env!("CARGO_PKG_VERSION"),
        tools = ?served,
        "meetings-mcp serving on stdio"
    );
    let service = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| anyhow::anyhow!("MCP initialisation failed: {e}"))?;
    let cancel = service.cancellation_token();
    let signals = tokio::spawn(async move {
        shutdown_signal().await;
        cancel.cancel();
    });
    let reason = service.waiting().await;
    signals.abort();
    match reason {
        Ok(reason) => {
            tracing::info!(?reason, "meetings-mcp stopped");
            Ok(())
        }
        Err(e) => Err(anyhow::anyhow!("MCP service task failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/tools-list.json");

    /// `tools/list` as JSON, the shape the golden file stores.
    pub(crate) fn tools_json(server: &MeetingsServer) -> serde_json::Value {
        let mut tools = server.tools();
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        serde_json::to_value(&tools).unwrap_or_default()
    }

    #[test]
    fn schema_matches_golden() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8Path::from_path(dir.path())
            .expect("utf8")
            .to_owned();
        let server = MeetingsServer::open(root).expect("open");
        let actual = tools_json(&server);
        if std::env::var_os("MT_UPDATE_GOLDEN").is_some() {
            let text = serde_json::to_string_pretty(&actual).expect("json") + "\n";
            std::fs::write(GOLDEN, text).expect("write golden");
        }
        let golden: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(GOLDEN)
                .expect("golden file (regenerate with MT_UPDATE_GOLDEN=1)"),
        )
        .expect("golden json");
        assert_eq!(
            actual, golden,
            "tools/list drifted from tests/golden/tools-list.json; review and regenerate with MT_UPDATE_GOLDEN=1"
        );
    }

    #[test]
    fn tools_are_named_as_specified_and_read_only_except_show_card() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8Path::from_path(dir.path())
            .expect("utf8")
            .to_owned();
        let server = MeetingsServer::open(root).expect("open");
        let tools = server.tools();
        let mut names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
        names.sort();
        let mut expected: Vec<String> = MeetingsServer::tool_names()
            .iter()
            .map(|s| s.to_string())
            .collect();
        expected.sort();
        assert_eq!(names, expected);
        for t in &tools {
            let a = t.annotations.as_ref().expect("annotations");
            // show_card puts something on the user's screen; every other tool only reads.
            assert_eq!(a.read_only_hint, Some(t.name != "show_card"), "{}", t.name);
            assert_eq!(a.open_world_hint, Some(false), "{}", t.name);
            assert!(
                t.description.as_ref().is_some_and(|d| d.len() > 200),
                "{}",
                t.name
            );
        }
        let with_output: Vec<&str> = tools
            .iter()
            .filter(|t| t.output_schema.is_some())
            .map(|t| t.name.as_ref())
            .collect();
        assert_eq!(with_output.len(), 4, "{with_output:?}");
    }

    #[test]
    fn info_advertises_tools_and_resources() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8Path::from_path(dir.path())
            .expect("utf8")
            .to_owned();
        let server = MeetingsServer::open(root).expect("open");
        let info = server.get_info();
        let json = serde_json::to_value(&info).expect("json");
        assert_eq!(json["serverInfo"]["name"], "meetings-mcp");
        assert!(json["capabilities"]["tools"].is_object());
        assert!(json["capabilities"]["resources"].is_object());
        assert!(
            json["instructions"]
                .as_str()
                .is_some_and(|s| s.starts_with("Read-only access"))
        );
    }
}
