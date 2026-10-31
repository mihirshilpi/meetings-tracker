//! The one `Error` enum of `mt-core` (BACKEND-SPEC 1.1.1).

use crate::ids::{MeetingId, SpeakerKey};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io: {path}: {source}")]
    Io {
        path: camino::Utf8PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("json: {path}: {source}")]
    Json {
        path: camino::Utf8PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("meeting not found: {0}")]
    MeetingNotFound(MeetingId),
    #[error("meeting folder unreadable: {id}: {reason}")]
    Unreadable { id: MeetingId, reason: String },
    #[error("invalid id: {0}")]
    InvalidId(String),
    #[error("settings: {0}")]
    Settings(String),
    #[error("disk full: {free_bytes} bytes free at {path}")]
    DiskFull {
        path: camino::Utf8PathBuf,
        free_bytes: u64,
    },
    #[error("journal: {0}")]
    Journal(String),
    #[error("speaker not found: {0}")]
    SpeakerNotFound(SpeakerKey),
}

pub type Result<T> = std::result::Result<T, Error>;
