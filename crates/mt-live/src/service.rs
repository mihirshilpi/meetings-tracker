//! Owns the hub and whatever is running for the current settings: the server, the sinks and the card timer.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use serde::Serialize;
use serde_json::json;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::config::{
    CONFIG_FILE, ENDPOINT_FILE, FEED_FILE, LiveConfig, ensure_dir, new_token, write_private,
};
use crate::hub::{Hub, Subscriber};
use crate::server::{ServerState, serve};
use crate::{Error, Result, sinks};

/// What Settings shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LiveStatus {
    pub enabled: bool,
    /// The server is listening.
    pub running: bool,
    /// The port in use (differs from the configured one only in tests).
    pub port: u16,
    pub base_url: String,
    pub ws_url: String,
    pub sse_url: String,
    pub jsonl_path: String,
    pub endpoint_path: String,
    /// Streams connected right now.
    pub clients: usize,
    /// Why the server is not running although the feed is on.
    pub error: Option<String>,
}

struct Running {
    cancel: CancellationToken,
    tasks: Vec<JoinHandle<()>>,
    port: u16,
}

struct State {
    config: LiveConfig,
    running: Option<Running>,
    error: Option<String>,
}

pub struct LiveFeed {
    hub: Arc<Hub>,
    dir: PathBuf,
    state: tokio::sync::Mutex<State>,
    /// Mirror of `state.config` for synchronous readers.
    snapshot: parking_lot::Mutex<(LiveConfig, Option<u16>, Option<String>)>,
    allow_any_port: bool,
}

impl LiveFeed {
    /// `dir` is `<support>/live`. Loads the saved settings; nothing runs until [`LiveFeed::start`].
    pub fn new(dir: impl Into<PathBuf>) -> Arc<Self> {
        Self::build(dir.into(), false)
    }

    /// For tests: port 0 (any free port) is allowed.
    pub fn new_for_tests(dir: impl Into<PathBuf>) -> Arc<Self> {
        Self::build(dir.into(), true)
    }

    fn build(dir: PathBuf, allow_any_port: bool) -> Arc<Self> {
        let config = LiveConfig::load(&dir);
        Arc::new(Self {
            hub: Hub::new(),
            snapshot: parking_lot::Mutex::new((config.clone(), None, None)),
            state: tokio::sync::Mutex::new(State {
                config,
                running: None,
                error: None,
            }),
            dir,
            allow_any_port,
        })
    }

    pub fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn config(&self) -> LiveConfig {
        self.snapshot.lock().0.clone()
    }

    pub fn status(&self) -> LiveStatus {
        let (config, port, error) = self.snapshot.lock().clone();
        let p = port.unwrap_or(config.port);
        LiveStatus {
            enabled: config.enabled,
            running: port.is_some(),
            port: p,
            base_url: format!("http://127.0.0.1:{p}"),
            ws_url: format!("ws://127.0.0.1:{p}/v1/ws"),
            sse_url: format!("http://127.0.0.1:{p}/v1/events"),
            jsonl_path: self.dir.join(FEED_FILE).display().to_string(),
            endpoint_path: self.dir.join(ENDPOINT_FILE).display().to_string(),
            clients: self.hub.clients(),
            error,
        }
    }

    /// Starts whatever the saved settings ask for. Call once at launch.
    pub async fn start(&self) -> LiveStatus {
        let mut st = self.state.lock().await;
        let config = st.config.clone();
        self.run(&mut st, config).await;
        drop(st);
        self.status()
    }

    /// Validates, saves and applies new settings. On a validation error nothing changes.
    pub async fn apply(&self, config: LiveConfig) -> Result<LiveStatus> {
        let config = config.validated(self.allow_any_port)?;
        let mut st = self.state.lock().await;
        ensure_dir(&self.dir)?;
        config.save(&self.dir)?;
        self.run(&mut st, config).await;
        drop(st);
        Ok(self.status())
    }

    /// Replaces the token; every client must be given the new one.
    pub async fn regenerate_token(&self) -> Result<LiveStatus> {
        let mut config = self.config();
        config.token = new_token();
        self.apply(config).await
    }

    /// Stops everything (app quit). Settings are kept.
    pub async fn shutdown(&self) {
        let mut st = self.state.lock().await;
        self.stop(&mut st).await;
        self.snapshot.lock().1 = None;
    }

    async fn stop(&self, st: &mut State) {
        if let Some(r) = st.running.take() {
            r.cancel.cancel();
            for t in r.tasks {
                // Streams end on the cancel signal; do not let one stuck client hold the app.
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), t).await;
            }
        }
        let _ = std::fs::remove_file(self.dir.join(ENDPOINT_FILE));
    }

    async fn run(&self, st: &mut State, config: LiveConfig) {
        self.stop(st).await;
        st.error = None;
        self.hub
            .set_options(config.enabled, config.include_partials, config.cards);
        if config.enabled {
            match self.launch(&config).await {
                Ok(r) => st.running = Some(r),
                Err(e) => {
                    tracing::warn!(error = %e, "live feed: could not start");
                    st.error = Some(match &e {
                        Error::Bind { port, .. } => {
                            format!(
                                "Port {port} is in use by another app. Choose a different port."
                            )
                        }
                        other => other.to_string(),
                    });
                }
            }
        } else {
            // Off means off: leave no transcript text or address behind.
            let _ = std::fs::remove_file(self.dir.join(FEED_FILE));
        }
        st.config = config.clone();
        *self.snapshot.lock() = (
            config,
            st.running.as_ref().map(|r| r.port),
            st.error.clone(),
        );
    }

    async fn launch(&self, config: &LiveConfig) -> Result<Running> {
        ensure_dir(&self.dir)?;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", config.port))
            .await
            .map_err(|source| Error::Bind {
                port: config.port,
                source,
            })?;
        let port = listener.local_addr()?.port();
        let cancel = CancellationToken::new();
        let mut tasks = Vec::new();

        let state = ServerState {
            hub: self.hub.clone(),
            token: Arc::from(config.token.as_str()),
            cancel: cancel.clone(),
        };
        tasks.push(tokio::spawn(async move {
            if let Err(e) = serve(listener, state).await {
                tracing::warn!(error = %e, "live feed: server stopped");
            }
        }));

        if config.jsonl {
            tasks.push(tokio::spawn(sinks::run_jsonl(
                Subscriber::new(&self.hub, None, false),
                self.dir.join(FEED_FILE),
                cancel.clone(),
            )));
        } else {
            let _ = std::fs::remove_file(self.dir.join(FEED_FILE));
        }
        if let Some(url) = &config.webhook_url {
            tasks.push(tokio::spawn(sinks::run_webhook(
                self.hub.clone(),
                Subscriber::new(&self.hub, None, false),
                url.clone(),
                config.token.clone(),
                cancel.clone(),
            )));
        }
        {
            let (hub, cancel) = (self.hub.clone(), cancel.clone());
            tasks.push(tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
                loop {
                    tokio::select! {
                        _ = tick.tick() => hub.expire_cards(),
                        () = cancel.cancelled() => return,
                    }
                }
            }));
        }

        // Local tools (meetings-mcp, scripts) find the server and its token here.
        let endpoint = json!({
            "v": crate::SCHEMA_VERSION,
            "pid": std::process::id(),
            "port": port,
            "base_url": format!("http://127.0.0.1:{port}"),
            "ws_url": format!("ws://127.0.0.1:{port}/v1/ws"),
            "sse_url": format!("http://127.0.0.1:{port}/v1/events"),
            "jsonl_path": config.jsonl.then(|| self.dir.join(FEED_FILE).display().to_string()),
            "token": config.token,
            "epoch": self.hub.epoch(),
            "started_at": Utc::now(),
        });
        write_private(
            &self.dir.join(ENDPOINT_FILE),
            &serde_json::to_vec_pretty(&endpoint).unwrap_or_default(),
        )?;
        tracing::info!(port, "live feed: listening on 127.0.0.1");
        Ok(Running {
            cancel,
            tasks,
            port,
        })
    }
}

/// `<support>/live/config.json` exists (the feed has been set up at least once).
pub fn is_configured(dir: &Path) -> bool {
    dir.join(CONFIG_FILE).is_file()
}
