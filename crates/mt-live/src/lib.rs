//! Live transcript feed: lets local agents follow a meeting while it is being recorded and push cards back into
//! the app. See `docs/LIVE-FEED.md` for the wire contract.
//!
//! The crate has no dependency on the app's own types: the app hands it the JSON payloads of the events it
//! already emits to its windows ([`Hub::ingest`]), and everything here is derived from those.

pub mod cards;
pub mod client;
pub mod config;
pub mod event;
pub mod hub;
pub mod server;
pub mod service;
pub mod sinks;

pub use cards::{Card, CardAction, CardKind, NewCard};
pub use config::LiveConfig;
pub use event::{LiveEvent, SCHEMA_VERSION, kinds};
pub use hub::{Hub, Page, Subscriber};
pub use service::{LiveFeed, LiveStatus};

/// Errors a caller can act on.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("too many cards; slow down")]
    RateLimited,
    #[error("not found")]
    NotFound,
    #[error("port {port} is unavailable: {source}")]
    Bind { port: u16, source: std::io::Error },
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("live feed is off or the app is not running")]
    Unavailable,
    #[error("request failed: {0}")]
    Http(String),
}

pub type Result<T> = std::result::Result<T, Error>;
