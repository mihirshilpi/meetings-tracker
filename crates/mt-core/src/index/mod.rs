//! SQLite index over the meeting folders (BACKEND-SPEC 1.1.13, 1.1.14, 5.6). Rebuildable from the folders.
//!
//! The index is never the source of truth: every row can be recomputed from a meeting folder, and
//! [`Index::rebuild`] does exactly that.

pub mod advanced;
pub mod groups;
pub mod queries;
pub mod query_lang;
pub mod schema;
pub mod semantic;

use std::time::Duration;

use camino::Utf8Path;
use rusqlite::{Connection, OpenFlags};

use crate::Result;

/// `busy_timeout` for every connection (BACKEND-SPEC 5.6).
pub const BUSY_TIMEOUT_MS: u64 = 5_000;

/// rusqlite connection wrapper. One rw connection per process (the app); `meetings-mcp` opens read-only.
pub struct Index {
    conn: rusqlite::Connection,
    read_only: bool,
}

/// `rusqlite::Error` carrying a human-readable message (for schema problems found on open).
fn schema_error(code: std::ffi::c_int, msg: String) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), Some(msg))
}

impl Index {
    /// WAL, busy_timeout 5000, foreign_keys on, runs `migrate()`. Creates the file (and its parent dir) if missing.
    pub fn open_rw(path: &Utf8Path) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_str().is_empty()) {
            crate::paths::create_private_dir_all(parent)?;
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Self::init_rw(conn)
    }

    /// SQLITE_OPEN_READ_ONLY; mt-mcp uses this; fails if schema_version > known (returns `Error::Sqlite` with a
    /// clear message).
    ///
    /// An index that has never been migrated (version 0) is also refused: there is nothing to read yet.
    pub fn open_ro(path: &Utf8Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let version = read_version(&conn)?;
        if version > schema::SCHEMA_VERSION {
            return Err(schema_error(
                rusqlite::ffi::SQLITE_MISMATCH,
                format!(
                    "index {path} has schema version {version}, newer than this build understands ({}); update the app",
                    schema::SCHEMA_VERSION
                ),
            )
            .into());
        }
        if version == 0 {
            return Err(schema_error(
                rusqlite::ffi::SQLITE_MISMATCH,
                format!("index {path} is not initialised (schema version 0); start the app once"),
            )
            .into());
        }
        if version < schema::SCHEMA_VERSION {
            // A read-only connection cannot migrate, and this build's queries name newer columns.
            return Err(schema_error(
                rusqlite::ffi::SQLITE_MISMATCH,
                format!(
                    "index {path} has schema version {version}, older than this build needs ({}); start the app once",
                    schema::SCHEMA_VERSION
                ),
            )
            .into());
        }
        tracing::debug!(%path, version, "index opened read-only");
        Ok(Self {
            conn,
            read_only: true,
        })
    }

    /// In-memory rw index (tests).
    pub fn open_memory() -> Result<Self> {
        Self::init_rw(Connection::open_in_memory()?)
    }

    fn init_rw(conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))?;
        conn.execute_batch(schema::PRAGMAS_RW)?;
        let mut index = Self {
            conn,
            read_only: false,
        };
        index.migrate()?;
        index.ensure_semantic_schema()?;
        Ok(index)
    }

    /// Returns the schema version (BACKEND-SPEC 5.6).
    ///
    /// Applies every step of [`schema::MIGRATIONS`] above the stored `user_version`, each in its own transaction
    /// together with the version bump. Idempotent; a newer-than-known database is refused.
    pub fn migrate(&mut self) -> Result<u32> {
        let mut version = read_version(&self.conn)?;
        if version > schema::SCHEMA_VERSION {
            return Err(schema_error(
                rusqlite::ffi::SQLITE_MISMATCH,
                format!(
                    "index schema version {version} is newer than this build ({})",
                    schema::SCHEMA_VERSION
                ),
            )
            .into());
        }
        while version < schema::SCHEMA_VERSION {
            let step = schema::MIGRATIONS[version as usize];
            let next = version + 1;
            let tx = self.conn.transaction()?;
            tx.execute_batch(step)?;
            tx.execute("DELETE FROM schema_version", [])?;
            tx.execute("INSERT INTO schema_version (version) VALUES (?1)", [next])?;
            tx.execute_batch(&format!("PRAGMA user_version = {next};"))?;
            tx.commit()?;
            tracing::info!(from = version, to = next, "index migrated");
            version = next;
        }
        Ok(version)
    }

    /// True for a connection opened with [`Index::open_ro`].
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// The underlying connection, for read queries the typed API does not cover.
    pub fn connection(&self) -> &rusqlite::Connection {
        &self.conn
    }
}

fn read_version(conn: &Connection) -> Result<u32> {
    let v: i64 = conn.query_row(schema::READ_VERSION, [], |r| r.get(0))?;
    Ok(u32::try_from(v).unwrap_or(u32::MAX))
}
