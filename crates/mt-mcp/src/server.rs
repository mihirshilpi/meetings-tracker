//! `MeetingsServer`: rmcp `ServerHandler` with the five tools and the `meeting://` resources (BACKEND-SPEC 1.4).

use std::sync::Mutex;

use camino::Utf8PathBuf;
use mt_core::index::Index;
use rmcp::ServerHandler;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};

pub const INSTRUCTIONS: &str = "Read-only access to meetings recorded on this Mac by Meetings Tracker. Transcripts are plain text with speaker names and [mm:ss] offsets; frames are screen-share snapshots aligned to the same clock.";

pub struct MeetingsServer {
    root: Utf8PathBuf,
    /// Read-only index; `None` when `meetings.sqlite` is missing (tools fall back to a folder scan).
    index: Mutex<Option<Index>>,
}

impl MeetingsServer {
    /// Opens `Index::open_ro(root/meetings.sqlite)`; a missing DB is not an error.
    pub fn open(root: Utf8PathBuf) -> anyhow::Result<Self> {
        todo!()
    }

    pub fn root(&self) -> &Utf8PathBuf {
        &self.root
    }

    /// Tool table of 1.4 (`list_meetings`, `get_meeting`, `search_transcripts`, `get_frames`, `get_frame`), all
    /// `read_only_hint = true, open_world_hint = false`. WP4 attaches it with `#[tool_router]` / `#[tool_handler]`.
    pub fn tool_names() -> [&'static str; 5] {
        [
            "list_meetings",
            "get_meeting",
            "search_transcripts",
            "get_frames",
            "get_frame",
        ]
    }
}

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
}

/// `MeetingsServer::open(root)?.serve(rmcp::transport::stdio()).await?.waiting().await`.
pub async fn serve_stdio(root: Utf8PathBuf) -> anyhow::Result<()> {
    todo!()
}
