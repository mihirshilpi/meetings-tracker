//! People: one entry per person the user meets, built from the speaker and roster names already in meetings.
//!
//! `people.json` in the support dir holds what the user decided (display name, aliases, hidden, hand-made entries).
//! Which meetings a person was in and what they said is computed from the index by name, so no schema change is
//! needed and the page stays right after any rename. Names are matched by [`person_key`], which ignores case,
//! accents, bracketed suffixes and "Last, First" order.

use std::collections::{BTreeMap, HashMap, HashSet};

use camino::Utf8Path;
use chrono::{DateTime, TimeZone, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ids::{MeetingId, SegmentId};
use crate::index::Index;
use crate::store::atomic::{atomic_write_json, read_json_opt};
use crate::{Error, Result};

/// One person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Person {
    /// Stable id (other features, such as voiceprints, attach to it).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Other names this person appears under (old names, names of merged entries).
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Hidden from the list; nothing is deleted.
    #[serde(default)]
    pub hidden: bool,
    /// Added by hand (kept even when no meeting mentions them).
    #[serde(default)]
    pub manual: bool,
    pub created_at: DateTime<Utc>,
}

impl Person {
    fn keys(&self) -> impl Iterator<Item = String> + '_ {
        std::iter::once(self.name.as_str())
            .chain(self.aliases.iter().map(String::as_str))
            .map(person_key)
            .filter(|k| !k.is_empty())
    }

    /// Whether `name` (as a meeting shows it) is this person.
    pub fn matches(&self, name: &str) -> bool {
        let Some(clean) = clean_person_name(name) else {
            return false;
        };
        let k = person_key(&clean);
        self.keys().any(|x| x == k)
    }
}

/// `people.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct People {
    #[serde(default = "schema_version_default")]
    pub schema_version: u32,
    #[serde(default)]
    pub people: Vec<Person>,
    /// Name keys the user removed; they are not re-created from meetings.
    #[serde(default)]
    pub removed: Vec<String>,
}

fn schema_version_default() -> u32 {
    1
}

/// Folds the accented Latin letters that turn up in names to their base letter.
fn fold(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ř' => 'r',
        'ś' | 'š' | 'ş' => 's',
        'ť' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

/// Comparison key of a name: lower-case, accents folded, punctuation dropped, words sorted, so "Doherty, Patrick"
/// and "Patrick Doherty" agree.
pub fn person_key(name: &str) -> String {
    let lowered: String = name
        .to_lowercase()
        .chars()
        .map(fold)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let mut words: Vec<&str> = lowered.split_whitespace().collect();
    words.sort_unstable();
    words.join(" ")
}

/// Teams presence, response and role words that follow a name in the roster ("Jason Huang, Available, No response").
const STATUS_WORDS: [&str; 26] = [
    "available",
    "busy",
    "away",
    "be right back",
    "do not disturb",
    "offline",
    "out of office",
    "in a call",
    "in a meeting",
    "presenting",
    "focusing",
    "appear away",
    "status unknown",
    "no response",
    "accepted",
    "declined",
    "tentative",
    "organizer",
    "organiser",
    "presenter",
    "attendee",
    "muted",
    "unmuted",
    "guest",
    "external",
    "unverified",
];

/// Interface labels that Teams exposes where names are expected.
const NOT_PEOPLE: [&str; 14] = [
    "me",
    "you",
    "speaker",
    "unknown",
    "unknown speaker",
    "shared content view",
    "shared content",
    "meeting join",
    "people",
    "participants",
    "in this meeting",
    "everyone",
    "microsoft teams",
    "teams",
];

/// The person's name inside a raw speaker or roster string, or `None` when it is not a person at all ("Me",
/// "Speaker 3", "Shared content view", "Others invited, 2 total"). Bracketed suffixes and presence words are
/// removed and "Last, First" becomes "First Last".
pub fn clean_person_name(raw: &str) -> Option<String> {
    // Drop "(External)", "[Guest]" and the like.
    let mut s = String::with_capacity(raw.len());
    let mut depth = 0u32;
    for c in raw.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => s.push(c),
            _ => {}
        }
    }
    let parts: Vec<String> = s
        .split(',')
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|p| !p.is_empty() && !STATUS_WORDS.contains(&p.to_lowercase().as_str()))
        .collect();
    let name = match parts.as_slice() {
        [] => return None,
        [one] => one.clone(),
        // "Doherty, Patrick": two short parts with no spaces in the family name.
        [last, first] if !last.contains(' ') => format!("{first} {last}"),
        _ => return None,
    };
    let lower = name.to_lowercase();
    let is_numbered_speaker = lower
        .strip_prefix("speaker")
        .is_some_and(|rest| rest.trim().chars().all(|c| c.is_ascii_digit()));
    if NOT_PEOPLE.contains(&lower.as_str())
        || is_numbered_speaker
        || lower.contains(" total")
        || lower.contains("invited")
        || lower.starts_with("meeting ")
        || lower.contains("://")
        || name.chars().count() > 80
        || !name.chars().any(char::is_alphabetic)
        || name.chars().all(|c| !c.is_alphabetic() || c.is_numeric())
    {
        return None;
    }
    Some(name)
}

impl People {
    /// Reads the file; missing is empty.
    pub fn load(path: &Utf8Path) -> Result<Self> {
        Ok(read_json_opt(path)?.unwrap_or_default())
    }

    /// Writes the file.
    pub fn save(&self, path: &Utf8Path) -> Result<()> {
        atomic_write_json(path, self)
    }

    /// The person with this id.
    pub fn get(&self, id: &str) -> Option<&Person> {
        self.people.iter().find(|p| p.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Result<&mut Person> {
        self.people
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| Error::InvalidId(id.to_owned()))
    }

    /// The person a raw meeting name belongs to.
    pub fn find_by_name(&self, name: &str) -> Option<&Person> {
        let k = person_key(&clean_person_name(name)?);
        self.people.iter().find(|p| p.keys().any(|x| x == k))
    }

    /// Creates a person for every name in `observed` that belongs to nobody yet (and was not removed by the user).
    /// Returns whether anyone was added.
    pub fn sync<'a>(&mut self, observed: impl IntoIterator<Item = &'a str>) -> bool {
        let mut known: HashSet<String> = self.people.iter().flat_map(Person::keys).collect();
        known.extend(self.removed.iter().cloned());
        let mut added = false;
        for raw in observed {
            let Some(name) = clean_person_name(raw) else {
                continue;
            };
            let key = person_key(&name);
            if key.is_empty() || !known.insert(key) {
                continue;
            }
            self.people.push(Person {
                id: crate::ids::shortid(),
                name,
                aliases: Vec::new(),
                hidden: false,
                manual: false,
                created_at: Utc::now(),
            });
            added = true;
        }
        added
    }

    /// Adds a person by hand. A name that already belongs to someone returns that person instead.
    pub fn add(&mut self, name: &str) -> Result<Person> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let key = person_key(&name);
        if key.is_empty() {
            return Err(Error::Settings("a person needs a name".into()));
        }
        if let Some(p) = self.people.iter().find(|p| p.keys().any(|k| k == key)) {
            return Ok(p.clone());
        }
        self.removed.retain(|k| *k != key);
        let p = Person {
            id: crate::ids::shortid(),
            name,
            aliases: Vec::new(),
            hidden: false,
            manual: true,
            created_at: Utc::now(),
        };
        self.people.push(p.clone());
        Ok(p)
    }

    /// Changes the display name; the old one stays as an alias so past meetings still match. A name that belongs to
    /// someone else is refused (merge them instead).
    pub fn rename(&mut self, id: &str, name: &str) -> Result<Person> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let key = person_key(&name);
        if key.is_empty() {
            return Err(Error::Settings("a person needs a name".into()));
        }
        if self
            .people
            .iter()
            .any(|p| p.id != id && p.keys().any(|k| k == key))
        {
            return Err(Error::Settings(format!(
                "{name} is already another person; merge them instead"
            )));
        }
        let p = self.get_mut(id)?;
        if p.name != name {
            let old = std::mem::replace(&mut p.name, name);
            if person_key(&old) != key && !p.aliases.contains(&old) {
                p.aliases.push(old);
            }
            p.aliases.retain(|a| person_key(a) != key);
        }
        Ok(p.clone())
    }

    /// Replaces the alias list (empty and duplicate entries dropped; an alias that is another person's name is
    /// refused).
    pub fn set_aliases(&mut self, id: &str, aliases: &[String]) -> Result<Person> {
        let own = person_key(&self.get_mut(id)?.name);
        let mut seen = HashSet::from([own]);
        let mut clean = Vec::new();
        for a in aliases {
            let a = a.split_whitespace().collect::<Vec<_>>().join(" ");
            let k = person_key(&a);
            if k.is_empty() || !seen.insert(k.clone()) {
                continue;
            }
            if self
                .people
                .iter()
                .any(|p| p.id != id && p.keys().any(|x| x == k))
            {
                return Err(Error::Settings(format!(
                    "{a} is already another person; merge them instead"
                )));
            }
            clean.push(a);
        }
        let p = self.get_mut(id)?;
        p.aliases = clean;
        Ok(p.clone())
    }

    /// Shows or hides a person.
    pub fn set_hidden(&mut self, id: &str, hidden: bool) -> Result<Person> {
        let p = self.get_mut(id)?;
        p.hidden = hidden;
        Ok(p.clone())
    }

    /// Folds `from` into `into`: its name and aliases become aliases of `into`.
    pub fn merge(&mut self, into: &str, from: &str) -> Result<Person> {
        if into == from {
            return Err(Error::Settings(
                "cannot merge a person with themselves".into(),
            ));
        }
        let pos = self
            .people
            .iter()
            .position(|p| p.id == from)
            .ok_or_else(|| Error::InvalidId(from.to_owned()))?;
        self.get_mut(into)?;
        let gone = self.people.remove(pos);
        let p = self.get_mut(into)?;
        let mut keys: HashSet<String> = p.keys().collect();
        for a in std::iter::once(gone.name).chain(gone.aliases) {
            if keys.insert(person_key(&a)) {
                p.aliases.push(a);
            }
        }
        p.manual |= gone.manual;
        Ok(p.clone())
    }

    /// Removes a person and remembers their names so meetings do not bring them back.
    pub fn remove(&mut self, id: &str) -> Result<()> {
        let pos = self
            .people
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| Error::InvalidId(id.to_owned()))?;
        let gone = self.people.remove(pos);
        for k in gone.keys() {
            if !self.removed.contains(&k) {
                self.removed.push(k);
            }
        }
        Ok(())
    }
}

/// A person with what the index knows about them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PersonSummary {
    #[serde(flatten)]
    pub person: Person,
    /// Meetings they spoke in or were on the roster of.
    pub meetings: u32,
    /// Lines attributed to them.
    pub lines: u32,
    /// Total time they spoke.
    pub speech_ms: u64,
    /// Start of the latest meeting they were in.
    pub last_meeting_at: Option<DateTime<Utc>>,
}

/// One meeting on a person's page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PersonMeeting {
    pub meeting: crate::ipc::MeetingSummary,
    /// Lines they said in it (0 when they were only on the roster).
    pub lines: u32,
    pub speech_ms: u64,
}

/// One thing a person said.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonLine {
    pub meeting_id: MeetingId,
    pub meeting_title: Option<String>,
    pub meeting_started_at: DateTime<Utc>,
    pub segment_id: SegmentId,
    pub offset_ms: u64,
    pub text: String,
}

/// A page of [`PersonLine`]s.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PersonLines {
    pub lines: Vec<PersonLine>,
    /// Lines matching in total (not just this page).
    pub total: u32,
}

#[derive(Default)]
struct Tally {
    lines: u32,
    speech_ms: u64,
}

/// Per raw name: per meeting, what they said there (a roster-only appearance has an empty tally).
type Observed = HashMap<String, BTreeMap<String, Tally>>;

fn unix_to_utc(secs: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(secs, 0).single().unwrap_or_default()
}

fn observe(index: &Index) -> Result<(Observed, HashMap<String, i64>)> {
    let conn = index.connection();
    let mut observed: Observed = HashMap::new();
    let mut started: HashMap<String, i64> = HashMap::new();
    let mut stmt = conn
        .prepare("SELECT id, started_at_unix, participants FROM meetings WHERE unreadable = 0")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (id, at, participants) = row?;
        started.insert(id.clone(), at);
        for name in serde_json::from_str::<Vec<String>>(&participants).unwrap_or_default() {
            observed
                .entry(name)
                .or_default()
                .entry(id.clone())
                .or_default();
        }
    }
    let mut stmt = conn.prepare(
        "SELECT speaker_name, meeting_id, COUNT(*), COALESCE(SUM(duration_ms), 0) FROM segments \
         GROUP BY speaker_name, meeting_id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    for row in rows {
        let (name, meeting, lines, ms) = row?;
        if !started.contains_key(&meeting) {
            continue;
        }
        let t = observed
            .entry(name)
            .or_default()
            .entry(meeting)
            .or_default();
        t.lines += u32::try_from(lines).unwrap_or(u32::MAX);
        t.speech_ms += u64::try_from(ms).unwrap_or(0);
    }
    Ok((observed, started))
}

/// Every distinct speaker and roster name in the index, raw.
pub fn observed_names(index: &Index) -> Result<Vec<String>> {
    let mut names: Vec<String> = observe(index)?.0.into_keys().collect();
    names.sort_unstable();
    Ok(names)
}

/// Per meeting tallies for one person, plus the raw names that are them.
fn tallies_for(person: &Person, observed: &Observed) -> (BTreeMap<String, Tally>, Vec<String>) {
    let mut per_meeting: BTreeMap<String, Tally> = BTreeMap::new();
    let mut raw = Vec::new();
    for (name, meetings) in observed {
        if !person.matches(name) {
            continue;
        }
        raw.push(name.clone());
        for (m, t) in meetings {
            let e = per_meeting.entry(m.clone()).or_default();
            e.lines += t.lines;
            e.speech_ms += t.speech_ms;
        }
    }
    raw.sort_unstable();
    (per_meeting, raw)
}

/// Everyone in `people` (hidden ones too) with their totals: most recent meeting first, then by name; people with
/// no meetings last.
pub fn list_people(index: &Index, people: &People) -> Result<Vec<PersonSummary>> {
    let (observed, started) = observe(index)?;
    let mut out: Vec<PersonSummary> = people
        .people
        .iter()
        .map(|p| {
            let (per_meeting, _) = tallies_for(p, &observed);
            PersonSummary {
                person: p.clone(),
                meetings: u32::try_from(per_meeting.len()).unwrap_or(u32::MAX),
                lines: per_meeting.values().map(|t| t.lines).sum(),
                speech_ms: per_meeting.values().map(|t| t.speech_ms).sum(),
                last_meeting_at: per_meeting
                    .keys()
                    .filter_map(|m| started.get(m))
                    .max()
                    .map(|s| unix_to_utc(*s)),
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.last_meeting_at.cmp(&a.last_meeting_at).then_with(|| {
            a.person
                .name
                .to_lowercase()
                .cmp(&b.person.name.to_lowercase())
        })
    });
    Ok(out)
}

/// The meetings a person was in, newest first.
pub fn person_meetings(index: &Index, person: &Person) -> Result<Vec<PersonMeeting>> {
    let (observed, started) = observe(index)?;
    let (per_meeting, _) = tallies_for(person, &observed);
    let mut out = Vec::with_capacity(per_meeting.len());
    for (id, t) in per_meeting {
        let Ok(mid) = MeetingId::parse(&id) else {
            continue;
        };
        match index.get_summary(&mid) {
            Ok(meeting) => out.push(PersonMeeting {
                meeting,
                lines: t.lines,
                speech_ms: t.speech_ms,
            }),
            Err(Error::MeetingNotFound(_)) => {}
            Err(e) => return Err(e),
        }
    }
    out.sort_by_key(|m| std::cmp::Reverse(started.get(m.meeting.id.as_str()).copied()));
    Ok(out)
}

/// What a person said, newest meeting first and in order within a meeting. `query` keeps lines containing every one
/// of its words (case-insensitive). `limit` 0 means 200; at most 1 000.
pub fn person_lines(
    index: &Index,
    person: &Person,
    query: Option<&str>,
    limit: u32,
    offset: u32,
) -> Result<PersonLines> {
    let (observed, _) = observe(index)?;
    let (_, raw) = tallies_for(person, &observed);
    if raw.is_empty() {
        return Ok(PersonLines {
            lines: Vec::new(),
            total: 0,
        });
    }
    let words: Vec<String> = query
        .unwrap_or("")
        .split_whitespace()
        .map(|w| {
            let escaped = w
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("%{escaped}%")
        })
        .collect();
    let names = vec!["?"; raw.len()].join(", ");
    let likes = " AND s.text LIKE ? ESCAPE '\\'".repeat(words.len());
    let filter = format!(
        "FROM segments s JOIN meetings m ON m.id = s.meeting_id WHERE s.speaker_name IN ({names}){likes}"
    );
    let params: Vec<&dyn rusqlite::ToSql> = raw
        .iter()
        .map(|s| s as &dyn rusqlite::ToSql)
        .chain(words.iter().map(|s| s as &dyn rusqlite::ToSql))
        .collect();
    let conn = index.connection();
    let total: i64 = conn.query_row(
        &format!("SELECT COUNT(*) {filter}"),
        params.as_slice(),
        |r| r.get(0),
    )?;
    let limit = if limit == 0 { 200 } else { limit.min(1_000) };
    let mut stmt = conn.prepare(&format!(
        "SELECT s.meeting_id, m.title, m.started_at_unix, s.seg_id, s.offset_ms, s.text {filter} \
         ORDER BY m.started_at_unix DESC, s.offset_ms ASC LIMIT {limit} OFFSET {offset}"
    ))?;
    let rows = stmt.query_map(params.as_slice(), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;
    let mut lines = Vec::new();
    for row in rows {
        let (meeting, title, at, seg, off, text) = row?;
        let (Ok(meeting_id), Ok(segment_id)) = (MeetingId::parse(&meeting), SegmentId::parse(&seg))
        else {
            continue;
        };
        lines.push(PersonLine {
            meeting_id,
            meeting_title: title,
            meeting_started_at: unix_to_utc(at),
            segment_id,
            offset_ms: u64::try_from(off).unwrap_or(0),
            text,
        });
    }
    Ok(PersonLines {
        lines,
        total: u32::try_from(total).unwrap_or(u32::MAX),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_builder::build_fixture_root;
    use crate::paths::AppPaths;

    #[test]
    fn keys_ignore_order_case_accents_and_suffixes() {
        assert_eq!(
            person_key("Doherty, Patrick"),
            person_key("patrick DOHERTY")
        );
        assert_eq!(person_key("José Núñez"), person_key("Jose Nunez"));
        assert_eq!(
            clean_person_name("Patrick Doherty (External)").as_deref(),
            Some("Patrick Doherty")
        );
        assert_eq!(
            clean_person_name("Doherty, Patrick").as_deref(),
            Some("Patrick Doherty")
        );
        assert_eq!(
            clean_person_name("Jason Huang, Available, No response").as_deref(),
            Some("Jason Huang")
        );
        for junk in [
            "Me",
            "Speaker 3",
            "Speaker",
            "Shared content view",
            "Others invited, 2 total",
            "Meeting join | Userpilot 2",
            "teams.microsoft.com/v2/ https://x",
            "12345",
            "  ",
            "(Guest)",
        ] {
            assert_eq!(clean_person_name(junk), None, "{junk}");
        }
    }

    #[test]
    fn sync_add_rename_merge_remove() {
        let mut people = People::default();
        assert!(people.sync([
            "Priya Natarajan",
            "Me",
            "Natarajan, Priya",
            "Speaker 2",
            "Sam Lee"
        ]));
        assert_eq!(people.people.len(), 2);
        assert!(!people.sync(["priya natarajan (External)"]));

        let priya = people.find_by_name("Priya Natarajan").unwrap().id.clone();
        let sam = people.find_by_name("Sam Lee").unwrap().id.clone();
        assert!(people.rename(&priya, "Sam Lee").is_err());
        let p = people.rename(&priya, "Priya N.").unwrap();
        assert_eq!(p.aliases, ["Priya Natarajan"]);
        assert!(p.matches("Natarajan, Priya"));

        let manual = people.add("Samuel Lee").unwrap();
        assert!(manual.manual);
        assert_eq!(people.add("samuel lee").unwrap().id, manual.id);
        let merged = people.merge(&sam, &manual.id).unwrap();
        assert_eq!(merged.aliases, ["Samuel Lee"]);
        assert!(merged.manual);
        assert!(people.merge(&sam, &sam).is_err());
        assert!(people.set_aliases(&sam, &["Priya N.".into()]).is_err());
        let p = people
            .set_aliases(&sam, &["Sammy".into(), " sammy ".into(), "Sam Lee".into()])
            .unwrap();
        assert_eq!(p.aliases, ["Sammy"]);

        people.remove(&sam).unwrap();
        assert!(!people.sync(["Sam Lee"]), "a removed person stays removed");
        assert!(
            people.add("Sam Lee").unwrap().manual,
            "unless added back by hand"
        );
        assert!(people.set_hidden(&priya, true).unwrap().hidden);
    }

    #[test]
    fn index_totals_meetings_and_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(tmp.path()).unwrap();
        let id = build_fixture_root(root).unwrap();
        let paths = AppPaths::for_root(root);
        let index = Index::open_ro(&paths.db_path).unwrap();

        let names = observed_names(&index).unwrap();
        assert!(names.iter().any(|n| n == "Priya Natarajan"), "{names:?}");
        let mut people = People::default();
        people.sync(names.iter().map(String::as_str));
        people.add("Nobody Yet").unwrap();
        assert!(people.find_by_name("Me").is_none());

        let list = list_people(&index, &people).unwrap();
        let priya = list
            .iter()
            .find(|p| p.person.name == "Priya Natarajan")
            .unwrap();
        assert_eq!(priya.meetings, 1);
        assert!(priya.lines > 0 && priya.speech_ms > 0);
        assert!(priya.last_meeting_at.is_some());
        let nobody = list.last().unwrap();
        assert_eq!(
            (nobody.person.name.as_str(), nobody.meetings),
            ("Nobody Yet", 0)
        );

        let meetings = person_meetings(&index, &priya.person).unwrap();
        assert_eq!(meetings.len(), 1);
        assert_eq!(meetings[0].meeting.id, id);
        assert_eq!(meetings[0].lines, priya.lines);

        let all = person_lines(&index, &priya.person, None, 0, 0).unwrap();
        assert_eq!(all.total, priya.lines);
        assert!(
            all.lines
                .windows(2)
                .all(|w| w[0].offset_ms <= w[1].offset_ms)
        );
        let word = all.lines[0]
            .text
            .split_whitespace()
            .next()
            .unwrap()
            .to_uppercase();
        let some = person_lines(&index, &priya.person, Some(&word), 1, 0).unwrap();
        assert!(some.total >= 1 && some.lines.len() == 1);
        let none = person_lines(&index, &priya.person, Some("zzzz%_"), 0, 0).unwrap();
        assert_eq!(none.total, 0);
        let nothing = person_lines(&index, &nobody.person, None, 0, 0).unwrap();
        assert_eq!(nothing.total, 0);
    }
}
