//! SQL text per schema version (BACKEND-SPEC 5.6).

pub const SCHEMA_VERSION: u32 = 1;

/// Full schema for version 1: `meetings`, `segments`, `frames`, the three FTS5 tables (`segments_fts`,
/// `meetings_fts`, `frames_fts`) and the triggers that keep them in sync.
pub const SCHEMA_V1: &str = r#"
-- SPEC-GAP: filled in by WP1 from BACKEND-SPEC 5.6
"#;

/// Statement that reads the stored schema version (`PRAGMA user_version`).
pub const READ_VERSION: &str = "PRAGMA user_version";
