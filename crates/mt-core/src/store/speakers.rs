//! Speaker records, allocation, rename/merge and display naming (BACKEND-SPEC 1.1.8).

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::meeting_json::MeetingJson;
use super::transcript::TranscriptLine;
use crate::ids::SpeakerKey;
use crate::ipc::{self, SpeakerSource};
use crate::{Error, Result};

/// One speaker of a meeting as stored in `meeting.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpeakerRecord {
    pub key: SpeakerKey,
    pub name: Option<String>,
    pub source: SpeakerSource,
    pub colour_index: u8,
    /// "speaker_03" from the diarizer.
    pub cluster: Option<String>,
    pub ax_name: Option<String>,
}

/// The speakers of one meeting (persisted inside meeting.json).
#[derive(Clone, Debug)]
pub struct SpeakerTable {
    records: Vec<SpeakerRecord>,
    next_n: u32,
}

/// Display name of the "me" record when it has no name.
pub const ME_NAME: &str = "Me";
/// Display name for a key that has no record (for example the unresolved sentinel).
pub const UNKNOWN_SPEAKER_NAME: &str = "Speaker";
/// `participants` is capped at this many names (BACKEND-SPEC 5.1).
pub const MAX_PARTICIPANTS: usize = 40;
/// Number of speaker colours; index 0 is reserved for "me".
pub const COLOUR_COUNT: u8 = 8;

fn me_record() -> SpeakerRecord {
    SpeakerRecord {
        key: SpeakerKey::me(),
        name: Some(ME_NAME.to_owned()),
        source: SpeakerSource::Mic,
        colour_index: 0,
        cluster: None,
        ax_name: None,
    }
}

/// `N` of an `s<N>` key; `None` for "me", the unresolved sentinel or anything else.
fn key_number(key: &SpeakerKey) -> Option<u32> {
    key.as_str().strip_prefix('s')?.parse().ok()
}

impl SpeakerTable {
    /// Contains "me" (name "Me", source mic, colour 0).
    pub fn new() -> Self {
        Self {
            records: vec![me_record()],
            next_n: 1,
        }
    }

    /// Rebuilds the table from `meeting.json`. A missing "me" record is restored; duplicate keys keep the first
    /// record; `next_n` continues after the highest `s<N>` so keys are never reused.
    pub fn from_json(m: &MeetingJson) -> Self {
        Self::from_records(m.speakers.clone())
    }

    /// Same as [`SpeakerTable::from_json`] from a bare record list (for example the index's `speakers_json`).
    pub fn from_records(records: Vec<SpeakerRecord>) -> Self {
        let mut out: Vec<SpeakerRecord> = Vec::with_capacity(records.len() + 1);
        for r in records {
            if r.key.is_unresolved() || out.iter().any(|o| o.key == r.key) {
                tracing::warn!(key = %r.key, "speakers: dropping duplicate or unresolved record");
                continue;
            }
            out.push(r);
        }
        if !out.iter().any(|r| r.key.is_me()) {
            out.insert(0, me_record());
        }
        let next_n = out
            .iter()
            .filter_map(|r| key_number(&r.key))
            .max()
            .unwrap_or(0)
            + 1;
        Self {
            records: out,
            next_n,
        }
    }

    /// All records in allocation order ("me" included).
    pub fn records(&self) -> &[SpeakerRecord] {
        &self.records
    }

    /// The record for `key`, if any.
    pub fn get(&self, key: &SpeakerKey) -> Option<&SpeakerRecord> {
        self.records.iter().find(|r| &r.key == key)
    }

    /// Mutable access to one record (resolver and merge code set `cluster`/`ax_name`).
    pub fn get_mut(&mut self, key: &SpeakerKey) -> Option<&mut SpeakerRecord> {
        self.records.iter_mut().find(|r| &r.key == key)
    }

    /// Whether `key` has a record.
    pub fn contains(&self, key: &SpeakerKey) -> bool {
        self.get(key).is_some()
    }

    /// Allocates `s<N>`. The colour is `N % 8` when that is non-zero and not already used by another record, else
    /// the first free colour in 1..=7, else `N % 8` (or 1); the same rule as the frontend's `colourIndexForKey`, so
    /// live and persisted colours agree.
    pub fn allocate(&mut self, source: SpeakerSource, name: Option<String>) -> SpeakerKey {
        let n = self.next_n;
        self.next_n += 1;
        let key = SpeakerKey::numbered(n);
        let colour_index = self.pick_colour(n);
        let name = name.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        self.records.push(SpeakerRecord {
            key: key.clone(),
            ax_name: if source == SpeakerSource::Ax {
                name.clone()
            } else {
                None
            },
            name,
            source,
            colour_index,
            cluster: None,
        });
        key
    }

    fn pick_colour(&self, n: u32) -> u8 {
        let taken: Vec<u8> = self.records.iter().map(|r| r.colour_index).collect();
        // `n % 8` is < 8, so the cast cannot truncate.
        let preferred = (n % u32::from(COLOUR_COUNT)) as u8;
        if preferred > 0 && !taken.contains(&preferred) {
            return preferred;
        }
        if let Some(free) = (1..COLOUR_COUNT).find(|c| !taken.contains(c)) {
            return free;
        }
        if preferred > 0 { preferred } else { 1 }
    }

    /// Normalised match (case/space-insensitive) else `allocate(Ax, Some(name))`.
    ///
    /// Matches a record's `name` or its `ax_name`; the "me" record never matches (the local user's own roster entry
    /// is not a remote speaker).
    pub fn key_for_ax_name(&mut self, name: &str) -> SpeakerKey {
        let norm = normalise_name(name);
        let hit = self.records.iter().find(|r| {
            !r.key.is_me()
                && (r.name.as_deref().map(normalise_name).as_deref() == Some(norm.as_str())
                    || r.ax_name.as_deref().map(normalise_name).as_deref() == Some(norm.as_str()))
        });
        match hit {
            Some(r) => r.key.clone(),
            None => self.allocate(SpeakerSource::Ax, Some(name.to_owned())),
        }
    }

    /// Existing record with this cluster, else `allocate(Diarization, None)`.
    pub fn key_for_cluster(&mut self, cluster: &str) -> SpeakerKey {
        if let Some(r) = self
            .records
            .iter()
            .find(|r| r.cluster.as_deref() == Some(cluster))
        {
            return r.key.clone();
        }
        let key = self.allocate(SpeakerSource::Diarization, None);
        if let Some(r) = self.get_mut(&key) {
            r.cluster = Some(cluster.to_owned());
        }
        key
    }

    /// Rename: sets name+source=User. If another record has the same normalised name, merge into *that* record and
    /// return (surviving, removed).
    ///
    /// When either side of a merge is "me", "me" survives (it must always exist). The survivor takes the new
    /// spelling and keeps its own `cluster`/`ax_name`, inheriting the removed record's where it has none. An empty
    /// name is rejected with `Error::Settings`; an unknown key is `Error::SpeakerNotFound`.
    pub fn rename(
        &mut self,
        key: &SpeakerKey,
        name: &str,
    ) -> Result<(SpeakerKey, Option<SpeakerKey>)> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Settings("speaker name must not be empty".into()));
        }
        if !self.contains(key) {
            return Err(Error::SpeakerNotFound(key.clone()));
        }
        let norm = normalise_name(name);
        let other = self
            .records
            .iter()
            .find(|r| {
                &r.key != key && r.name.as_deref().map(normalise_name).as_deref() == Some(&norm)
            })
            .map(|r| r.key.clone());

        let Some(other) = other else {
            let r = self
                .get_mut(key)
                .ok_or_else(|| Error::SpeakerNotFound(key.clone()))?;
            r.name = Some(name.to_owned());
            if !r.key.is_me() {
                r.source = SpeakerSource::User;
            }
            return Ok((key.clone(), None));
        };

        let (surviving, removed) = if key.is_me() {
            (key.clone(), other)
        } else {
            (other, key.clone())
        };
        let removed_pos = self
            .records
            .iter()
            .position(|r| r.key == removed)
            .ok_or_else(|| Error::SpeakerNotFound(removed.clone()))?;
        let removed_rec = self.records.remove(removed_pos);
        let s = self
            .get_mut(&surviving)
            .ok_or_else(|| Error::SpeakerNotFound(surviving.clone()))?;
        s.name = Some(name.to_owned());
        if !s.key.is_me() {
            s.source = SpeakerSource::User;
        }
        if s.cluster.is_none() {
            s.cluster = removed_rec.cluster;
        }
        if s.ax_name.is_none() {
            s.ax_name = removed_rec.ax_name;
        }
        Ok((surviving, Some(removed)))
    }

    /// Finds the record whose name normalises to `name`'s, else allocates a `User` record with that name. Used when
    /// the user moves single segments to a named speaker.
    pub fn key_for_user_name(&mut self, name: &str) -> Result<SpeakerKey> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Settings("speaker name must not be empty".into()));
        }
        let norm = normalise_name(name);
        if let Some(r) = self
            .records
            .iter()
            .find(|r| r.name.as_deref().map(normalise_name).as_deref() == Some(&norm))
        {
            return Ok(r.key.clone());
        }
        Ok(self.allocate(SpeakerSource::User, Some(name.to_owned())))
    }

    /// Removes a record that no transcript line uses any more. "me" is never removed. Returns whether it was removed.
    pub fn remove_unused(&mut self, key: &SpeakerKey, stats: &SpeakerStats) -> bool {
        if key.is_me() || stats.0.get(key).is_some_and(|(n, _)| *n > 0) {
            return false;
        }
        let before = self.records.len();
        self.records.retain(|r| &r.key != key);
        before != self.records.len()
    }

    /// name, or "Speaker N" where N = ordinal among unnamed non-me records (stable), or "Me".
    pub fn display_name(&self, key: &SpeakerKey) -> String {
        let Some(rec) = self.get(key) else {
            return UNKNOWN_SPEAKER_NAME.to_owned();
        };
        if let Some(name) = rec.name.as_deref().filter(|n| !n.trim().is_empty()) {
            return name.to_owned();
        }
        if rec.key.is_me() {
            return ME_NAME.to_owned();
        }
        let ordinal = self
            .records
            .iter()
            .filter(|r| !r.key.is_me() && r.name.as_deref().is_none_or(|n| n.trim().is_empty()))
            .position(|r| &r.key == key)
            .map_or(1, |p| p + 1);
        format!("Speaker {ordinal}")
    }

    /// Fills segment_count, speech_ms.
    pub fn to_ipc(&self, stats: &SpeakerStats) -> Vec<ipc::Speaker> {
        self.records
            .iter()
            .map(|r| {
                let (segment_count, speech_ms) = stats.0.get(&r.key).copied().unwrap_or((0, 0));
                ipc::Speaker {
                    key: r.key.clone(),
                    name: r.name.clone(),
                    colour_index: r.colour_index,
                    source: r.source,
                    segment_count,
                    speech_ms,
                }
            })
            .collect()
    }

    /// Display names in speaking-time order, "Me" last; roster names not matched to a speaker appended.
    ///
    /// Order (BACKEND-SPEC 5.1): named speakers by speech time desc, then unnamed "Speaker N" that spoke by speech
    /// time desc, then roster-only names alphabetically, then "Me". Ties break on display name. Capped at 40 with
    /// "Me" kept last.
    pub fn participants(&self, stats: &SpeakerStats, roster: &[String]) -> Vec<String> {
        let speech = |k: &SpeakerKey| stats.0.get(k).copied().unwrap_or((0, 0));
        let mut named: Vec<(u64, String)> = Vec::new();
        let mut unnamed: Vec<(u64, String)> = Vec::new();
        for r in self.records.iter().filter(|r| !r.key.is_me()) {
            let (segs, ms) = speech(&r.key);
            let display = self.display_name(&r.key);
            if r.name.as_deref().is_some_and(|n| !n.trim().is_empty()) {
                named.push((ms, display));
            } else if segs > 0 {
                unnamed.push((ms, display));
            }
        }
        let by_speech =
            |a: &(u64, String), b: &(u64, String)| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1));
        named.sort_by(by_speech);
        unnamed.sort_by(by_speech);

        let mut seen: Vec<String> = Vec::new();
        let mut out: Vec<String> = Vec::new();
        for (_, name) in named.into_iter().chain(unnamed) {
            let norm = normalise_name(&name);
            if !seen.contains(&norm) {
                seen.push(norm);
                out.push(name);
            }
        }
        // Roster names already represented by a record's name or AX name are not repeated.
        for r in &self.records {
            for n in [r.name.as_deref(), r.ax_name.as_deref()]
                .into_iter()
                .flatten()
            {
                let norm = normalise_name(n);
                if !seen.contains(&norm) {
                    seen.push(norm);
                }
            }
        }
        // Cleaned here as well as on the way in, so meetings stored before the clean-up are repaired when their
        // participants are derived again.
        let mut silent: Vec<String> = roster
            .iter()
            .filter_map(|n| clean_participant_name(n))
            .collect();
        silent.sort_by_key(|n| (n.to_lowercase(), n.clone()));
        for n in silent {
            let norm = normalise_name(&n);
            if !seen.contains(&norm) {
                seen.push(norm);
                out.push(n);
            }
        }
        out.truncate(MAX_PARTICIPANTS - 1);
        out.push(self.display_name(&SpeakerKey::me()));
        out
    }
}

impl Default for SpeakerTable {
    fn default() -> Self {
        Self::new()
    }
}

/// Per-speaker (segments, speech_ms).
#[derive(Clone, Debug, Default)]
pub struct SpeakerStats(pub HashMap<SpeakerKey, (u32, u64)>);

impl SpeakerStats {
    /// Sums segment count and duration per speaker key.
    pub fn from_lines(lines: &[TranscriptLine]) -> Self {
        let mut map: HashMap<SpeakerKey, (u32, u64)> = HashMap::new();
        for l in lines {
            let e = map.entry(l.speaker_key.clone()).or_insert((0, 0));
            e.0 = e.0.saturating_add(1);
            e.1 = e.1.saturating_add(l.duration_ms);
        }
        Self(map)
    }
}

/// Accessibility labels of the meeting window that sit where a participant's name is looked for but are not people
/// (normalised). Teams wraps the whole stage in a landmark called "Shared content view"; it was read as the name of
/// whoever was talking and credited with hundreds of lines in real meetings (2026-11-19, 2026-12-03).
pub const NON_PERSON_NAMES: &[&str] = &[
    "shared content view",
    "shared content",
    "content view",
    "meeting stage",
    "meeting content",
    "meeting chat",
    "together mode",
    "gallery",
    "participants",
    "people",
    "unknown",
    "unknown user",
];

/// Whether `name` is a label of the meeting window rather than a participant. An empty name is not a person either.
pub fn is_non_person_name(name: &str) -> bool {
    let n = normalise_name(name);
    n.is_empty() || NON_PERSON_NAMES.contains(&n.as_str())
}

/// Presence and status words Teams appends to a name in some lists ("Nesa Kumar In a call", "+1 203-252-1269
/// External unfamiliar"); lower case, longest first.
pub const NAME_STATUS_SUFFIXES: &[&str] = &[
    "external unfamiliar",
    "do not disturb",
    "out of office",
    "be right back",
    "in a meeting",
    "appear away",
    "presenting",
    "in a call",
    "available",
    "unfamiliar",
    "external",
    "offline",
    "focusing",
    "(guest)",
    "busy",
    "away",
];

/// `name` without trailing presence words and surrounding space. A name that is nothing but such words is returned
/// as it came.
pub fn clean_person_name(name: &str) -> String {
    let original = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut rest = original.as_str();
    loop {
        let lower = rest.to_lowercase();
        let Some(suffix) = NAME_STATUS_SUFFIXES.iter().find(|s| {
            lower.len() > s.len()
                && lower.ends_with(**s)
                && lower[..lower.len() - s.len()].ends_with(' ')
        }) else {
            break;
        };
        // Suffixes are ASCII, so byte lengths agree between `rest` and `lower`.
        rest = rest[..rest.len() - suffix.len()].trim_end();
    }
    if rest.is_empty() {
        original
    } else {
        rest.to_owned()
    }
}

/// Case- and whitespace-insensitive comparison key for names.
pub fn normalise_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Presence, invitation-response and role words Teams appends to a name in its People pane
/// ("Jason Huang, Available, No response"). Seen in stored meetings between 2026-11-17 and 2026-12-03.
const ROSTER_STATUS_WORDS: [&str; 21] = [
    "available",
    "away",
    "busy",
    "offline",
    "do not disturb",
    "be right back",
    "in a call",
    "in a meeting",
    "presenting",
    "focusing",
    "out of office",
    "status unknown",
    "accepted",
    "declined",
    "tentative",
    "no response",
    "organizer",
    "co-organizer",
    "presenter",
    "attendee",
    "unverified",
];
/// Status phrases that carry a variable tail ("Hand raised position 1", "Has control of production tools").
const ROSTER_STATUS_PREFIXES: [&str; 2] = ["hand raised", "has control"];
/// Trailing markers Teams adds to people outside the organisation ("Lau, Renee External unfamiliar").
const ROSTER_NAME_MARKERS: [&str; 3] = [" external unfamiliar", " external", " unfamiliar"];
/// Labels of the call window that are not people.
const ROSTER_NOT_PEOPLE: [&str; 1] = ["shared content view"];

/// The person's name inside one roster label of the Teams call window, or None when the label is not a person.
///
/// Drops section headers ("Others invited, 4 total", "Waiting in lobby, 1 total"), window parts ("Shared content
/// view") and the status Teams appends to a name ("Jason Huang, Available, No response" is "Jason Huang";
/// "Lau, Renee External unfamiliar" is "Lau, Renee"). Anything it does not recognise is kept as it is.
pub fn clean_participant_name(raw: &str) -> Option<String> {
    let mut name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = name.to_lowercase();
    if name.is_empty() || ROSTER_NOT_PEOPLE.contains(&lower.as_str()) {
        return None;
    }
    // "<header>, <n> total"
    if let Some((_, tail)) = lower.rsplit_once(", ")
        && let Some(count) = tail.strip_suffix(" total")
        && !count.is_empty()
        && count.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let is_status = |part: &str| {
        let part = part.trim().to_lowercase();
        ROSTER_STATUS_WORDS.contains(&part.as_str())
            || ROSTER_STATUS_PREFIXES.iter().any(|p| part.starts_with(p))
    };
    while let Some((head, tail)) = name.rsplit_once(", ") {
        if !is_status(tail) {
            break;
        }
        name = head.to_owned();
    }
    for marker in ROSTER_NAME_MARKERS {
        if name.to_lowercase().ends_with(marker) {
            name.truncate(name.len() - marker.len());
            break;
        }
    }
    let name = name.trim().trim_end_matches(',').trim();
    (!name.is_empty() && !is_status(name)).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_words_are_not_part_of_a_name() {
        assert_eq!(clean_person_name("Nesa Kumar In a call"), "Nesa Kumar");
        assert_eq!(
            clean_person_name("+1 203-252-1269  External unfamiliar"),
            "+1 203-252-1269"
        );
        assert_eq!(clean_person_name(" Jason  Huang "), "Jason Huang");
        assert_eq!(clean_person_name("Tom R. (Guest)"), "Tom R.");
        // Not a suffix of its own word, and never an empty result.
        assert_eq!(clean_person_name("Faraway"), "Faraway");
        assert_eq!(clean_person_name("Busy"), "Busy");
        assert!(is_non_person_name("Shared content view"));
        assert!(!is_non_person_name("Shared Jones"));
    }
    use crate::ids::SegmentId;
    use crate::ipc::Source;

    fn line(key: &SpeakerKey, offset: u64, dur: u64) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(Source::System, (offset / 1000) as u32),
            offset_ms: offset,
            duration_ms: dur,
            source: if key.is_me() {
                Source::Mic
            } else {
                Source::System
            },
            speaker_key: key.clone(),
            speaker: None,
            speaker_source: SpeakerSource::Ax,
            text: "x".into(),
            words: vec![],
            engine: "orukeet/online_ws".into(),
            truncated: false,
            asr_text: None,
        }
    }

    #[test]
    fn new_has_me_and_allocation_is_sequential() {
        let mut t = SpeakerTable::new();
        assert_eq!(t.records().len(), 1);
        assert_eq!(t.display_name(&SpeakerKey::me()), "Me");
        let a = t.allocate(SpeakerSource::Diarization, None);
        let b = t.allocate(SpeakerSource::Ax, Some("Priya".into()));
        assert_eq!(a.as_str(), "s1");
        assert_eq!(b.as_str(), "s2");
        assert_eq!(t.get(&a).map(|r| r.colour_index), Some(1));
        assert_eq!(t.get(&b).map(|r| r.colour_index), Some(2));
        assert_eq!(
            t.get(&b).and_then(|r| r.ax_name.clone()).as_deref(),
            Some("Priya")
        );
    }

    #[test]
    fn colours_skip_zero_and_avoid_collisions() {
        let mut t = SpeakerTable::new();
        let keys: Vec<_> = (0..9)
            .map(|_| t.allocate(SpeakerSource::Diarization, None))
            .collect();
        let colours: Vec<u8> = keys
            .iter()
            .map(|k| t.get(k).map_or(99, |r| r.colour_index))
            .collect();
        assert_eq!(&colours[..7], &[1, 2, 3, 4, 5, 6, 7]);
        // s8 % 8 == 0 and all are taken: falls back to 1; s9 prefers 1.
        assert!(colours[7] >= 1 && colours[8] >= 1);
        assert!(colours.iter().all(|c| *c != 0));
    }

    #[test]
    fn ax_and_cluster_lookup() {
        let mut t = SpeakerTable::new();
        let p = t.key_for_ax_name("Priya  Natarajan");
        assert_eq!(t.key_for_ax_name("priya natarajan"), p);
        let c = t.key_for_cluster("speaker_01");
        assert_eq!(t.key_for_cluster("speaker_01"), c);
        assert_ne!(c, p);
        assert_eq!(
            t.get(&c).map(|r| r.source),
            Some(SpeakerSource::Diarization)
        );
        // "me" is never matched by AX names.
        let m = t.key_for_ax_name("Me");
        assert!(!m.is_me());
    }

    #[test]
    fn display_numbering_is_by_first_appearance_among_unnamed() {
        let mut t = SpeakerTable::new();
        let named = t.allocate(SpeakerSource::Ax, Some("Priya".into()));
        let a = t.allocate(SpeakerSource::Diarization, None);
        let b = t.allocate(SpeakerSource::Diarization, None);
        assert_eq!(t.display_name(&named), "Priya");
        assert_eq!(t.display_name(&a), "Speaker 1");
        assert_eq!(t.display_name(&b), "Speaker 2");
        // A later allocation never renumbers existing labels.
        let c = t.allocate(SpeakerSource::Diarization, None);
        assert_eq!(t.display_name(&a), "Speaker 1");
        assert_eq!(t.display_name(&b), "Speaker 2");
        assert_eq!(t.display_name(&c), "Speaker 3");
        assert_eq!(
            t.display_name(&SpeakerKey::unresolved()),
            UNKNOWN_SPEAKER_NAME
        );
    }

    #[test]
    fn rename_without_collision_sets_user_source() {
        let mut t = SpeakerTable::new();
        let a = t.allocate(SpeakerSource::Diarization, None);
        let (s, r) = t.rename(&a, "  Tom Reilly ").expect("rename");
        assert_eq!((s, r), (a.clone(), None));
        let rec = t.get(&a).expect("rec");
        assert_eq!(rec.name.as_deref(), Some("Tom Reilly"));
        assert_eq!(rec.source, SpeakerSource::User);
        assert!(t.rename(&a, "   ").is_err());
        assert!(matches!(
            t.rename(&SpeakerKey::numbered(99), "x"),
            Err(Error::SpeakerNotFound(_))
        ));
    }

    #[test]
    fn rename_merges_into_existing_name() {
        let mut t = SpeakerTable::new();
        let priya = t.key_for_ax_name("Priya Natarajan");
        let unnamed = t.key_for_cluster("speaker_03");
        let (surviving, removed) = t.rename(&unnamed, "PRIYA natarajan").expect("merge");
        assert_eq!(surviving, priya);
        assert_eq!(removed, Some(unnamed.clone()));
        assert!(t.get(&unnamed).is_none());
        let rec = t.get(&priya).expect("survivor");
        assert_eq!(rec.source, SpeakerSource::User);
        assert_eq!(rec.cluster.as_deref(), Some("speaker_03"));
        assert_eq!(rec.name.as_deref(), Some("PRIYA natarajan"));
        // Keys are never reused after a merge.
        assert_eq!(t.allocate(SpeakerSource::Diarization, None).as_str(), "s3");
    }

    #[test]
    fn rename_to_me_keeps_me() {
        let mut t = SpeakerTable::new();
        let a = t.allocate(SpeakerSource::Diarization, None);
        let (surviving, removed) = t.rename(&a, "me").expect("merge into me");
        assert!(surviving.is_me());
        assert_eq!(removed, Some(a));
        assert!(t.get(&SpeakerKey::me()).is_some());
        assert_eq!(
            t.get(&SpeakerKey::me()).map(|r| r.source),
            Some(SpeakerSource::Mic)
        );
    }

    #[test]
    fn from_json_restores_me_and_continues_numbering() {
        let recs = vec![SpeakerRecord {
            key: SpeakerKey::numbered(4),
            name: None,
            source: SpeakerSource::Diarization,
            colour_index: 4,
            cluster: Some("speaker_00".into()),
            ax_name: None,
        }];
        let mut t = SpeakerTable::from_records(recs);
        assert!(t.get(&SpeakerKey::me()).is_some());
        assert_eq!(t.allocate(SpeakerSource::Diarization, None).as_str(), "s5");
    }

    #[test]
    fn participants_ordering() {
        let mut t = SpeakerTable::new();
        let priya = t.key_for_ax_name("Priya Natarajan");
        let tom = t.allocate(SpeakerSource::User, Some("Tom Reilly".into()));
        let anon = t.key_for_cluster("speaker_01");
        let silent_anon = t.key_for_cluster("speaker_02");
        let lines = vec![
            line(&priya, 0, 5_000),
            line(&tom, 10_000, 9_000),
            line(&anon, 20_000, 2_000),
            line(&SpeakerKey::me(), 30_000, 60_000),
        ];
        let stats = SpeakerStats::from_lines(&lines);
        assert_eq!(stats.0.get(&tom), Some(&(1, 9_000)));
        let roster = vec![
            "priya natarajan".to_owned(),
            "Zed Silent".to_owned(),
            "Anna Quiet".to_owned(),
        ];
        let p = t.participants(&stats, &roster);
        assert_eq!(
            p,
            vec![
                "Tom Reilly",
                "Priya Natarajan",
                "Speaker 1",
                "Anna Quiet",
                "Zed Silent",
                "Me"
            ]
        );
        assert!(!p.contains(&t.display_name(&silent_anon)));
    }

    #[test]
    fn participants_cap_keeps_me_last() {
        let t = SpeakerTable::new();
        let roster: Vec<String> = (0..100).map(|i| format!("Person {i:03}")).collect();
        let p = t.participants(&SpeakerStats::default(), &roster);
        assert_eq!(p.len(), MAX_PARTICIPANTS);
        assert_eq!(p.last().map(String::as_str), Some("Me"));
    }

    #[test]
    fn to_ipc_fills_stats() {
        let mut t = SpeakerTable::new();
        let a = t.allocate(SpeakerSource::Diarization, None);
        let stats = SpeakerStats::from_lines(&[line(&a, 0, 1_500), line(&a, 2_000, 500)]);
        let v = t.to_ipc(&stats);
        assert_eq!(v.len(), 2);
        assert_eq!((v[1].segment_count, v[1].speech_ms), (2, 2_000));
        assert_eq!((v[0].segment_count, v[0].speech_ms), (0, 0));
    }

    #[test]
    fn normalise() {
        assert_eq!(normalise_name("  Tom   R. "), "tom r.");
        assert_eq!(normalise_name("ÉVA"), "éva");
    }

    /// Labels stored as participants between 2026-11-17 and 2026-12-03.
    #[test]
    fn roster_labels_are_reduced_to_names() {
        let rows = [
            ("Jason Huang, Available, No response", Some("Jason Huang")),
            (
                "Jennifer McKenney, In a call, Accepted",
                Some("Jennifer McKenney"),
            ),
            ("Akash Agrawal, Status unknown", Some("Akash Agrawal")),
            (
                "Anirudh Parmar, Available, Tentative",
                Some("Anirudh Parmar"),
            ),
            (
                "Nitin Yadav, Out of office, No response",
                Some("Nitin Yadav"),
            ),
            (
                "Mihir Shilpi, Organizer, Hand raised position 1",
                Some("Mihir Shilpi"),
            ),
            (
                "Kishore Babu Konuri, Has control of production tools",
                Some("Kishore Babu Konuri"),
            ),
            (
                "Murillo, Ismael External unfamiliar",
                Some("Murillo, Ismael"),
            ),
            (
                "Java Conference Room, Available, Accepted",
                Some("Java Conference Room"),
            ),
            ("Tom R. (Guest)", Some("Tom R. (Guest)")),
            ("  Priya   Natarajan ", Some("Priya Natarajan")),
            ("Others invited, 4 total", None),
            ("People added to the chat, 20 total", None),
            ("Waiting in lobby, 1 total", None),
            ("Shared content view", None),
            ("Available", None),
            ("", None),
        ];
        for (raw, want) in rows {
            assert_eq!(clean_participant_name(raw).as_deref(), want, "{raw:?}");
        }
    }

    #[test]
    fn participants_from_a_polluted_roster_are_clean_and_deduplicated() {
        let t = SpeakerTable::default();
        let roster: Vec<String> = [
            "Shared content view",
            "Jason Huang",
            "Jason Huang, Available, No response",
            "Jason Huang, Away",
            "Others invited, 2 total",
            "Lau, Renee External unfamiliar",
        ]
        .map(String::from)
        .to_vec();
        let p = t.participants(&SpeakerStats::default(), &roster);
        assert_eq!(p, vec!["Jason Huang", "Lau, Renee", "Me"]);
    }
}
