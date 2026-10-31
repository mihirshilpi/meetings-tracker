//! Offset helpers (BACKEND-SPEC 1.1 module list). Offsets are milliseconds relative to `meeting.started_at`.

/// Milliseconds since the meeting's `started_at`.
pub type OffsetMs = u64;

/// "mm:ss" (floor to seconds, zero-padded); "h:mm:ss" from one hour on. Same rule as `store::markdown::format_offset`.
pub fn format_mm_ss(ms: OffsetMs) -> String {
    todo!()
}

/// Parses "mm:ss", "h:mm:ss" or a bare number of seconds into milliseconds. `None` when malformed.
pub fn parse_offset(s: &str) -> Option<OffsetMs> {
    todo!()
}

/// `offset_ms` of `at` relative to `started_at`, clamped at 0.
pub fn offset_between(
    started_at: chrono::DateTime<chrono::Utc>,
    at: chrono::DateTime<chrono::Utc>,
) -> OffsetMs {
    todo!()
}
