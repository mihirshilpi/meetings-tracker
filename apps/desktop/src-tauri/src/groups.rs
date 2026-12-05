//! App side of meeting groups: the glue between `groups.json`, the meeting folders and the index.
//!
//! Pure logic (no Tauri), so it is tested on Linux; the commands in `commands/groups.rs` are thin wrappers.
//! Every edit of `groups.json` happens under [`edit_lock`] so two commands cannot interleave a read-modify-write.

use chrono::Local;
use mt_core::AppPaths;
use mt_core::groups::{GroupSource, GroupsFile};
use mt_core::ids::MeetingId;
use mt_core::index::Index;
use mt_core::ipc;
use mt_core::store::MeetingStore;
use mt_core::store::meeting_json::MeetingJson;
use parking_lot::{Mutex, MutexGuard};

static EDIT_LOCK: Mutex<()> = Mutex::new(());

/// Serialises every read-modify-write of `groups.json`.
pub fn edit_lock() -> MutexGuard<'static, ()> {
    EDIT_LOCK.lock()
}

/// `groups.json`, or no groups when the file cannot be read (logged; the file is left alone).
pub fn load_or_empty(paths: &AppPaths) -> GroupsFile {
    GroupsFile::load(paths).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "groups.json unreadable; continuing without groups");
        GroupsFile::default()
    })
}

/// Refreshes the index's `groups` mirror from `groups.json` (app start, storage move, every edit).
pub fn sync_mirror(index: &mut Index, paths: &AppPaths) {
    if let Err(e) = index.sync_groups(&load_or_empty(paths)) {
        tracing::warn!(error = %e, "groups mirror not refreshed");
    }
}

/// The sidebar's view: groups in order with their meeting counts.
pub fn group_list(index: &Index, paths: &AppPaths) -> crate::Result<ipc::GroupList> {
    Ok(index.group_list(&load_or_empty(paths))?)
}

/// Files a meeting that just finished (or was re-processed) according to the rules. Returns whether it changed.
/// Never fails the caller: a meeting without a group is a fine outcome.
pub fn apply_rules_to(meeting: &mut MeetingJson, paths: &AppPaths) -> bool {
    let file = load_or_empty(paths);
    if file.groups.is_empty() && meeting.group_id.is_none() {
        return false;
    }
    let changed = file.apply_rules(meeting, &Local);
    if changed {
        tracing::info!(meeting = %meeting.id, group = ?meeting.group_id, "meeting filed by rule");
    }
    changed
}

/// Re-files every stored meeting with `file`'s rules. Meetings `skip` returns true for (the one being recorded,
/// ones being processed) are left to their owner. Returns the ids that changed.
pub fn refile_all(
    paths: &AppPaths,
    index: &Mutex<Index>,
    file: &GroupsFile,
    skip: &dyn Fn(&MeetingId) -> bool,
) -> crate::Result<Vec<MeetingId>> {
    let dirs = mt_core::store::journal::list_meeting_dirs(&paths.meetings_dir)?;
    let mut changed = Vec::new();
    for (id, dir) in dirs {
        if id.is_test() || skip(&id) {
            continue;
        }
        let Ok(mut meeting) = MeetingJson::read(&dir) else {
            continue; // unreadable folders are shown as such; nothing to file
        };
        if !file.apply_rules(&mut meeting, &Local) {
            continue;
        }
        if let Err(e) = meeting.write(&dir) {
            tracing::warn!(meeting = %id, error = %e, "refile: meeting.json not written");
            continue;
        }
        meeting.id = id.clone();
        if let Err(e) = index.lock().upsert_meeting(&meeting, &dir, false) {
            tracing::warn!(meeting = %id, error = %e, "refile: index row not updated");
        }
        changed.push(id);
    }
    tracing::info!(changed = changed.len(), "meetings re-filed by rule");
    Ok(changed)
}

/// Puts one stored meeting in `group_id` (`None`: no group) by the user's hand and updates its index row.
pub fn set_stored_meeting_group(
    paths: &AppPaths,
    index: &Mutex<Index>,
    id: &MeetingId,
    group_id: Option<String>,
) -> crate::Result<ipc::MeetingSummary> {
    if let Some(g) = &group_id
        && !load_or_empty(paths).contains(g)
    {
        return Err(crate::Error::Internal(format!("no group {g}")));
    }
    let store = MeetingStore::new(paths.clone());
    let (meeting, _changed) = store.set_group(id, group_id, GroupSource::User)?;
    let dir = store.meeting_dir(id);
    let mut idx = index.lock();
    idx.upsert_meeting(&meeting, &dir, false)?;
    Ok(idx.get_summary(id)?)
}

#[cfg(test)]
mod tests {
    use camino::Utf8Path;
    use chrono::Utc;
    use mt_core::groups::{Condition, GroupRules, MatchMode};
    use mt_core::ipc::{App, EngineKind};

    use super::*;

    fn title_rule(text: &str) -> GroupRules {
        GroupRules {
            match_mode: MatchMode::Any,
            conditions: vec![Condition::TitleContains { text: text.into() }],
        }
    }

    fn add_meeting(paths: &AppPaths, index: &Mutex<Index>, id: &str, title: &str) -> MeetingId {
        let id = MeetingId::parse(id).expect("id");
        let mut m = MeetingJson::new(
            id.clone(),
            App::Teams,
            Utc::now(),
            None,
            EngineKind::Orukeet,
        );
        m.title = Some(title.to_owned());
        let dir = MeetingStore::new(paths.clone()).create(&m).expect("create");
        index
            .lock()
            .upsert_meeting(&m, &dir, false)
            .expect("upsert");
        id
    }

    fn setup() -> (tempfile::TempDir, AppPaths, Mutex<Index>) {
        let d = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::for_root(Utf8Path::from_path(d.path()).expect("utf8"));
        paths.ensure_dirs().expect("dirs");
        (d, paths, Mutex::new(Index::open_memory().expect("index")))
    }

    #[test]
    fn refile_assign_and_delete_round_trip() {
        let (_d, paths, index) = setup();
        let standup = add_meeting(
            &paths,
            &index,
            "2026-10-31T14-02-11Z-aaaaaa",
            "Daily standup",
        );
        let review = add_meeting(
            &paths,
            &index,
            "2026-10-31T15-02-11Z-bbbbbb",
            "Budget review",
        );
        let live = add_meeting(
            &paths,
            &index,
            "2026-10-31T16-02-11Z-cccccc",
            "Standup (live)",
        );

        let mut file = GroupsFile::default();
        let g = file
            .create("Standups", None, None, title_rule("standup"), Utc::now())
            .expect("group");
        let manual = file
            .create("Finance", None, None, GroupRules::default(), Utc::now())
            .expect("group");
        file.save(&paths).expect("save");
        sync_mirror(&mut index.lock(), &paths);

        // Rules file the matching meeting; the skipped (live) one is left alone.
        let changed = refile_all(&paths, &index, &file, &|id| id == &live).expect("refile");
        assert_eq!(changed, vec![standup.clone()]);
        let dir = paths.meeting_dir(&standup);
        let on_disk = MeetingJson::read(&dir).expect("read");
        assert_eq!(on_disk.group_id.as_deref(), Some(g.id.as_str()));
        assert_eq!(on_disk.group_source, GroupSource::Rule);
        assert!(
            refile_all(&paths, &index, &file, &|_| false)
                .expect("again")
                .contains(&live)
        );
        assert!(
            refile_all(&paths, &index, &file, &|_| false)
                .expect("idempotent")
                .is_empty()
        );

        // A choice by hand is written to the folder and the index, and survives a re-file.
        let s = set_stored_meeting_group(&paths, &index, &review, Some(manual.id.clone()))
            .expect("set");
        assert_eq!(s.group_id.as_deref(), Some(manual.id.as_str()));
        let s = set_stored_meeting_group(&paths, &index, &standup, None).expect("clear");
        assert_eq!(s.group_id, None);
        assert!(
            refile_all(&paths, &index, &file, &|_| false)
                .expect("refile")
                .is_empty()
        );
        assert!(set_stored_meeting_group(&paths, &index, &review, Some("g-nope".into())).is_err());

        let list = group_list(&index.lock(), &paths).expect("list");
        assert_eq!(
            list.groups
                .iter()
                .map(|g| g.meeting_count)
                .collect::<Vec<_>>(),
            vec![1, 1]
        );
        assert_eq!(list.ungrouped, 1);

        // Deleting a group releases its meetings, including ones put there by hand.
        assert!(file.delete(&manual.id));
        file.save(&paths).expect("save");
        let changed = refile_all(&paths, &index, &file, &|_| false).expect("refile");
        assert_eq!(changed, vec![review.clone()]);
        let on_disk = MeetingJson::read(&paths.meeting_dir(&review)).expect("read");
        assert_eq!(
            (on_disk.group_id, on_disk.group_source),
            (None, GroupSource::None)
        );

        // The index can be rebuilt from the folders and tells the same story.
        index.lock().rebuild(&paths.meetings_dir).expect("rebuild");
        let list = group_list(&index.lock(), &paths).expect("list");
        assert_eq!(list.groups.len(), 1);
        assert_eq!(list.groups[0].meeting_count, 1);
        assert_eq!(list.ungrouped, 2);
    }

    #[test]
    fn finished_meeting_is_filed_once_groups_exist() {
        let (_d, paths, _index) = setup();
        let id = MeetingId::parse("2026-10-31T14-02-11Z-aaaaaa").expect("id");
        let mut m = MeetingJson::new(id, App::Teams, Utc::now(), None, EngineKind::Orukeet);
        m.title = Some("Acme client call".into());
        assert!(!apply_rules_to(&mut m, &paths), "no groups yet");

        let mut file = GroupsFile::default();
        let g = file
            .create("Clients", None, None, title_rule("client"), Utc::now())
            .expect("group");
        file.save(&paths).expect("save");
        assert!(apply_rules_to(&mut m, &paths));
        assert_eq!(m.group_id.as_deref(), Some(g.id.as_str()));
        assert!(!apply_rules_to(&mut m, &paths));

        // An unreadable groups.json files nothing and is not overwritten.
        std::fs::write(mt_core::groups::groups_path(&paths), "{").expect("write");
        let mut other = m.clone();
        other.group_id = None;
        other.group_source = GroupSource::None;
        assert!(!apply_rules_to(&mut other, &paths));
        assert_eq!(
            std::fs::read_to_string(mt_core::groups::groups_path(&paths)).expect("read"),
            "{"
        );
    }
}
