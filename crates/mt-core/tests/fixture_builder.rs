//! The `test-util` fixture root as other crates see it (BACKEND-SPEC 8.4): a storage root that `meetings-mcp` and
//! the Tauri crate can open read-only.
#![cfg(feature = "test-util")]

use camino::Utf8Path;
use mt_core::fixture_builder::{FIXTURE_ID, build_fixture_root, fixture_started_at};
use mt_core::index::Index;
use mt_core::ipc::SidebarScope;
use mt_core::paths::AppPaths;
use mt_core::store::MeetingStore;
use mt_core::store::frames::FrameIndex;
use mt_core::store::journal::scan_for_recovery;
use mt_core::store::meeting_json::MeetingJson;
use mt_core::store::transcript::read_transcript;

#[test]
fn fixture_root_is_complete_and_recovery_clean() {
    let d = tempfile::tempdir().expect("tempdir");
    let root = Utf8Path::from_path(d.path()).expect("utf8");
    let id = build_fixture_root(root).expect("build");
    assert_eq!(id.as_str(), FIXTURE_ID);

    let dir = root.join("meetings").join(FIXTURE_ID);
    let meeting = MeetingJson::read(&dir).expect("meeting.json");
    let (lines, torn) = read_transcript(&dir).expect("transcript");
    let frames = FrameIndex::load(&dir).expect("frames");
    assert!(!torn);
    assert_eq!(meeting.frame_count as usize, frames.len());
    assert!(
        lines
            .iter()
            .all(|l| meeting.speakers.iter().any(|s| s.key == l.speaker_key))
    );
    assert!(lines.iter().all(|l| !l.speaker_key.is_unresolved()));
    for f in &frames.frames {
        assert!(dir.join("frames").join(&f.file).is_file());
        assert!(dir.join("frames").join(&f.thumb).is_file());
    }
    assert!(dir.join("transcript.md").is_file());

    let ro = Index::open_ro(&root.join("meetings.sqlite")).expect("read-only index");
    let list = ro
        .list_meetings(SidebarScope::All, fixture_started_at(), 0)
        .expect("list");
    assert_eq!(list.len(), 1);
    assert!(
        ro.search("launch", SidebarScope::All, 50, fixture_started_at(), 0)
            .expect("search")
            .hits
            >= 1
    );
    let (count, bytes) = ro.count_and_bytes().expect("count");
    assert_eq!(count, 1);
    assert!(bytes > 0);

    let paths = AppPaths::for_root(root);
    let items = scan_for_recovery(&paths, &ro, &|_| false).expect("scan");
    assert!(
        items.is_empty(),
        "a fresh fixture needs no recovery: {items:?}"
    );

    let store = MeetingStore::new(paths);
    let detail = store.detail(&store.open(&id).expect("open"));
    assert_eq!(detail.summary.title.as_deref(), Some("Q4 planning sync"));
}
