//! Meeting groups: user-defined kinds of conversation ("1:1s", "Standups", "Client calls").
//!
//! A meeting is in at most one group. Definitions live in `<storage root>/groups.json` (the source of truth; the
//! index mirrors them so `meetings-mcp` and search can join by name). A meeting's membership lives in its own
//! `meeting.json` (`group_id`, `group_source`), so the index stays rebuildable from the folders.
//!
//! Each group may carry rules. Rules are evaluated in sidebar order and the first group that matches wins. A
//! membership the user chose by hand (`GroupSource::User`) is never changed by rules, including "no group".

use camino::{Utf8Path, Utf8PathBuf};
use chrono::{DateTime, Datelike, TimeZone, Utc, Weekday};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::paths::AppPaths;
use crate::store::atomic::{atomic_write_json, io_err};
use crate::store::meeting_json::MeetingJson;
use crate::{Error, Result};

/// File name under the storage root.
pub const GROUPS_FILE: &str = "groups.json";
pub const SCHEMA_VERSION: u32 = 1;
/// Longest group name kept (characters).
pub const MAX_NAME_CHARS: usize = 60;
/// Most groups a library may have; keeps the sidebar and rule evaluation small.
pub const MAX_GROUPS: usize = 100;
/// Most conditions one group may have.
pub const MAX_CONDITIONS: usize = 20;
/// Number of tints the UI offers (`colour_index` is taken modulo this).
pub const COLOUR_COUNT: u8 = 8;

/// `<storage root>/groups.json`.
pub fn groups_path(paths: &AppPaths) -> Utf8PathBuf {
    paths.storage_root.join(GROUPS_FILE)
}

fn group_err(msg: impl Into<String>) -> Error {
    Error::Settings(format!("groups: {}", msg.into()))
}

/// How a meeting came to be in its group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupSource {
    /// Never assigned.
    #[default]
    None,
    /// A group's rules matched.
    Rule,
    /// The user chose it (or chose "no group"); rules leave it alone.
    User,
}

/// Whether one matching condition is enough, or all are needed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
    #[default]
    Any,
    All,
}

/// One test against a meeting. Text comparisons ignore case, accents-as-typed are kept, runs of spaces collapse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Condition {
    /// The title contains `text`.
    TitleContains { text: String },
    /// Someone in the meeting (participants or the Teams roster) has `text` in their name.
    Participant { text: String },
    /// The number of people in the meeting, you included, is within `min..=max`. A 1:1 is `min = max = 2`.
    PeopleCount {
        #[serde(default)]
        min: Option<u32>,
        #[serde(default)]
        max: Option<u32>,
    },
    /// The meeting started on one of these weekdays, local time. 0 = Monday .. 6 = Sunday.
    Weekday { days: Vec<u8> },
    /// Where the recording came from.
    App { app: crate::ipc::App },
}

/// The automatic part of a group. No conditions means the group is filled by hand only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupRules {
    #[serde(default, rename = "match")]
    pub match_mode: MatchMode,
    #[serde(default)]
    pub conditions: Vec<Condition>,
}

/// One group definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Group {
    /// `g-<6 chars>`; stable for the life of the group.
    pub id: String,
    pub name: String,
    /// Tint, `0..COLOUR_COUNT`.
    #[serde(default)]
    pub colour_index: u8,
    /// Optional icon name from the app's icon set; `None` shows the default folder.
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub rules: GroupRules,
    pub created_at: DateTime<Utc>,
}

/// `groups.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupsFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// In sidebar order, which is also rule priority.
    #[serde(default)]
    pub groups: Vec<Group>,
}

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

impl Default for GroupsFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            groups: Vec::new(),
        }
    }
}

/// Lower-case, trimmed, inner whitespace collapsed to single spaces.
pub fn fold(s: &str) -> String {
    s.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Trims and bounds a name; `Err` when nothing is left.
pub fn clean_name(name: &str) -> Result<String> {
    let name: String = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_NAME_CHARS)
        .collect();
    if name.is_empty() {
        return Err(group_err("a group needs a name"));
    }
    Ok(name)
}

/// True for an id this module could have made (`g-` + 1..=32 of `[a-z0-9]`).
pub fn is_valid_id(id: &str) -> bool {
    id.strip_prefix("g-").is_some_and(|rest| {
        (1..=32).contains(&rest.len())
            && rest
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

fn new_id(existing: &[Group]) -> String {
    loop {
        let id = format!("g-{}", crate::ids::shortid().to_lowercase());
        if !existing.iter().any(|g| g.id == id) {
            return id;
        }
    }
}

impl GroupRules {
    /// Drops empty conditions, trims text, bounds values. Never fails: a rule that cannot match is removed.
    pub fn cleaned(mut self) -> Self {
        self.conditions = self
            .conditions
            .into_iter()
            .filter_map(|c| match c {
                Condition::TitleContains { text } => {
                    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    (!text.is_empty()).then_some(Condition::TitleContains { text })
                }
                Condition::Participant { text } => {
                    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    (!text.is_empty()).then_some(Condition::Participant { text })
                }
                Condition::PeopleCount { min, max } => {
                    if min.is_none() && max.is_none() {
                        return None;
                    }
                    let (min, max) = match (min, max) {
                        (Some(a), Some(b)) if a > b => (Some(b), Some(a)),
                        other => other,
                    };
                    Some(Condition::PeopleCount { min, max })
                }
                Condition::Weekday { mut days } => {
                    days.retain(|d| *d < 7);
                    days.sort_unstable();
                    days.dedup();
                    (!days.is_empty()).then_some(Condition::Weekday { days })
                }
                c @ Condition::App { .. } => Some(c),
            })
            .take(MAX_CONDITIONS)
            .collect();
        self
    }

    pub fn is_empty(&self) -> bool {
        self.conditions.is_empty()
    }

    /// The rules in words ("title contains \"standup\" or 2 people"); `None` for a group filled by hand only.
    pub fn describe(&self) -> Option<String> {
        if self.conditions.is_empty() {
            return None;
        }
        const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        let parts: Vec<String> = self
            .conditions
            .iter()
            .map(|c| match c {
                Condition::TitleContains { text } => format!("title contains \"{text}\""),
                Condition::Participant { text } => format!("\"{text}\" is in the meeting"),
                Condition::PeopleCount { min, max } => match (min, max) {
                    (Some(a), Some(b)) if a == b => format!("{a} people"),
                    (Some(a), Some(b)) => format!("{a} to {b} people"),
                    (Some(a), None) => format!("{a} or more people"),
                    (None, Some(b)) => format!("up to {b} people"),
                    (None, None) => "any number of people".to_owned(),
                },
                Condition::Weekday { days } => format!(
                    "on {}",
                    days.iter()
                        .filter_map(|d| DAYS.get(usize::from(*d)).copied())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                Condition::App {
                    app: crate::ipc::App::Teams,
                } => "a Teams call".to_owned(),
                Condition::App {
                    app: crate::ipc::App::Manual,
                } => "a manual recording".to_owned(),
                Condition::App {
                    app: crate::ipc::App::Zoom,
                } => "a Zoom meeting".to_owned(),
                Condition::App {
                    app: crate::ipc::App::Meet,
                } => "a Google Meet call".to_owned(),
                Condition::App {
                    app: crate::ipc::App::Slack,
                } => "a Slack huddle".to_owned(),
            })
            .collect();
        Some(parts.join(match self.match_mode {
            MatchMode::Any => " or ",
            MatchMode::All => " and ",
        }))
    }
}

/// The facts rules look at, taken from a `MeetingJson`.
#[derive(Clone, Debug)]
pub struct MeetingFacts {
    title: String,
    people: Vec<String>,
    people_count: u32,
    weekday: Weekday,
    app: crate::ipc::App,
}

impl MeetingFacts {
    /// `tz` decides which weekday the meeting started on (the app passes `chrono::Local`).
    pub fn from_meeting<Tz: TimeZone>(m: &MeetingJson, tz: &Tz) -> Self {
        let mut people: Vec<String> = Vec::new();
        for name in m.participants.iter().chain(m.roster.iter()) {
            let f = fold(name);
            if !f.is_empty() && !people.contains(&f) {
                people.push(f);
            }
        }
        // `participants` holds everyone who spoke ("Me" included) plus silent roster names; the roster may hold
        // the user's own real name as well, so the larger of the two lists is the best head count there is.
        let count = m.participants.len().max(m.roster.len());
        Self {
            title: fold(m.title.as_deref().unwrap_or("")),
            people,
            people_count: u32::try_from(count).unwrap_or(u32::MAX),
            weekday: m.started_at.with_timezone(tz).weekday(),
            app: m.app,
        }
    }

    fn matches_condition(&self, c: &Condition) -> bool {
        match c {
            Condition::TitleContains { text } => {
                let t = fold(text);
                !t.is_empty() && self.title.contains(&t)
            }
            Condition::Participant { text } => {
                let t = fold(text);
                !t.is_empty() && self.people.iter().any(|p| p.contains(&t))
            }
            Condition::PeopleCount { min, max } => {
                // A head count of 0 or 1 means names were never read; do not guess.
                self.people_count >= 2
                    && min.is_none_or(|m| self.people_count >= m)
                    && max.is_none_or(|m| self.people_count <= m)
            }
            Condition::Weekday { days } => {
                let d = u8::try_from(self.weekday.num_days_from_monday()).unwrap_or(0);
                days.contains(&d)
            }
            Condition::App { app } => *app == self.app,
        }
    }

    /// Whether `rules` match. Rules without conditions never match.
    pub fn matches(&self, rules: &GroupRules) -> bool {
        if rules.conditions.is_empty() {
            return false;
        }
        match rules.match_mode {
            MatchMode::Any => rules.conditions.iter().any(|c| self.matches_condition(c)),
            MatchMode::All => rules.conditions.iter().all(|c| self.matches_condition(c)),
        }
    }
}

impl GroupsFile {
    /// Missing file -> empty. An unreadable file is an error (the caller keeps running without groups rather than
    /// overwrite something the user may want back).
    pub fn load(paths: &AppPaths) -> Result<Self> {
        Self::load_from(&groups_path(paths))
    }

    pub fn load_from(path: &Utf8Path) -> Result<Self> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(io_err(path, e)),
        };
        let mut file: Self = serde_json::from_slice(&bytes).map_err(|e| Error::Json {
            path: path.to_owned(),
            source: e,
        })?;
        // Hand-edited files: drop entries the rest of the app could not address, keep the first of duplicates.
        let mut seen: Vec<String> = Vec::new();
        file.groups.retain(|g| {
            let ok = is_valid_id(&g.id) && !g.name.trim().is_empty() && !seen.contains(&g.id);
            if ok {
                seen.push(g.id.clone());
            } else {
                tracing::warn!(id = %g.id, "groups: skipping an invalid or duplicate entry");
            }
            ok
        });
        Ok(file)
    }

    /// Atomic write of `groups.json`.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        crate::paths::create_private_dir_all(&paths.storage_root)?;
        atomic_write_json(&groups_path(paths), self)
    }

    pub fn get(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn contains(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    /// The group named `name`, ignoring case and spacing.
    pub fn find_by_name(&self, name: &str) -> Option<&Group> {
        let n = fold(name);
        self.groups.iter().find(|g| fold(&g.name) == n)
    }

    fn ensure_name_free(&self, name: &str, except: Option<&str>) -> Result<()> {
        match self.find_by_name(name) {
            Some(g) if Some(g.id.as_str()) != except => Err(group_err(format!(
                "there is already a group called \"{}\"",
                g.name
            ))),
            _ => Ok(()),
        }
    }

    /// Appends a group. Names are unique ignoring case.
    pub fn create(
        &mut self,
        name: &str,
        colour_index: Option<u8>,
        icon: Option<String>,
        rules: GroupRules,
        now: DateTime<Utc>,
    ) -> Result<Group> {
        if self.groups.len() >= MAX_GROUPS {
            return Err(group_err(format!(
                "a library can have at most {MAX_GROUPS} groups"
            )));
        }
        let name = clean_name(name)?;
        self.ensure_name_free(&name, None)?;
        let colour_index = colour_index.map_or_else(
            || u8::try_from(self.groups.len() % usize::from(COLOUR_COUNT)).unwrap_or(0),
            |c| c % COLOUR_COUNT,
        );
        let group = Group {
            id: new_id(&self.groups),
            name,
            colour_index,
            icon: icon.filter(|i| !i.trim().is_empty()),
            rules: rules.cleaned(),
            created_at: now,
        };
        self.groups.push(group.clone());
        Ok(group)
    }

    /// Changes the given fields of group `id`. `icon: Some(None)` clears the icon.
    pub fn update(
        &mut self,
        id: &str,
        name: Option<&str>,
        colour_index: Option<u8>,
        icon: Option<Option<String>>,
        rules: Option<GroupRules>,
    ) -> Result<Group> {
        let name = name.map(clean_name).transpose()?;
        if let Some(n) = &name {
            self.ensure_name_free(n, Some(id))?;
        }
        let g = self
            .groups
            .iter_mut()
            .find(|g| g.id == id)
            .ok_or_else(|| group_err(format!("no group {id}")))?;
        if let Some(n) = name {
            g.name = n;
        }
        if let Some(c) = colour_index {
            g.colour_index = c % COLOUR_COUNT;
        }
        if let Some(i) = icon {
            g.icon = i.filter(|i| !i.trim().is_empty());
        }
        if let Some(r) = rules {
            g.rules = r.cleaned();
        }
        Ok(g.clone())
    }

    /// Removes group `id`. Returns whether it existed. Meetings are released by the caller.
    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.groups.len();
        self.groups.retain(|g| g.id != id);
        self.groups.len() != before
    }

    /// Reorders to `ids`; groups not named keep their relative order after the named ones, unknown ids are ignored.
    pub fn reorder(&mut self, ids: &[String]) {
        let mut rest = std::mem::take(&mut self.groups);
        for id in ids {
            if let Some(pos) = rest.iter().position(|g| &g.id == id) {
                self.groups.push(rest.remove(pos));
            }
        }
        self.groups.append(&mut rest);
    }

    /// The first group, in order, whose rules match.
    pub fn first_match(&self, facts: &MeetingFacts) -> Option<&Group> {
        self.groups.iter().find(|g| facts.matches(&g.rules))
    }

    /// Brings `m`'s membership in line with the rules. Returns whether `m` changed.
    ///
    /// A choice the user made stays, unless its group no longer exists (then the meeting is released and rules
    /// apply again). A rule-made membership follows the rules: it moves, or clears when nothing matches any more.
    pub fn apply_rules<Tz: TimeZone>(&self, m: &mut MeetingJson, tz: &Tz) -> bool {
        let before = (m.group_id.clone(), m.group_source);
        if m.group_source == GroupSource::User {
            match &m.group_id {
                Some(id) if !self.contains(id) => {
                    m.group_id = None;
                    m.group_source = GroupSource::None;
                }
                _ => return false,
            }
        }
        match self.first_match(&MeetingFacts::from_meeting(m, tz)) {
            Some(g) => {
                m.group_id = Some(g.id.clone());
                m.group_source = GroupSource::Rule;
            }
            None => {
                m.group_id = None;
                m.group_source = GroupSource::None;
            }
        }
        before != (m.group_id.clone(), m.group_source)
    }
}

/// Starter groups offered on first use. Nothing creates them unless the user asks.
pub fn starter_groups() -> Vec<(&'static str, &'static str, GroupRules)> {
    let any = |conditions: Vec<Condition>| GroupRules {
        match_mode: MatchMode::Any,
        conditions,
    };
    let title = |t: &str| Condition::TitleContains { text: t.into() };
    vec![
        (
            "1:1s",
            "person.fill",
            any(vec![
                title("1:1"),
                title("1-1"),
                title("one on one"),
                Condition::PeopleCount {
                    min: Some(2),
                    max: Some(2),
                },
            ]),
        ),
        (
            "Standups",
            "clock",
            any(vec![
                title("standup"),
                title("stand-up"),
                title("daily"),
                title("scrum"),
            ]),
        ),
        (
            "Client calls",
            "star.fill",
            any(vec![title("client"), title("customer")]),
        ),
        ("Interviews", "person", any(vec![title("interview")])),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::MeetingId;
    use crate::ipc::{App, EngineKind};

    fn meeting(title: Option<&str>, participants: &[&str], started: &str) -> MeetingJson {
        let mut m = MeetingJson::new(
            MeetingId::parse("2026-10-31T14-02-11Z-k7m2qz").expect("id"),
            App::Teams,
            started.parse().expect("time"),
            None,
            EngineKind::Orukeet,
        );
        m.title = title.map(str::to_owned);
        m.participants = participants.iter().map(|s| (*s).to_owned()).collect();
        m
    }

    fn file_with(groups: &[(&str, GroupRules)]) -> GroupsFile {
        let mut f = GroupsFile::default();
        for (name, rules) in groups {
            f.create(name, None, None, rules.clone(), Utc::now())
                .expect("create");
        }
        f
    }

    fn any(conditions: Vec<Condition>) -> GroupRules {
        GroupRules {
            match_mode: MatchMode::Any,
            conditions,
        }
    }

    fn all(conditions: Vec<Condition>) -> GroupRules {
        GroupRules {
            match_mode: MatchMode::All,
            conditions,
        }
    }

    fn title(t: &str) -> Condition {
        Condition::TitleContains { text: t.into() }
    }

    #[test]
    fn create_validates_and_keeps_names_unique() {
        let mut f = GroupsFile::default();
        let g = f
            .create(
                "  Client   calls ",
                None,
                None,
                GroupRules::default(),
                Utc::now(),
            )
            .expect("create");
        assert_eq!(g.name, "Client calls");
        assert!(is_valid_id(&g.id));
        assert!(
            f.create(
                "client CALLS",
                None,
                None,
                GroupRules::default(),
                Utc::now()
            )
            .is_err()
        );
        assert!(
            f.create("   ", None, None, GroupRules::default(), Utc::now())
                .is_err()
        );
        let g2 = f
            .create(
                "Standups",
                Some(200),
                Some(" ".into()),
                GroupRules::default(),
                Utc::now(),
            )
            .expect("create");
        assert!(g2.colour_index < COLOUR_COUNT);
        assert_eq!(g2.icon, None);
        assert_ne!(g.id, g2.id);
        // Renaming to its own name in another case is fine; to another group's name is not.
        assert!(
            f.update(&g.id, Some("CLIENT calls"), None, None, None)
                .is_ok()
        );
        assert!(f.update(&g.id, Some("standups"), None, None, None).is_err());
        assert!(f.update("g-nope", Some("x"), None, None, None).is_err());
    }

    #[test]
    fn rules_are_cleaned() {
        let r = GroupRules {
            match_mode: MatchMode::All,
            conditions: vec![
                title("   "),
                title("  weekly   sync "),
                Condition::PeopleCount {
                    min: None,
                    max: None,
                },
                Condition::PeopleCount {
                    min: Some(5),
                    max: Some(2),
                },
                Condition::Weekday {
                    days: vec![9, 2, 2, 0],
                },
                Condition::Weekday { days: vec![7] },
            ],
        }
        .cleaned();
        assert_eq!(
            r.conditions,
            vec![
                title("weekly sync"),
                Condition::PeopleCount {
                    min: Some(2),
                    max: Some(5)
                },
                Condition::Weekday { days: vec![0, 2] },
            ]
        );
    }

    #[test]
    fn title_and_participant_match_ignoring_case_and_spacing() {
        let m = meeting(
            Some("Acme   Weekly SYNC"),
            &["Priya Natarajan", "Me"],
            "2026-11-02T10:00:00Z",
        );
        let facts = MeetingFacts::from_meeting(&m, &Utc);
        assert!(facts.matches(&any(vec![title("weekly sync")])));
        assert!(!facts.matches(&any(vec![title("standup")])));
        assert!(facts.matches(&any(vec![Condition::Participant {
            text: "priya".into()
        }])));
        assert!(!facts.matches(&any(vec![Condition::Participant { text: "tom".into() }])));
        // No conditions never matches, in either mode.
        assert!(!facts.matches(&GroupRules::default()));
        assert!(!facts.matches(&all(vec![])));
    }

    #[test]
    fn roster_names_count_as_participants() {
        let mut m = meeting(None, &["Me"], "2026-11-02T10:00:00Z");
        m.roster = vec!["Tom R. (Guest)".into(), "Mihir".into()];
        let facts = MeetingFacts::from_meeting(&m, &Utc);
        assert!(facts.matches(&any(vec![Condition::Participant {
            text: "tom r".into()
        }])));
        assert!(facts.matches(&any(vec![Condition::PeopleCount {
            min: Some(2),
            max: Some(2)
        }])));
    }

    #[test]
    fn people_count_needs_known_people() {
        let one_to_one = any(vec![Condition::PeopleCount {
            min: Some(2),
            max: Some(2),
        }]);
        let solo = meeting(None, &["Me"], "2026-11-02T10:00:00Z");
        assert!(!MeetingFacts::from_meeting(&solo, &Utc).matches(&one_to_one));
        let unknown = meeting(None, &[], "2026-11-02T10:00:00Z");
        let at_most_three = any(vec![Condition::PeopleCount {
            min: None,
            max: Some(3),
        }]);
        assert!(!MeetingFacts::from_meeting(&unknown, &Utc).matches(&at_most_three));
        let two = meeting(None, &["Priya", "Me"], "2026-11-02T10:00:00Z");
        assert!(MeetingFacts::from_meeting(&two, &Utc).matches(&one_to_one));
        let four = meeting(None, &["A", "B", "C", "Me"], "2026-11-02T10:00:00Z");
        assert!(!MeetingFacts::from_meeting(&four, &Utc).matches(&one_to_one));
        assert!(!MeetingFacts::from_meeting(&four, &Utc).matches(&at_most_three));
    }

    #[test]
    fn weekday_uses_the_local_zone() {
        // 2026-11-02 is a Monday. 23:30 UTC on Monday is already Tuesday at UTC+2.
        let m = meeting(None, &[], "2026-11-02T23:30:00Z");
        let monday = any(vec![Condition::Weekday { days: vec![0] }]);
        let tuesday = any(vec![Condition::Weekday { days: vec![1] }]);
        assert!(MeetingFacts::from_meeting(&m, &Utc).matches(&monday));
        let plus2 = chrono::FixedOffset::east_opt(2 * 3600).expect("zone");
        let facts = MeetingFacts::from_meeting(&m, &plus2);
        assert!(facts.matches(&tuesday));
        assert!(!facts.matches(&monday));
    }

    #[test]
    fn all_mode_needs_every_condition() {
        let m = meeting(
            Some("Acme standup"),
            &["Priya", "Me"],
            "2026-11-02T10:00:00Z",
        );
        let facts = MeetingFacts::from_meeting(&m, &Utc);
        assert!(facts.matches(&all(vec![title("acme"), title("standup")])));
        assert!(!facts.matches(&all(vec![title("acme"), title("review")])));
        assert!(facts.matches(&any(vec![title("acme"), title("review")])));
        assert!(facts.matches(&all(vec![Condition::App { app: App::Teams }])));
        assert!(!facts.matches(&all(vec![Condition::App { app: App::Manual }])));
    }

    #[test]
    fn first_group_in_order_wins_and_reorder_changes_priority() {
        let mut f = file_with(&[
            ("Standups", any(vec![title("standup")])),
            ("Acme", any(vec![title("acme")])),
        ]);
        let mut m = meeting(Some("Acme standup"), &[], "2026-11-02T10:00:00Z");
        assert!(f.apply_rules(&mut m, &Utc));
        assert_eq!(m.group_id.as_deref(), Some(f.groups[0].id.as_str()));
        assert_eq!(m.group_source, GroupSource::Rule);
        assert!(!f.apply_rules(&mut m, &Utc), "second run changes nothing");

        let acme = f.groups[1].id.clone();
        f.reorder(&[acme.clone(), "g-unknown".into()]);
        assert_eq!(f.groups[0].id, acme);
        assert_eq!(f.groups.len(), 2);
        assert!(f.apply_rules(&mut m, &Utc));
        assert_eq!(m.group_id.as_deref(), Some(acme.as_str()));
    }

    #[test]
    fn user_choice_survives_rules_until_its_group_is_deleted() {
        let mut f = file_with(&[
            ("Standups", any(vec![title("standup")])),
            ("Manual", GroupRules::default()),
        ]);
        let manual = f.groups[1].id.clone();
        let mut m = meeting(Some("Daily standup"), &[], "2026-11-02T10:00:00Z");
        m.group_id = Some(manual.clone());
        m.group_source = GroupSource::User;
        assert!(!f.apply_rules(&mut m, &Utc));
        assert_eq!(m.group_id.as_deref(), Some(manual.as_str()));

        // "No group", chosen by hand, also stays.
        let mut none = meeting(Some("Daily standup"), &[], "2026-11-02T10:00:00Z");
        none.group_source = GroupSource::User;
        assert!(!f.apply_rules(&mut none, &Utc));
        assert_eq!(none.group_id, None);

        assert!(f.delete(&manual));
        assert!(!f.delete(&manual));
        assert!(f.apply_rules(&mut m, &Utc));
        assert_eq!(m.group_id.as_deref(), Some(f.groups[0].id.as_str()));
        assert_eq!(m.group_source, GroupSource::Rule);
    }

    #[test]
    fn rule_membership_clears_when_nothing_matches() {
        let f = file_with(&[("Standups", any(vec![title("standup")]))]);
        let mut m = meeting(Some("Daily standup"), &[], "2026-11-02T10:00:00Z");
        assert!(f.apply_rules(&mut m, &Utc));
        m.title = Some("Budget review".into());
        assert!(f.apply_rules(&mut m, &Utc));
        assert_eq!(m.group_id, None);
        assert_eq!(m.group_source, GroupSource::None);
    }

    #[test]
    fn file_round_trip_and_tolerant_load() {
        let d = tempfile::tempdir().expect("tempdir");
        let root = Utf8Path::from_path(d.path()).expect("utf8");
        let paths = AppPaths::for_root(root);
        assert_eq!(
            GroupsFile::load(&paths).expect("missing is empty"),
            GroupsFile::default()
        );

        let f = file_with(&[("Standups", any(vec![title("standup")]))]);
        f.save(&paths).expect("save");
        assert_eq!(GroupsFile::load(&paths).expect("load"), f);

        // Hand-edited: a bad id, a duplicate, an unknown field and a missing optional field.
        let id = &f.groups[0].id;
        let json = format!(
            r#"{{"groups":[
                {{"id":"{id}","name":"Standups","created_at":"2026-11-02T10:00:00Z","future":1}},
                {{"id":"{id}","name":"Twin","created_at":"2026-11-02T10:00:00Z"}},
                {{"id":"../x","name":"Bad","created_at":"2026-11-02T10:00:00Z"}}
            ]}}"#
        );
        std::fs::write(groups_path(&paths), json).expect("write");
        let loaded = GroupsFile::load(&paths).expect("tolerant");
        assert_eq!(loaded.groups.len(), 1);
        assert_eq!(loaded.groups[0].name, "Standups");
        assert!(loaded.groups[0].rules.is_empty());

        std::fs::write(groups_path(&paths), "not json").expect("write");
        assert!(GroupsFile::load(&paths).is_err());
    }

    #[test]
    fn condition_json_shape_is_stable() {
        let r = any(vec![
            title("standup"),
            Condition::PeopleCount {
                min: Some(2),
                max: None,
            },
            Condition::App { app: App::Teams },
        ]);
        let v = serde_json::to_value(&r).expect("ser");
        assert_eq!(
            v,
            serde_json::json!({
                "match": "any",
                "conditions": [
                    {"kind": "title_contains", "text": "standup"},
                    {"kind": "people_count", "min": 2, "max": null},
                    {"kind": "app", "app": "teams"}
                ]
            })
        );
        let back: GroupRules = serde_json::from_value(v).expect("de");
        assert_eq!(back, r);
    }

    #[test]
    fn rules_describe_themselves() {
        assert_eq!(GroupRules::default().describe(), None);
        let r = all(vec![
            title("standup"),
            Condition::PeopleCount {
                min: Some(2),
                max: Some(2),
            },
            Condition::Weekday { days: vec![0, 4] },
        ]);
        assert_eq!(
            r.describe().as_deref(),
            Some("title contains \"standup\" and 2 people and on Mon, Fri")
        );
    }

    #[test]
    fn starter_groups_are_valid() {
        let mut f = GroupsFile::default();
        for (name, icon, rules) in starter_groups() {
            let g = f
                .create(name, None, Some(icon.into()), rules.clone(), Utc::now())
                .expect("starter");
            assert_eq!(g.rules, rules, "starter rules are already clean");
        }
        let m = meeting(
            Some("Daily Standup"),
            &["A", "B", "Me"],
            "2026-11-02T10:00:00Z",
        );
        let facts = MeetingFacts::from_meeting(&m, &Utc);
        assert_eq!(
            f.first_match(&facts).map(|g| g.name.as_str()),
            Some("Standups")
        );
    }
}
