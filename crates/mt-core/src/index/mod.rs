//! SQLite index over the meeting folders (BACKEND-SPEC 1.1.13, 1.1.14, 5.6). Rebuildable from the folders.

pub mod queries;
pub mod schema;

use camino::Utf8Path;

use crate::Result;

/// rusqlite connection wrapper. One rw connection per process (the app); `meetings-mcp` opens read-only.
pub struct Index {
    conn: rusqlite::Connection,
    read_only: bool,
}

impl Index {
    /// WAL, busy_timeout 5000, foreign_keys on, runs `migrate()`.
    pub fn open_rw(path: &Utf8Path) -> Result<Self> {
        todo!()
    }

    /// SQLITE_OPEN_READ_ONLY; mt-mcp uses this; fails if schema_version > known (returns `Error::Sqlite` with a
    /// clear message).
    pub fn open_ro(path: &Utf8Path) -> Result<Self> {
        todo!()
    }

    /// In-memory rw index (tests).
    pub fn open_memory() -> Result<Self> {
        todo!()
    }

    /// Returns the schema version (BACKEND-SPEC 5.6).
    pub fn migrate(&mut self) -> Result<u32> {
        todo!()
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn connection(&self) -> &rusqlite::Connection {
        &self.conn
    }
}
