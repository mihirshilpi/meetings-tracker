//! Index side of meeting groups (schema version 2): the `groups` mirror table and per-group counts.
//!
//! `groups.json` and each `meeting.json` are the truth (see [`crate::groups`]); everything here can be recomputed.

use std::collections::HashMap;

use rusqlite::params;

use super::Index;
use crate::Result;
use crate::groups::{GroupSource, GroupsFile};
use crate::ids::MeetingId;
use crate::ipc;

impl Index {
    /// Replaces the `groups` mirror table with `file`, in one transaction.
    pub fn sync_groups(&mut self, file: &GroupsFile) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM groups", [])?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO groups (id, name, colour_index, icon, position, rules_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (position, g) in file.groups.iter().enumerate() {
                let rules = serde_json::to_string(&g.rules).unwrap_or_else(|_| "{}".into());
                stmt.execute(params![
                    g.id,
                    g.name,
                    i64::from(g.colour_index),
                    g.icon,
                    i64::try_from(position).unwrap_or(i64::MAX),
                    rules,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Meetings per `group_id` (unreadable rows excluded), plus the total number of readable meetings.
    pub fn group_counts(&self) -> Result<(HashMap<String, u64>, u64)> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT group_id, COUNT(*) FROM meetings WHERE unreadable = 0 GROUP BY group_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
        })?;
        let mut counts = HashMap::new();
        let mut total = 0u64;
        for row in rows {
            let (id, n) = row?;
            let n = u64::try_from(n).unwrap_or(0);
            total += n;
            if let Some(id) = id {
                counts.insert(id, n);
            }
        }
        Ok((counts, total))
    }

    /// `file` with meeting counts, for the sidebar. A meeting whose group no longer exists counts as ungrouped.
    pub fn group_list(&self, file: &GroupsFile) -> Result<ipc::GroupList> {
        let (counts, total) = self.group_counts()?;
        let mut grouped = 0u64;
        let groups = file
            .groups
            .iter()
            .map(|g| {
                let meeting_count = counts.get(&g.id).copied().unwrap_or(0);
                grouped += meeting_count;
                ipc::GroupInfo {
                    id: g.id.clone(),
                    name: g.name.clone(),
                    colour_index: g.colour_index,
                    icon: g.icon.clone(),
                    rules: g.rules.clone(),
                    meeting_count,
                }
            })
            .collect();
        Ok(ipc::GroupList {
            groups,
            ungrouped: total.saturating_sub(grouped),
        })
    }

    /// Ids of the meetings in group `group_id`, newest first.
    pub fn meetings_in_group(&self, group_id: &str) -> Result<Vec<MeetingId>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM meetings WHERE group_id = ?1 ORDER BY started_at_unix DESC, id DESC",
        )?;
        let rows = stmt.query_map([group_id], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(id) = MeetingId::parse(&row?) {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// `(group_id, group_source)` of one meeting; `None` when there is no such row.
    pub fn meeting_group(&self, id: &MeetingId) -> Result<Option<(Option<String>, GroupSource)>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row(
                "SELECT group_id, group_source FROM meetings WHERE id = ?1",
                [id.as_str()],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .map(|(g, s)| {
                let source = serde_json::from_value(serde_json::Value::String(s))
                    .unwrap_or(GroupSource::None);
                (g, source)
            }))
    }
}

#[cfg(test)]
mod tests {
    use camino::Utf8Path;
    use chrono::Utc;

    use super::*;
    use crate::groups::{Condition, GroupRules, MatchMode};
    use crate::ipc::{App, EngineKind};
    use crate::store::meeting_json::MeetingJson;

    fn meeting(id: &str, group: Option<&str>, source: GroupSource) -> MeetingJson {
        let mut m = MeetingJson::new(
            MeetingId::parse(id).expect("id"),
            App::Teams,
            "2026-10-31T14:02:11Z".parse().expect("time"),
            None,
            EngineKind::Orukeet,
        );
        m.group_id = group.map(str::to_owned);
        m.group_source = source;
        m
    }

    #[test]
    fn counts_summaries_and_mirror() {
        let mut idx = Index::open_memory().expect("index");
        let mut file = GroupsFile::default();
        let rules = GroupRules {
            match_mode: MatchMode::Any,
            conditions: vec![Condition::TitleContains {
                text: "standup".into(),
            }],
        };
        let a = file
            .create("Standups", None, None, rules, Utc::now())
            .expect("a");
        let b = file
            .create("Clients", None, None, GroupRules::default(), Utc::now())
            .expect("b");
        idx.sync_groups(&file).expect("sync");

        let dir = Utf8Path::new("/nonexistent");
        let m1 = meeting(
            "2026-10-31T14-02-11Z-aaaaaa",
            Some(&a.id),
            GroupSource::Rule,
        );
        let m2 = meeting(
            "2026-10-31T14-02-12Z-bbbbbb",
            Some(&a.id),
            GroupSource::User,
        );
        let m3 = meeting("2026-10-31T14-02-13Z-cccccc", None, GroupSource::None);
        let m4 = meeting(
            "2026-10-31T14-02-14Z-dddddd",
            Some("g-gone"),
            GroupSource::User,
        );
        for m in [&m1, &m2, &m3, &m4] {
            idx.upsert_meeting(m, dir, false).expect("upsert");
        }

        let list = idx.group_list(&file).expect("list");
        assert_eq!(list.groups.len(), 2);
        assert_eq!(list.groups[0].name, "Standups");
        assert_eq!(list.groups[0].meeting_count, 2);
        assert_eq!(list.groups[1].meeting_count, 0);
        assert_eq!(list.ungrouped, 2, "no group, and a group that is gone");

        assert_eq!(
            idx.get_summary(&m1.id)
                .expect("summary")
                .group_id
                .as_deref(),
            Some(a.id.as_str())
        );
        assert_eq!(idx.get_summary(&m3.id).expect("summary").group_id, None);
        assert_eq!(
            idx.meetings_in_group(&a.id).expect("ids"),
            vec![m2.id.clone(), m1.id.clone()]
        );
        assert_eq!(
            idx.meeting_group(&m2.id).expect("g"),
            Some((Some(a.id.clone()), GroupSource::User))
        );
        assert_eq!(
            idx.meeting_group(&m3.id).expect("g"),
            Some((None, GroupSource::None))
        );

        // The mirror follows the file: order, rename, delete.
        file.reorder(std::slice::from_ref(&b.id));
        file.update(&a.id, Some("Dailies"), None, None, None)
            .expect("rename");
        idx.sync_groups(&file).expect("sync");
        let rows: Vec<(String, i64)> = idx
            .connection()
            .prepare("SELECT name, position FROM groups ORDER BY position")
            .expect("prepare")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("query")
            .collect::<std::result::Result<_, _>>()
            .expect("rows");
        assert_eq!(
            rows,
            vec![("Clients".to_owned(), 0), ("Dailies".to_owned(), 1)]
        );
        let joined: i64 = idx
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM meetings WHERE group_id IN (SELECT id FROM groups WHERE name = 'dailies' COLLATE NOCASE)",
                [],
                |r| r.get(0),
            )
            .expect("join");
        assert_eq!(joined, 2);
    }

    #[test]
    fn version_1_index_migrates_in_place() {
        let d = tempfile::tempdir().expect("tempdir");
        let path = Utf8Path::from_path(d.path())
            .expect("utf8")
            .join("index.sqlite");
        {
            let conn = rusqlite::Connection::open(&path).expect("open");
            conn.execute_batch(super::super::schema::SCHEMA_V1)
                .expect("v1");
            conn.execute_batch(
                "INSERT INTO schema_version (version) VALUES (1); PRAGMA user_version = 1;
                 INSERT INTO meetings (id, folder, app, started_at, started_at_unix)
                 VALUES ('2026-10-31T14-02-11Z-aaaaaa', '/x', 'teams', '2026-10-31T14:02:11Z', 1793455331);",
            )
            .expect("seed");
        }
        // A reader built for version 2 refuses the old file instead of failing on a missing column later.
        assert!(Index::open_ro(&path).is_err());
        let idx = Index::open_rw(&path).expect("migrates");
        let id = MeetingId::parse("2026-10-31T14-02-11Z-aaaaaa").expect("id");
        assert_eq!(idx.get_summary(&id).expect("row kept").group_id, None);
        assert_eq!(
            idx.meeting_group(&id).expect("g"),
            Some((None, GroupSource::None))
        );
        drop(idx);
        assert!(Index::open_ro(&path).is_ok());
    }
}
