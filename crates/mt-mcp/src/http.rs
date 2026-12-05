//! `meetings-mcp --http`: the same server over MCP Streamable HTTP, for clients that cannot start a process.
//!
//! The listener is loopback only and every request must carry `Authorization: Bearer <token>`, the token of
//! `<support dir>/mcp/http-token` (created on first use, readable by the owner only). Requests with a browser
//! `Origin` are refused unless that origin was allowed on the command line, and the `Host` header must name this
//! machine (both checks are rmcp's; they stop a web page from reaching the port through DNS rebinding). Both protocol
//! forms are served: the stateless one of 2026-07-28 and the session handshake of older clients.

use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use bytes::Bytes;
use camino::{Utf8Path, Utf8PathBuf};
use http::{Method, Request, Response, StatusCode, header};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tower_service::Service as _;

use crate::server::MeetingsServer;

/// Default port (unassigned by IANA; the live feed uses 47821).
pub const DEFAULT_PORT: u16 = 8737;
/// The one path that speaks MCP.
pub const MCP_PATH: &str = "/mcp";
/// Folder under the support dir that holds the token.
pub const MCP_DIR: &str = "mcp";
pub const TOKEN_FILE: &str = "http-token";
const TOKEN_BYTES: usize = 32;

/// Options of `--http`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpOptions {
    pub port: u16,
    /// Browser origins allowed to call the server, e.g. `http://localhost:5173`. Empty: no browser may.
    pub allowed_origins: Vec<String>,
}

impl Default for HttpOptions {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            allowed_origins: Vec::new(),
        }
    }
}

/// `<support dir>/mcp/http-token`.
pub fn token_path(support_dir: &Utf8Path) -> Utf8PathBuf {
    support_dir.join(MCP_DIR).join(TOKEN_FILE)
}

fn new_token() -> std::io::Result<String> {
    use std::io::Read as _;
    let mut raw = [0u8; TOKEN_BYTES];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

fn write_private(path: &Utf8Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    let tmp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut f = options.open(&tmp)?;
    f.write_all(contents.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// The token in `path`, created when the file is missing or empty. `rotate` always replaces it.
pub fn load_or_create_token(path: &Utf8Path, rotate: bool) -> std::io::Result<String> {
    if !rotate && let Ok(existing) = std::fs::read_to_string(path) {
        let existing = existing.trim();
        if existing.len() >= 32 && existing.bytes().all(|b| b.is_ascii_graphic()) {
            return Ok(existing.to_owned());
        }
    }
    let token = new_token()?;
    write_private(path, &format!("{token}\n"))?;
    Ok(token)
}

/// Compares without stopping at the first difference.
fn same_secret(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// True when `value` is `Bearer <token>`.
pub(crate) fn authorised(value: Option<&[u8]>, token: &str) -> bool {
    let Some(value) = value else {
        return false;
    };
    let Some(given) = value
        .strip_prefix(b"Bearer ")
        .or_else(|| value.strip_prefix(b"bearer "))
    else {
        return false;
    };
    same_secret(given.trim_ascii(), token.as_bytes())
}

type Body = BoxBody<Bytes, Infallible>;

fn plain(status: StatusCode, message: &'static str) -> Response<Body> {
    let mut r = Response::new(Full::new(Bytes::from_static(message.as_bytes())).boxed());
    *r.status_mut() = status;
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r
}

/// A bound listener ready to serve.
pub struct HttpServer {
    listener: TcpListener,
    addr: SocketAddr,
    token: Arc<str>,
    service: StreamableHttpService<MeetingsServer, LocalSessionManager>,
    cancel: CancellationToken,
}

impl HttpServer {
    /// Binds `127.0.0.1:port` (0 picks a free port) and prepares the MCP service.
    pub async fn bind(
        server: MeetingsServer,
        options: &HttpOptions,
        token: String,
    ) -> anyhow::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, options.port))
            .await
            .map_err(|e| {
                anyhow::anyhow!(
                    "cannot listen on 127.0.0.1:{}: {e} (is another meetings-mcp --http running? choose another with --port)",
                    options.port
                )
            })?;
        let addr = listener.local_addr()?;
        let cancel = CancellationToken::new();
        let mut config =
            StreamableHttpServerConfig::default().with_cancellation_token(cancel.child_token());
        config = if options.allowed_origins.is_empty() {
            config.enforce_origin_validation()
        } else {
            config.with_allowed_origins(options.allowed_origins.iter().cloned())
        };
        let service = StreamableHttpService::new(
            move || Ok(server.share()),
            Arc::new(LocalSessionManager::default()),
            config,
        );
        Ok(Self {
            listener,
            addr,
            token: token.into(),
            service,
            cancel,
        })
    }

    /// `http://127.0.0.1:<port>/mcp`
    pub fn url(&self) -> String {
        format!("http://{}{MCP_PATH}", self.addr)
    }

    /// Cancelling this stops [`Self::run`].
    pub fn cancellation_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Accepts connections until cancelled.
    pub async fn run(self) -> anyhow::Result<()> {
        let Self {
            listener,
            token,
            service,
            cancel,
            ..
        } = self;
        loop {
            let (stream, peer) = tokio::select! {
                () = cancel.cancelled() => return Ok(()),
                accepted = listener.accept() => match accepted {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!(error = %e, "accept failed");
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        continue;
                    }
                },
            };
            if !peer.ip().is_loopback() {
                tracing::warn!(%peer, "refusing a connection that is not from this machine");
                continue;
            }
            let (token, service, cancel) = (Arc::clone(&token), service.clone(), cancel.clone());
            tokio::spawn(async move {
                let handler = hyper::service::service_fn(
                    move |request: Request<hyper::body::Incoming>| {
                        let (token, mut service) = (Arc::clone(&token), service.clone());
                        async move {
                            if request.uri().path() != MCP_PATH {
                                return Ok::<_, Infallible>(plain(
                                    StatusCode::NOT_FOUND,
                                    "meetings-mcp serves MCP at /mcp only\n",
                                ));
                            }
                            // The origin and host checks run inside rmcp for every method; the token is checked
                            // first so an unauthenticated caller learns nothing else.
                            let auth = request
                                .headers()
                                .get(header::AUTHORIZATION)
                                .map(|v| v.as_bytes());
                            if request.method() != Method::OPTIONS && !authorised(auth, &token) {
                                let mut r = plain(
                                    StatusCode::UNAUTHORIZED,
                                    "missing or wrong token: send \"Authorization: Bearer <token>\" with the output of `meetings-mcp token`\n",
                                );
                                r.headers_mut().insert(
                                    header::WWW_AUTHENTICATE,
                                    header::HeaderValue::from_static(
                                        "Bearer realm=\"meetings-mcp\"",
                                    ),
                                );
                                return Ok(r);
                            }
                            service.call(request).await
                        }
                    },
                );
                let builder = Builder::new(TokioExecutor::new());
                let conn = builder.serve_connection(TokioIo::new(stream), handler);
                tokio::pin!(conn);
                tokio::select! {
                    result = conn.as_mut() => {
                        if let Err(e) = result {
                            tracing::debug!(%peer, error = %e, "connection ended with an error");
                        }
                    }
                    () = cancel.cancelled() => conn.as_mut().graceful_shutdown(),
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_created_once_private_and_rotatable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let support = Utf8Path::from_path(dir.path()).expect("utf8");
        let path = token_path(support);
        let first = load_or_create_token(&path, false).expect("create");
        assert_eq!(first.len(), TOKEN_BYTES * 2);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(load_or_create_token(&path, false).expect("reuse"), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let rotated = load_or_create_token(&path, true).expect("rotate");
        assert_ne!(rotated, first);
        std::fs::write(&path, "short\n").expect("corrupt");
        assert_ne!(
            load_or_create_token(&path, false).expect("replace"),
            "short"
        );
    }

    #[test]
    fn only_the_exact_bearer_token_is_authorised() {
        let token = "a".repeat(64);
        let header = format!("Bearer {token}");
        assert!(authorised(Some(header.as_bytes()), &token));
        assert!(authorised(
            Some(format!("bearer {token} ").as_bytes()),
            &token
        ));
        assert!(!authorised(None, &token));
        assert!(!authorised(Some(token.as_bytes()), &token));
        assert!(!authorised(Some(b"Bearer "), &token));
        assert!(!authorised(
            Some(format!("Bearer {}b", &token[1..]).as_bytes()),
            &token
        ));
        assert!(!authorised(
            Some(format!("Basic {token}").as_bytes()),
            &token
        ));
    }
}
