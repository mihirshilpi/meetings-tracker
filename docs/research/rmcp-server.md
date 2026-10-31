# rmcp 3.x: building the `meetings-mcp` stdio server

Engineering note for `crates/mt-mcp` (see `docs/DESIGN.md` section 3.5). Written 2026-10-31 against **rmcp 3.8.0** (published 2026-10-26, current on crates.io). Everything in the "verified" sections was compiled and run in this session with `cargo 1.97.0` against the real crate; the probe project lives at `/tmp/claude-0/-home-claude/d2f41554-1cad-5761-99e7-d516d955a3a7/scratchpad/rmcp-probe` (scratch, not part of the repo). Items that could not be checked against a primary source are marked **UNVERIFIED**.

Primary sources

- crates.io API: https://crates.io/api/v1/crates/rmcp (3.8.0 newest; 3.7.0 2026-10-22, 3.6.0 2026-10-20, 3.5.1 2026-10-05)
- README / quick start: https://github.com/modelcontextprotocol/rust-sdk/blob/main/README.md
- Reference server example: https://github.com/modelcontextprotocol/rust-sdk/blob/main/examples/servers/src/common/counter.rs
- 2.x to 3.0 migration guide (discussion #969): https://github.com/modelcontextprotocol/rust-sdk/discussions/969
- docs.rs: https://docs.rs/rmcp/latest/rmcp/ , https://docs.rs/rmcp/latest/rmcp/model/enum.ContentBlock.html , https://docs.rs/rmcp/latest/rmcp/model/struct.ImageContent.html , https://docs.rs/rmcp/latest/rmcp/model/enum.ResourceContents.html , https://docs.rs/rmcp/latest/rmcp/model/struct.Resource.html , https://docs.rs/rmcp/latest/rmcp/model/struct.ResourceTemplate.html
- Crate source as downloaded by cargo (`~/.cargo/registry/src/*/rmcp-3.8.0/`), cited below as `src/...`
- Claude Desktop: https://modelcontextprotocol.io/docs/develop/connect-local-servers
- Claude Code: https://code.claude.com/docs/en/mcp

---

## 1. Crate facts (verified)

| Item | Value | Source |
| --- | --- | --- |
| Current version | 3.8.0 | crates.io API |
| MSRV | Rust 1.88, edition 2024 | `Cargo.toml` of rmcp 3.8.0 (`rust-version = "1.88"`) |
| Default features | `base64`, `macros`, `server` | `Cargo.toml` `[features] default` |
| `server` feature pulls in | `transport-async-rw`, `schemars`, `pastey`, `uuid` | same |
| stdio server transport | feature `transport-io`; `rmcp::transport::stdio()` returns `(tokio::io::Stdin, tokio::io::Stdout)` | `src/transport/io.rs:16` |
| schemars version used | 1.2.3 (JSON Schema draft 2020-12) | `Cargo.lock` of the probe |
| Protocol | implements 2026-07-28; `ProtocolVersion::LATEST == V_2026_07_28`; `KNOWN_VERSIONS` = 2024-11-05, 2025-03-26, 2025-06-18, 2025-11-25, 2026-07-28 | `src/model.rs:202-208` |
| `ProtocolVersion::default()` | `Self::LATEST` | `src/model.rs:154` |

Note: the 3.0 migration guide says `LATEST` still defaulted to `V_2025_11_25` in 3.0.0; in 3.8.0 it is `V_2026_07_28` (confirmed in source). Version negotiation is done for you in `ServerHandler::negotiate_initialize`: the server replies with the client's version if it is in `supported_protocol_versions()` (default: all `KNOWN_VERSIONS`). In the probe, a client asking for `2025-06-18` got `2025-06-18` back.

### Cargo.toml for `mt-mcp`

This is the exact manifest that compiled:

```toml
[package]
name = "meetings-mcp"
version = "0.1.0"
edition = "2021"          # 2024 also fine; rmcp itself is edition 2024

[dependencies]
rmcp = { version = "3.8.0", features = ["server", "transport-io", "macros", "schemars"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread", "io-std", "fs"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
schemars = "1"            # optional, see note below
anyhow = "1"
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
base64 = "0.22"
```

`schemars` as a direct dependency: the README style `use rmcp::schemars; #[derive(schemars::JsonSchema)]` compiled in the probe **with and without** `schemars = "1"` in `[dependencies]`, and `#[schemars(crate = "rmcp::schemars")]` also compiled. Keep the direct dependency anyway so the version is pinned explicitly (must stay on the 1.x line that rmcp uses; mixing 0.8 and 1.x fails because the `JsonSchema` traits are different types).

---

## 2. Names that changed in 3.x (verified against source and migration guide)

If you have 0.x/2.x rmcp code or examples in memory, these are the renames that bite:

| Old | 3.8.0 | Where |
| --- | --- | --- |
| `ServerInfo` | `ServerConfig` (= `InitializeResult`); `ServerInfo` still exists but is `#[deprecated(note = "use ServerConfig instead")]` and warns on compile | `src/model.rs:1341` |
| `Content` | `ContentBlock` (`#[non_exhaustive]` enum: `Text`, `Image`, `Audio`, `Resource`, `ResourceLink`) | docs.rs ContentBlock |
| `Error` | `ErrorData` (re-exported at crate root; commonly aliased `as McpError`) | migration guide, `src/lib.rs` |
| `*RequestParam` (singular) | `*RequestParams` (e.g. `ReadResourceRequestParams`, `PaginatedRequestParams`) | migration guide |
| `read_resource` returned `ReadResourceResult` | returns `ReadResourceResponse`, an enum `Complete(ReadResourceResult) | InputRequired(InputRequiredResult)`; `From<ReadResourceResult>` exists so write `Ok(ReadResourceResult::new(..).into())` | `src/model/mrtr.rs:177-185` |
| `call_tool` returned `CallToolResult` | returns `CallToolResponse`; the `#[tool_handler]` macro handles this, so `#[tool]` fns can still return `Result<CallToolResult, McpError>` | migration guide |
| `Meta` | `MetaObject` / `RequestMetaObject` / `NotificationMetaObject` | migration guide |
| `ServerCapabilities::builder()` | unchanged; `.enable_tools().enable_resources().enable_prompts().enable_logging().build()` | `src/model/capabilities.rs:212-215, 537-540` |

Also: HTTP+SSE transport is intentionally not provided; Streamable HTTP replaced it (README). Irrelevant for us since we use stdio.

---

## 3. Defining tools with `#[tool_router]` / `#[tool]` and typed parameters (verified, compiled)

### 3.1 Shape of the macros

- `#[tool_router]` on an `impl Foo { ... }` block collects every `#[tool]` fn and generates `Foo::tool_router() -> ToolRouter<Foo>`. The struct must hold a field named `tool_router: ToolRouter<Self>` (default name; override with `#[tool_router(router = my_router)]`). Attributes (`src/tool_router.rs` of rmcp-macros 3.8.0): `router: Ident`, `vis`, `server_handler: bool`, `allow_empty: bool`.
- `#[tool_handler]` on `impl ServerHandler for Foo` generates `list_tools` and `call_tool` from the router. Attributes (`src/tool_handler.rs`): `router: Expr` (default `Self::tool_router()`), `meta`, `name`, `version`, `instructions`. With `name/version/instructions` you can leave the impl body empty and skip writing `get_info`.
- `#[tool_router(server_handler)]` is the shortcut: it also emits `impl ServerHandler for Foo` with a default `get_info`, so no `#[tool_handler]` block and no `tool_router` field are needed. Good for tools-only servers; we need resources too, so `mt-mcp` uses the explicit form.
- `#[tool(...)]` attributes (`ToolAttribute` in rmcp-macros `src/tool.rs`): `name`, `title`, `description`, `input_schema`, `output_schema`, `annotations(...)`, `icons`, `meta`, `local`. If `description` is omitted the fn's doc comment is used (verified on the wire). `annotations` fields: `title`, `read_only_hint`, `destructive_hint`, `idempotent_hint`, `open_world_hint`.
- Parameters: wrap a `Deserialize + JsonSchema` struct in `Parameters<T>` (`rmcp::handler::server::wrapper::Parameters`, a transparent newtype `pub struct Parameters<P>(pub P)`). Field doc comments become property `description`s in `inputSchema`; `Option<T>` becomes `"type": ["T", "null"]` and is dropped from `required`. A tool may also take `RequestContext<RoleServer>` as an argument.
- Return types: anything implementing `IntoCallToolResult` (`src/handler/server/tool.rs:95-125`): `String`/`&str`/other `IntoContents` types, `CallToolResult`, `CallToolResponse`, `rmcp::Json<T>` (structured output), `ErrorData`, and `Result<T, E>` of those.

### 3.2 Full `mt-mcp` skeleton (this file compiled and ran)

```rust
use std::sync::Arc;

use base64::Engine as _;
use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::*,
    schemars,
    service::RequestContext,
    tool, tool_handler, tool_router,
    transport::stdio,
};
use serde_json::json;

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ListMeetingsParams {
    /// Only meetings starting at or after this ISO-8601 timestamp.
    pub from: Option<String>,
    /// Only meetings starting before this ISO-8601 timestamp.
    pub to: Option<String>,
    /// Free-text filter on title and participants.
    pub query: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct GetFrameParams {
    /// Meeting id (folder name under meetings/).
    pub id: String,
    /// Frame index as listed by get_frames.
    pub frame: u32,
}

#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
pub struct MeetingSummary {
    pub id: String,
    pub title: String,
    pub started_at: String,
    pub duration_ms: u64,
    pub participants: Vec<String>,
    pub frame_count: u32,
}

#[derive(Clone)]
pub struct MeetingsServer {
    root: Arc<std::path::PathBuf>,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl MeetingsServer {
    pub fn new(root: std::path::PathBuf) -> Self {
        Self { root: Arc::new(root), tool_router: Self::tool_router() }
    }

    // Text result.
    #[tool(description = "List recorded meetings, newest first")]
    async fn list_meetings(
        &self,
        Parameters(p): Parameters<ListMeetingsParams>,
    ) -> Result<CallToolResult, McpError> {
        let rows: Vec<MeetingSummary> = vec![]; // TODO: query meetings.sqlite
        let _ = (&p.from, &p.to, &p.query, &self.root);
        let text = serde_json::to_string_pretty(&rows)
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    // Structured output: Json<T> adds outputSchema to tools/list and
    // puts the value in structuredContent (plus a text copy in content).
    #[tool(name = "list_meetings_json", description = "List meetings as structured JSON")]
    async fn list_meetings_json(
        &self,
        Parameters(_p): Parameters<ListMeetingsParams>,
    ) -> Result<rmcp::Json<Vec<MeetingSummary>>, McpError> {
        Ok(rmcp::Json(vec![]))
    }

    // Image result: base64 JPEG.
    #[tool(description = "Return one screen-share snapshot as a JPEG image")]
    async fn get_frame(
        &self,
        Parameters(GetFrameParams { id, frame }): Parameters<GetFrameParams>,
    ) -> Result<CallToolResult, McpError> {
        let path = self.root.join("meetings").join(&id).join("frames").join(format!("{frame:06}.jpg"));
        let bytes = tokio::fs::read(&path).await.map_err(|e| {
            McpError::invalid_params(
                format!("frame not found: {}", path.display()),
                Some(json!({ "io": e.to_string() })),
            )
        })?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(CallToolResult::success(vec![
            ContentBlock::text(format!("frame {frame} of meeting {id}")),
            ContentBlock::image(b64, "image/jpeg"),
        ]))
    }

    // Tool-level error (isError: true), distinct from a JSON-RPC error.
    #[tool(description = "Demonstrate a tool error")]
    fn fail(&self) -> Result<CallToolResult, McpError> {
        Ok(CallToolResult::error(vec![ContentBlock::text("no such meeting")]))
    }
}

#[tool_handler]
impl ServerHandler for MeetingsServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder().enable_tools().enable_resources().build(),
        )
        .with_server_info(Implementation::new("meetings-mcp", env!("CARGO_PKG_VERSION")))
        .with_protocol_version(ProtocolVersion::LATEST)
        .with_instructions("Read-only access to locally recorded meetings.")
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _ctx: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        Ok(ListResourcesResult {
            resources: vec![
                Resource::new("meeting://abc123/transcript.md", "abc123 transcript")
                    .with_description("Readable transcript")
                    .with_mime_type("text/markdown"),
            ],
            ..Default::default()
        })
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _ctx: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        Ok(ListResourceTemplatesResult {
            resource_templates: vec![
                ResourceTemplate::new("meeting://{id}/transcript.md", "transcript")
                    .with_mime_type("text/markdown"),
                ResourceTemplate::new("meeting://{id}/frames/{n}.jpg", "frame")
                    .with_mime_type("image/jpeg"),
            ],
            ..Default::default()
        })
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _ctx: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let uri = request.uri.as_str();
        if uri.ends_with("/transcript.md") {
            let md = "# transcript\n"; // TODO: read <root>/meetings/<id>/transcript.md
            return Ok(ReadResourceResult::new(vec![
                ResourceContents::text(md, uri).with_mime_type("text/markdown"),
            ])
            .into());
        }
        if uri.ends_with(".jpg") {
            let bytes: Vec<u8> = vec![]; // TODO: read the frame file
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            return Ok(ReadResourceResult::new(vec![
                ResourceContents::blob(b64, uri).with_mime_type("image/jpeg"),
            ])
            .into());
        }
        Err(McpError::resource_not_found("resource not found", Some(json!({ "uri": uri }))))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // stdout is the MCP wire; all logging must go to stderr.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive(tracing::Level::INFO.into()),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let root = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join("Library/Application Support/MeetingsTracker");

    let service = MeetingsServer::new(root)
        .serve(stdio())
        .await
        .inspect_err(|e| tracing::error!("serving error: {:?}", e))?;
    service.waiting().await?;
    Ok(())
}
```

### 3.3 What the wire looked like (verified by piping JSON-RPC into the binary)

`initialize` response:

```json
{"protocolVersion":"2025-06-18","capabilities":{"resources":{},"tools":{}},
 "serverInfo":{"name":"meetings-mcp","version":"0.1.0"},
 "instructions":"Read-only access to locally recorded meetings."}
```

`tools/list` entry for `get_frame` (schemars 1.x output, doc comments carried through):

```json
{"name":"get_frame","description":"Return one screen-share snapshot as a JPEG image",
 "inputSchema":{"$schema":"https://json-schema.org/draft/2020-12/schema",
   "properties":{"frame":{"description":"Frame index as listed by get_frames.","format":"uint32","minimum":0,"type":"integer"},
                 "id":{"description":"Meeting id (folder name under meetings/).","type":"string"}},
   "required":["id","frame"],"type":"object"}}
```

`tools/call get_frame` result:

```json
{"content":[{"type":"text","text":"frame 7 of meeting abc123"},
            {"type":"image","data":"/9j/4EpQRUdGQUtF/9k=","mimeType":"image/jpeg"}],
 "isError":false}
```

Bad argument type (`"frame":"seven"`) is turned into a tool error by the framework, not a JSON-RPC error:

```json
{"content":[{"type":"text","text":"failed to deserialize parameters: invalid type: string \"seven\", expected u32"}],"isError":true}
```

`Json<T>` tool: `tools/list` gained `"outputSchema": {"$defs":{"MeetingSummary":...},...}` and the call result was `{"content":[{"type":"text","text":"[]"}],"structuredContent":[],"isError":false}`.

`resources/templates/list`:

```json
{"resourceTemplates":[{"uriTemplate":"meeting://{id}/transcript.md","name":"transcript","mimeType":"text/markdown"},
                      {"uriTemplate":"meeting://{id}/frames/{n}.jpg","name":"frame","mimeType":"image/jpeg"}]}
```

`resources/read`: `{"contents":[{"uri":"meeting://abc123/transcript.md","mimeType":"text/markdown","text":"# transcript\n"}]}`

### 3.4 Minimal tools-only form (also compiled and run)

```rust
use rmcp::{ServiceExt, handler::server::wrapper::Parameters, model::*, schemars, tool, tool_router, transport::stdio};

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
struct EchoParams {
    /// Text to echo back
    text: String,
    /// Repeat count (default 1)
    #[serde(default)]
    times: Option<u8>,
}

#[derive(Clone)]
struct Minimal;

#[tool_router(server_handler)]   // also emits `impl ServerHandler for Minimal`
impl Minimal {
    #[tool(name = "echo", description = "Echo text back",
           annotations(title = "Echo", read_only_hint = true, open_world_hint = false))]
    fn echo(&self, Parameters(EchoParams { text, times }): Parameters<EchoParams>) -> String {
        text.repeat(times.unwrap_or(1) as usize)
    }

    /// Doc comment becomes the description when `description = ...` is absent.
    #[tool]
    async fn now(&self) -> Result<CallToolResult, rmcp::ErrorData> {
        Ok(CallToolResult::success(vec![ContentBlock::text("...")]))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    let service = Minimal.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
```

Observed `tools/list` entry: `"annotations":{"title":"Echo","readOnlyHint":true,"openWorldHint":false}` and `"times":{"default":null,...,"type":["integer","null"]}`.

Gotcha found here: with the default `get_info`, `serverInfo` came back as `{"name":"rmcp","version":"3.8.0"}`. `InitializeResult::default()` uses `Implementation::from_build_env()`, which is `env!("CARGO_CRATE_NAME")` / `env!("CARGO_PKG_VERSION")` evaluated **inside the rmcp crate** (`src/model.rs:1719`), so it reports rmcp, not your binary. The upstream counter.rs example uses `from_build_env()` too and has the same effect. Always set `Implementation::new("meetings-mcp", env!("CARGO_PKG_VERSION"))` yourself, or use `#[tool_handler(name = "meetings-mcp", version = "...", instructions = "...")]`.

---

## 4. Content types (verified)

`ContentBlock` constructors (docs.rs, 3.8.0):

```rust
ContentBlock::text(text: impl Into<String>) -> Self
ContentBlock::image(data: impl Into<String>, mime_type: impl Into<String>) -> Self   // data = base64
ContentBlock::audio(data, mime_type) -> Self
ContentBlock::resource(ResourceContents) -> Self            // embedded resource
ContentBlock::embedded_text(uri, content) -> Self
ContentBlock::resource_link(Resource) -> Self
ContentBlock::json<S: Serialize>(S) -> Result<Self, ErrorData>
```

`ImageContent` is `#[non_exhaustive]` with `data: String`, `mime_type: String`, `meta: Option<MetaObject>`, `annotations: Option<Annotations>`; build via `ImageContent::new(data, mime_type)` and `.with_annotations(..)`/`.with_meta(..)`. `ContentBlock::image(..)` is the short form used above. For JPEG use MIME `image/jpeg` and standard (padded) base64 (`base64::engine::general_purpose::STANDARD`).

`CallToolResult` constructors (`src/model.rs:4237-4345`): `success(Vec<ContentBlock>)`, `error(Vec<ContentBlock>)` (sets `isError: true`), `structured(serde_json::Value)`, `structured_error(Value)`.

When to use which error (from the `call_tool` doc comment in `src/handler/server.rs`): return `Ok(CallToolResult::error(..))` for problems the model should see and recover from (bad id, nothing found); return `Err(McpError::...)` for protocol-level failures. `ErrorData` constructors (`src/model.rs:683-725`): `resource_not_found(msg, Option<Value>)`, `invalid_request(msg, data)`, `invalid_params(msg, data)`, `internal_error(msg, data)`, `method_not_found::<M>()`.

Image size: a 1920 px wide JPEG at quality ~75 is typically 150-400 KB, so ~200-550 KB of base64 per frame. Return one frame per `get_frame` call, and have `get_frames` return only metadata. **UNVERIFIED**: current per-tool-result size limits in Claude Desktop and Claude Code (Claude Code has a `MAX_MCP_OUTPUT_TOKENS` setting referenced in its docs, default value not confirmed in this session).

---

## 5. Resources (verified)

- `Resource::new(uri, name)` with builders `with_title`, `with_description`, `with_mime_type`, `with_size(u64)`, `with_icons`, `with_meta`, `with_annotations`. Plain `#[non_exhaustive]` struct (no more `Annotated<RawResource>` wrapper).
- `ResourceTemplate::new(uri_template, name)` (RFC 6570 template, e.g. `meeting://{id}/frames/{n}.jpg`) with `with_title`, `with_description`, `with_mime_type`, `with_icons`, `with_meta`, `with_annotations`.
- `ResourceContents::text(text, uri)` and `ResourceContents::blob(base64, uri)`, each with `.with_mime_type(..)` and `.with_meta(..)`. Variants are `TextResourceContents { uri, mime_type, text, meta }` and `BlobResourceContents { uri, mime_type, blob, meta }`.
- `ReadResourceResult::new(Vec<ResourceContents>)` (`src/model.rs:2097`, sets `result_type: Some(COMPLETE)`), then `.into()` to get `ReadResourceResponse`.
- `ListResourcesResult { resources, ..Default::default() }` and `ListResourceTemplatesResult { resource_templates, ..Default::default() }` (both have `next_cursor`/`meta` fields; use struct-update syntax).
- Capability: `ServerCapabilities::builder().enable_resources()`; `enable_resources_subscribe()` and `enable_resources_list_changed()` exist (`src/model/capabilities.rs:410-417`) but are not needed for a read-only server. `subscribe`/`unsubscribe` handler methods are deprecated in 3.8.0 in favour of `accepted_subscription_filter`/`listen` (SEP subscriptions); skip them.

For `mt-mcp`: `list_resources` should enumerate `meetings/*/transcript.md` (cap or paginate with `next_cursor` once there are hundreds of meetings), templates advertise `meeting://{id}/transcript.md` and `meeting://{id}/frames/{n}.jpg`, and `read_resource` parses the URI with a small matcher rather than a full RFC 6570 implementation.

---

## 6. `ServerHandler` surface you will touch (verified from `src/handler/server.rs`)

```rust
impl ServerHandler for MeetingsServer {
    fn get_info(&self) -> ServerConfig;                                  // default: ServerConfig::default()
    async fn list_resources(&self, Option<PaginatedRequestParams>, RequestContext<RoleServer>)
        -> Result<ListResourcesResult, ErrorData>;                       // default: empty
    async fn list_resource_templates(&self, Option<PaginatedRequestParams>, RequestContext<RoleServer>)
        -> Result<ListResourceTemplatesResult, ErrorData>;               // default: empty
    async fn read_resource(&self, ReadResourceRequestParams, RequestContext<RoleServer>)
        -> Result<ReadResourceResponse, ErrorData>;                      // default: method_not_found
    // generated by #[tool_handler]: list_tools, call_tool
    // optional: initialize / negotiate_initialize / supported_protocol_versions,
    //           on_initialized, ping, set_level (logging/setLevel), list_prompts/get_prompt
}
```

`ServerConfig` (alias of `InitializeResult`, `src/model.rs:1325-1341`): fields `protocol_version`, `capabilities`, `server_info: Implementation`, `instructions: Option<String>`, `meta`. Builders: `new(ServerCapabilities)`, `with_server_info(Implementation)`, `with_protocol_version(ProtocolVersion)`, `with_instructions(impl Into<String>)`. `Implementation::new(name, version)` plus `with_title`, `with_description`, `with_icons`.

`ServerCapabilities::builder()` toggles seen in source: `enable_tools`, `enable_tool_list_changed`, `enable_resources`, `enable_resources_subscribe`, `enable_resources_list_changed`, `enable_prompts`, `enable_prompts_list_changed`, `enable_logging`, `enable_completions`, `enable_experimental`, `enable_tasks`. `build()` returns `ServerCapabilities`.

The trait requires `Send + Sync + 'static` (unless the `local` feature is on), and `#[tool_router]` requires the struct to be `Clone`; hold state in `Arc`.

---

## 7. Running over stdio (verified)

Two equivalent entry points, both re-exported at the crate root (`src/lib.rs`):

```rust
// ServiceExt (what the README uses)
let running = MeetingsServer::new(root).serve(stdio()).await?;   // RunningService<RoleServer, MeetingsServer>
running.waiting().await?;                                          // Result<QuitReason, JoinError>

// free function, same thing
let running = rmcp::serve_server(MeetingsServer::new(root), stdio()).await?;
```

Signatures (`src/service.rs:324-345`, `src/service/server.rs:405-436`):

```rust
fn serve<T, E, A>(self, transport: T) -> impl Future<Output = Result<RunningService<R, Self>, R::InitializeError>>
    where T: IntoTransport<R, E, A>, E: std::error::Error + Send + Sync + 'static;
fn serve_with_ct<T, E, A>(self, transport: T, ct: CancellationToken) -> ...;
pub async fn serve_server<S, T, E, A>(service: S, transport: T) -> Result<RunningService<RoleServer, S>, ServerInitializeError>;
pub async fn serve_server_with_ct(service, transport, ct: CancellationToken) -> ...;
```

`RunningService::waiting(self) -> Result<QuitReason, JoinError>` where `QuitReason` is `Cancelled | Closed | JoinError(..)`. When the client closes stdin the server logs `input stream terminated` then `serve finished quit_reason=Closed` and `waiting()` returns, so `main` exits cleanly. `RunningService::cancellation_token()` and `cancel()` exist for shutdown on signal if needed.

`stdio()` is the plain `(tokio::io::stdin(), tokio::io::stdout())` pair. `transport::io::stdio_pipes()` is a newer non-blocking variant (Linux-specific FIFO reopen path in source); not needed on macOS.

`serve()` performs the `initialize` handshake before returning, so tool handlers never run before the client is initialized.

---

## 8. Logging to stderr (verified)

stdout is the JSON-RPC channel. Never `println!`. rmcp itself logs via `tracing` (`Service initialized as server`, `received notification`, `client initialized`, `input stream terminated`, `serve finished`), so you want a subscriber anyway:

```rust
tracing_subscriber::fmt()
    .with_env_filter(
        tracing_subscriber::EnvFilter::from_default_env()   // honours RUST_LOG
            .add_directive(tracing::Level::INFO.into()),
    )
    .with_writer(std::io::stderr)
    .with_ansi(false)   // Claude Desktop writes stderr to a log file; no colour codes
    .init();
```

Claude Desktop captures each server's stderr into `~/Library/Logs/Claude/mcp-server-<NAME>.log` (plus `mcp.log` for connection events); `tail -n 20 -f ~/Library/Logs/Claude/mcp*.log` follows them (modelcontextprotocol.io connect-local-servers). Without `.with_ansi(false)` the file fills with escape codes, as seen in the second probe run.

MCP-level logging (`notifications/message` to the client, `logging/setLevel`) is separate: enable with `.enable_logging()` in capabilities and implement `set_level`; `LoggingLevel` has `Debug..Emergency` (`src/model.rs:2737`). Not needed for v1.

---

## 9. Registering the server in Claude Desktop (verified from modelcontextprotocol.io)

Config file on macOS: `~/Library/Application Support/Claude/claude_desktop_config.json` (Windows: `%APPDATA%\Claude\claude_desktop_config.json`). Reach it via Claude menu > Settings... > Developer > Edit Config, which creates the file if missing. Paths must be absolute. Fully quit and relaunch Claude Desktop after editing. Verify under the "+" (Add files, connectors, and more) button > Connectors > Manage connectors.

Snippet the "Connect to Claude" settings pane should render (substitute the real binary path; the `.app` bundle path is the stable one once we bundle):

```json
{
  "mcpServers": {
    "meetings": {
      "command": "/Applications/Meetings Tracker.app/Contents/MacOS/meetings-mcp",
      "args": [],
      "env": {
        "RUST_LOG": "info"
      }
    }
  }
}
```

Format facts from the doc: top-level `mcpServers` object keyed by a friendly name; each entry has `command`, optional `args` array, optional `env` object. During development point `command` at `target/release/meetings-mcp`.

**UNVERIFIED**: whether Claude Desktop also accepts `"type": "stdio"` in this file (Claude Code does); omit it for Desktop.

---

## 10. Registering in Claude Code (verified from code.claude.com/docs/en/mcp)

Syntax: `claude mcp add [options] <name> -- <command> [args...]`. Everything after `--` is the server command line. Options: `--transport stdio` (`-t`), `--scope local|project|user` (`-s`, default `local`), `--env KEY=value` (`-e`, repeatable). Put `--transport stdio` between the last `--env` and the server name, or the name is parsed as another env pair.

```bash
# user scope: available in every project, stored in ~/.claude.json
claude mcp add --transport stdio --scope user meetings \
  -- "/Applications/Meetings Tracker.app/Contents/MacOS/meetings-mcp"

# with an env var
claude mcp add --env RUST_LOG=info --transport stdio --scope user meetings \
  -- /path/to/meetings-mcp

# from JSON (same shape as Claude Desktop plus "type")
claude mcp add-json --scope user meetings \
  '{"type":"stdio","command":"/path/to/meetings-mcp","args":[],"env":{"RUST_LOG":"info"}}'

# import whatever is already in claude_desktop_config.json (macOS / WSL only)
claude mcp add-from-claude-desktop --scope user

claude mcp list          # shows health, e.g. "✔ Connected" / "✘ Failed to connect"
claude mcp get meetings
claude mcp remove meetings
```

Scopes and storage: `local` (default) and `user` are stored in `~/.claude.json` (local is keyed under the project path); `project` is written to `.mcp.json` at the repo root and is meant to be committed. Project `.mcp.json` format:

```json
{
  "mcpServers": {
    "meetings": {
      "type": "stdio",
      "command": "/path/to/meetings-mcp",
      "args": [],
      "env": { "RUST_LOG": "${RUST_LOG:-info}" }
    }
  }
}
```

`.mcp.json` supports `${VAR}` and `${VAR:-default}` expansion and a per-server `"timeout"` in milliseconds. Server names may contain only letters, digits, hyphens and underscores. Inside a session, `/mcp` shows status and lets you enable/disable/reconnect servers.

**UNVERIFIED** (section of the docs page not reached in this session): the exact `@server:scheme://path` syntax for pulling MCP resources into a Claude Code prompt and the `/mcp__server__prompt` slash-command mapping; the Claude Code docs do describe both features, so treat `meeting://<id>/transcript.md` resources as usable there, but check the syntax before writing it into the settings pane copy.

---

## 11. Recommendations for `mt-mcp`

1. Use the explicit `#[tool_router]` + `#[tool_handler] impl ServerHandler` form (section 3.2) because we need `list_resources`/`read_resource`; set `Implementation::new("meetings-mcp", env!("CARGO_PKG_VERSION"))` explicitly.
2. Typed params per tool: `ListMeetingsParams { from, to, query }`, `GetMeetingParams { id, from_ms, to_ms }`, `SearchParams { query, limit }`, `GetFramesParams { id, from_ms, to_ms }`, `GetFrameParams { id, frame }`. Doc-comment every field; it is what the model sees.
3. Mark all tools `annotations(read_only_hint = true, open_world_hint = false)` so clients can skip approval prompts where they honour hints.
4. `get_frame` returns `[text caption, image/jpeg]`; `get_frames` returns metadata only. Consider `Json<T>` for `list_meetings`/`search_transcripts` so clients get `structuredContent` with a schema.
5. Open `meetings.sqlite` read-only (`rusqlite` with `OpenFlags::SQLITE_OPEN_READ_ONLY`) so the desktop app and the MCP server never contend on writes.
6. `tracing` to stderr with `with_ansi(false)`; `RUST_LOG` passed through the client's `env` block.
7. The settings pane shows the Desktop JSON (section 9) and the `claude mcp add --transport stdio --scope user meetings -- <path>` command (section 10), both with the absolute path of the bundled binary.
