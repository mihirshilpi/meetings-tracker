//! Test fixture: a complete storage root with one indexed meeting (BACKEND-SPEC 8.4). Feature `test-util`.

use camino::Utf8Path;

use crate::Result;
use crate::ids::MeetingId;

/// Builds `<dir>/meetings/<id>/{meeting.json,transcript.jsonl,transcript.md,frames/...}` and `<dir>/meetings.sqlite`
/// from deterministic fixture data (the 10-minute Teams call of section 7.1) and returns the meeting id.
pub fn build_fixture_root(dir: &Utf8Path) -> Result<MeetingId> {
    todo!()
}
