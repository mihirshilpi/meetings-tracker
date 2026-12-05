//! Speaker post-pass: what runs after voice clusters and Teams names have been applied to the transcript.
//!
//! Voice clustering over-splits (one remote voice came out as 5 to 16 clusters in real calls) and the meeting app's
//! accessibility tree names things that are not people. Each step here removes one kind of phantom speaker. All
//! functions are pure over the transcript lines and the speaker table; none of them reads audio.
//!
//! 1. [`strip_non_person_speakers`]: "Shared content view" and other interface labels stop being people.
//! 2. [`smooth_islands`]: one short unnamed line between two lines of the same speaker joins that speaker.
//! 3. [`absorb_tiny_speakers`]: an unnamed speaker with a few seconds of speech in total joins its neighbours.
//! 4. [`cap_to_roster`]: no more remote speakers than Teams showed people, when Teams named most of the speech.
//!
//! Only *unnamed* speakers ("Speaker N", from clustering) are ever folded. A name from Teams, a name the user typed
//! and the microphone ("Me") are evidence and are never rewritten here.

use std::collections::{HashMap, HashSet};

use mt_core::ids::SpeakerKey;
use mt_core::ipc::{Source, SpeakerSource};
use mt_core::store::speakers::{SpeakerStats, SpeakerTable, is_non_person_name, normalise_name};
use mt_core::store::transcript::TranscriptLine;

/// Thresholds of the post-pass.
#[derive(Clone, Debug)]
pub struct PostPassOptions {
    /// A line no longer than this can be an island.
    pub island_max_ms: u64,
    /// Largest silence between an island and each of its neighbours.
    pub island_gap_ms: u64,
    /// An unnamed speaker below this share of all remote speech is tiny...
    pub tiny_share: f64,
    /// ...but never when they spoke at least this long,
    pub tiny_ceiling_ms: u64,
    /// and always when they spoke less than this (subject to [`Self::tiny_max_share`]).
    pub tiny_floor_ms: u64,
    /// A speaker with at least this share of remote speech is never tiny (short calls).
    pub tiny_max_share: f64,
    /// Share of remote speech that must carry a real name before the roster size limits the speaker count.
    pub cap_min_named_share: f64,
}

impl Default for PostPassOptions {
    fn default() -> Self {
        Self {
            island_max_ms: 2_500,
            island_gap_ms: 2_000,
            tiny_share: 0.015,
            tiny_ceiling_ms: 20_000,
            tiny_floor_ms: 5_000,
            tiny_max_share: 0.25,
            cap_min_named_share: 0.5,
        }
    }
}

/// What [`run`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PostPassReport {
    /// Interface labels that had been recorded as speakers or roster entries.
    pub removed_labels: Vec<String>,
    /// Lines moved by [`smooth_islands`].
    pub islands: usize,
    /// Unnamed speakers folded by [`absorb_tiny_speakers`].
    pub absorbed: usize,
    /// Unnamed speakers folded by [`cap_to_roster`].
    pub capped: usize,
}

impl PostPassReport {
    /// Whether any transcript line or speaker record changed.
    pub fn changed(&self) -> bool {
        !self.removed_labels.is_empty() || self.islands > 0 || self.absorbed > 0 || self.capped > 0
    }

    /// One line for `meeting.json.notes`, `None` when nothing changed.
    pub fn note(&self) -> Option<String> {
        if !self.changed() {
            return None;
        }
        let mut parts = Vec::new();
        if !self.removed_labels.is_empty() {
            parts.push(format!(
                "ignored {} as a speaker",
                self.removed_labels.join(", ")
            ));
        }
        let folded = self.absorbed + self.capped;
        if folded > 0 {
            parts.push(format!(
                "merged {folded} briefly heard unnamed voice{} into the speakers around them",
                if folded == 1 { "" } else { "s" }
            ));
        }
        if self.islands > 0 {
            parts.push(format!(
                "{} short line{} joined the surrounding speaker",
                self.islands,
                if self.islands == 1 { "" } else { "s" }
            ));
        }
        Some(format!("speaker cleanup: {}", parts.join("; ")))
    }
}

/// Steps 2 to 4 in order, then the denormalised display names. Step 1 runs earlier, before clusters are merged
/// (see [`strip_non_person_speakers`]), so its result is passed in to complete the report.
///
/// Unused speaker records are left for `merge::prune_unused_speakers`.
pub fn run(
    lines: &mut [TranscriptLine],
    speakers: &mut SpeakerTable,
    roster: &[String],
    opts: &PostPassOptions,
) -> PostPassReport {
    let islands = smooth_islands(lines, speakers, opts);
    let absorbed = absorb_tiny_speakers(lines, speakers, opts);
    let capped = match roster_remote_cap(roster, lines, speakers, opts) {
        Some(cap) => cap_to_roster(lines, speakers, cap),
        None => 0,
    };
    refresh_display_names(lines, speakers);
    PostPassReport {
        removed_labels: Vec::new(),
        islands,
        absorbed,
        capped,
    }
}

/// Rewrites every line's denormalised `speaker` from the table ("Speaker N" numbering depends on the whole table).
pub fn refresh_display_names(lines: &mut [TranscriptLine], speakers: &SpeakerTable) {
    for l in lines {
        l.speaker = Some(speakers.display_name(&l.speaker_key));
    }
}

/// Removes speaker records and roster entries whose name is an interface label (see
/// [`is_non_person_name`]). Returns the labels removed.
///
/// Their lines are real speech by somebody, so they move to one new unnamed speaker per removed record with
/// `speaker_source = diarization`: the cluster merge that follows treats them like any other unnamed line, and
/// without clusters the later steps fold them into the people around them. A name the user typed is left alone
/// even if it looks like a label.
pub fn strip_non_person_speakers(
    lines: &mut [TranscriptLine],
    speakers: &mut SpeakerTable,
    roster: &mut Vec<String>,
) -> Vec<String> {
    let mut removed: Vec<String> = Vec::new();
    let mut note = |label: &str| {
        let norm = normalise_name(label);
        if !removed.iter().any(|r| normalise_name(r) == norm) {
            removed.push(label.trim().to_owned());
        }
    };
    let bad: Vec<(SpeakerKey, String)> = speakers
        .records()
        .iter()
        .filter(|r| !r.key.is_me() && r.source != SpeakerSource::User)
        .filter_map(|r| {
            [r.name.as_deref(), r.ax_name.as_deref()]
                .into_iter()
                .flatten()
                .find(|n| !n.trim().is_empty() && is_non_person_name(n))
                .map(|n| (r.key.clone(), n.to_owned()))
        })
        .collect();
    for (key, label) in &bad {
        note(label);
        if lines.iter().any(|l| &l.speaker_key == key) {
            let fresh = speakers.allocate(SpeakerSource::Diarization, None);
            for l in lines.iter_mut().filter(|l| &l.speaker_key == key) {
                l.speaker_key = fresh.clone();
                l.speaker_source = SpeakerSource::Diarization;
            }
        }
        let stats = SpeakerStats::from_lines(lines);
        speakers.remove_unused(key, &stats);
    }
    roster.retain(|n| {
        let bad = is_non_person_name(n);
        if bad && !n.trim().is_empty() {
            note(n);
        }
        !bad
    });
    if !bad.is_empty() {
        refresh_display_names(lines, speakers);
    }
    removed
}

/// An unnamed speaker from clustering: the only kind of speaker the post-pass may fold into another.
fn is_foldable(key: &SpeakerKey, speakers: &SpeakerTable) -> bool {
    !key.is_me()
        && speakers.get(key).is_some_and(|r| {
            r.source == SpeakerSource::Diarization
                && r.name.as_deref().is_none_or(|n| n.trim().is_empty())
        })
}

/// Indices of the system lines in time order.
fn system_order(lines: &[TranscriptLine]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i].source == Source::System)
        .collect();
    order.sort_by_key(|&i| (lines[i].offset_ms, lines[i].end_ms(), i));
    order
}

fn assign(line: &mut TranscriptLine, key: &SpeakerKey, speakers: &SpeakerTable) {
    line.speaker_key = key.clone();
    line.speaker_source = speakers
        .get(key)
        .map_or(SpeakerSource::Diarization, |r| r.source);
}

/// A short unnamed line between two lines of one other speaker, with little silence on either side, is that
/// speaker: clustering flips a label for a breath or a cough far more often than a third person interjects for two
/// seconds in the middle of someone's sentence. Returns the number of lines moved.
///
/// Lines named by Teams or by the user are never moved.
pub fn smooth_islands(
    lines: &mut [TranscriptLine],
    speakers: &SpeakerTable,
    opts: &PostPassOptions,
) -> usize {
    let order = system_order(lines);
    let mut moves: Vec<(usize, SpeakerKey)> = Vec::new();
    for w in order.windows(3) {
        let (prev, cur, next) = (&lines[w[0]], &lines[w[1]], &lines[w[2]]);
        if cur.speaker_source == SpeakerSource::User
            || !is_foldable(&cur.speaker_key, speakers)
            || cur.duration_ms > opts.island_max_ms
            || prev.speaker_key != next.speaker_key
            || prev.speaker_key == cur.speaker_key
            || prev.speaker_key.is_unresolved()
        {
            continue;
        }
        let gap_before = cur.offset_ms.saturating_sub(prev.end_ms());
        let gap_after = next.offset_ms.saturating_sub(cur.end_ms());
        if gap_before <= opts.island_gap_ms && gap_after <= opts.island_gap_ms {
            moves.push((w[1], prev.speaker_key.clone()));
        }
    }
    for (i, key) in &moves {
        assign(&mut lines[*i], key, speakers);
    }
    moves.len()
}

/// Remote speech (ms) per speaker key.
fn remote_totals(lines: &[TranscriptLine]) -> HashMap<SpeakerKey, u64> {
    let mut t: HashMap<SpeakerKey, u64> = HashMap::new();
    for l in lines.iter().filter(|l| l.source == Source::System) {
        *t.entry(l.speaker_key.clone()).or_default() += l.duration_ms.max(1);
    }
    t
}

/// Gives every line of `key` to the speaker of the nearest remote line that is not `key` (the smaller silence wins,
/// the earlier line on a tie). Returns false, changing nothing, when `key` is the only remote speaker.
fn fold_into_neighbours(
    lines: &mut [TranscriptLine],
    speakers: &SpeakerTable,
    key: &SpeakerKey,
) -> bool {
    let order = system_order(lines);
    let mut moves: Vec<(usize, SpeakerKey)> = Vec::new();
    for (p, &i) in order.iter().enumerate() {
        if &lines[i].speaker_key != key || lines[i].speaker_source == SpeakerSource::User {
            continue;
        }
        let before = order[..p]
            .iter()
            .rev()
            .find(|&&j| &lines[j].speaker_key != key)
            .map(|&j| {
                (
                    lines[i].offset_ms.saturating_sub(lines[j].end_ms()),
                    lines[j].speaker_key.clone(),
                )
            });
        let after = order[p + 1..]
            .iter()
            .find(|&&j| &lines[j].speaker_key != key)
            .map(|&j| {
                (
                    lines[j].offset_ms.saturating_sub(lines[i].end_ms()),
                    lines[j].speaker_key.clone(),
                )
            });
        let target = match (before, after) {
            (Some(b), Some(a)) => Some(if a.0 < b.0 { a.1 } else { b.1 }),
            (Some(b), None) => Some(b.1),
            (None, Some(a)) => Some(a.1),
            (None, None) => None,
        };
        match target {
            Some(t) => moves.push((i, t)),
            None => return false,
        }
    }
    if moves.is_empty() {
        return false;
    }
    for (i, t) in &moves {
        assign(&mut lines[*i], t, speakers);
    }
    true
}

/// Folds unnamed speakers who spoke for only a few seconds in the whole meeting into the speakers around them.
/// Returns how many speakers were folded.
///
/// "Tiny" is less than [`PostPassOptions::tiny_share`] of all remote speech, clamped to between
/// [`PostPassOptions::tiny_floor_ms`] and [`PostPassOptions::tiny_ceiling_ms`]: 5 s in a short call, 13.5 s when
/// the others spoke for 15 minutes, never more than 20 s. A speaker holding a quarter of the remote speech is
/// never tiny, however short the call. The smallest goes first and totals are recomputed after each fold, so two
/// tiny speakers next to each other do not swallow one another and survive as one.
///
/// The cost is stated plainly: a real person who said one sentence and whom Teams never showed speaking is merged
/// into a neighbour. A person Teams named, however briefly they spoke, is kept.
pub fn absorb_tiny_speakers(
    lines: &mut [TranscriptLine],
    speakers: &SpeakerTable,
    opts: &PostPassOptions,
) -> usize {
    let mut folded = 0;
    let mut skip: HashSet<SpeakerKey> = HashSet::new();
    loop {
        let totals = remote_totals(lines);
        if totals.len() < 2 {
            break;
        }
        let total: u64 = totals.values().sum();
        let limit = ((total as f64 * opts.tiny_share) as u64)
            .clamp(opts.tiny_floor_ms, opts.tiny_ceiling_ms);
        let candidate = totals
            .iter()
            .filter(|(k, ms)| {
                !skip.contains(*k)
                    && is_foldable(k, speakers)
                    && **ms < limit
                    && (**ms as f64) < total as f64 * opts.tiny_max_share
            })
            .min_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.as_str().cmp(b.0.as_str())))
            .map(|(k, _)| k.clone());
        let Some(key) = candidate else { break };
        if fold_into_neighbours(lines, speakers, &key) {
            folded += 1;
        } else {
            skip.insert(key);
        }
    }
    folded
}

/// How many remote speakers the roster allows, or `None` when the roster cannot be trusted as a limit.
///
/// The roster is every person Teams showed during the call. It limits the speaker count only when at least two
/// people are on it (one person is the sole-named-speaker rule's case) and at least
/// [`PostPassOptions::cap_min_named_share`] of the remote speech already carries a real name: if Teams was naming
/// people most of the time, a voice it never named is far more likely a split of someone it did name than an extra
/// person. When names were mostly unavailable (the user presenting, Accessibility off) the roster is known to be
/// incomplete and nothing is capped. The user's own roster entry cannot be told apart here, so the limit can be
/// one too generous; it is never too strict because named speakers always count.
pub fn roster_remote_cap(
    roster: &[String],
    lines: &[TranscriptLine],
    speakers: &SpeakerTable,
    opts: &PostPassOptions,
) -> Option<usize> {
    let mut people: Vec<String> = roster
        .iter()
        .filter(|n| !is_non_person_name(n))
        .map(|n| normalise_name(n))
        .collect();
    people.sort();
    people.dedup();
    if people.len() < 2 {
        return None;
    }
    let totals = remote_totals(lines);
    let total: u64 = totals.values().sum();
    if total == 0 {
        return None;
    }
    let named: Vec<(&SpeakerKey, &u64)> = totals
        .iter()
        .filter(|(k, _)| !k.is_me() && !is_foldable(k, speakers) && speakers.contains(k))
        .collect();
    let named_ms: u64 = named.iter().map(|(_, ms)| **ms).sum();
    if (named_ms as f64) < total as f64 * opts.cap_min_named_share {
        return None;
    }
    Some(people.len().max(named.len()))
}

/// Folds the smallest unnamed speakers into their neighbours until at most `cap` remote speakers remain or only
/// named speakers are left. Returns how many were folded.
pub fn cap_to_roster(lines: &mut [TranscriptLine], speakers: &SpeakerTable, cap: usize) -> usize {
    let cap = cap.max(1);
    let mut folded = 0;
    let mut skip: HashSet<SpeakerKey> = HashSet::new();
    loop {
        let totals = remote_totals(lines);
        if totals.len() <= cap {
            break;
        }
        let candidate = totals
            .iter()
            .filter(|(k, _)| !skip.contains(*k) && is_foldable(k, speakers))
            .min_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.as_str().cmp(b.0.as_str())))
            .map(|(k, _)| k.clone());
        let Some(key) = candidate else { break };
        if fold_into_neighbours(lines, speakers, &key) {
            folded += 1;
        } else {
            skip.insert(key);
        }
    }
    folded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diarize::Cluster;
    use crate::merge::{
        MergeOptions, attribute_to_sole_named_speaker, merge_clusters, prune_unused_speakers,
        reconcile_ax_names,
    };
    use mt_core::ids::SegmentId;

    fn line(seq: u32, off: u64, dur: u64, key: &SpeakerKey, ss: SpeakerSource) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(Source::System, seq),
            offset_ms: off,
            duration_ms: dur,
            source: Source::System,
            speaker_key: key.clone(),
            speaker: None,
            speaker_source: ss,
            text: format!("line {seq}"),
            words: vec![],
            engine: "test".into(),
            truncated: false,
            asr_text: None,
        }
    }

    fn d(seq: u32, off: u64, dur: u64, key: &SpeakerKey) -> TranscriptLine {
        line(seq, off, dur, key, SpeakerSource::Diarization)
    }

    fn ax(seq: u32, off: u64, dur: u64, key: &SpeakerKey) -> TranscriptLine {
        line(seq, off, dur, key, SpeakerSource::Ax)
    }

    fn remote_names(lines: &[TranscriptLine], t: &SpeakerTable) -> Vec<String> {
        let mut names: Vec<String> = remote_totals(lines)
            .keys()
            .map(|k| t.display_name(k))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn shared_content_view_stops_being_a_person() {
        let mut t = SpeakerTable::new();
        let priya = t.key_for_ax_name("Priya Natarajan");
        let stage = t.key_for_ax_name("Shared content view");
        let mut lines = vec![
            ax(0, 0, 10_000, &priya),
            ax(1, 10_500, 8_000, &stage),
            ax(2, 19_000, 9_000, &priya),
        ];
        let mut roster = vec![
            "Priya Natarajan".to_owned(),
            "Shared content view".to_owned(),
        ];
        let removed = strip_non_person_speakers(&mut lines, &mut t, &mut roster);
        assert_eq!(removed, ["Shared content view"]);
        assert_eq!(roster, ["Priya Natarajan"]);
        assert!(!t.contains(&stage));
        assert_eq!(lines[1].speaker_source, SpeakerSource::Diarization);
        assert_eq!(lines[1].speaker.as_deref(), Some("Speaker 1"));
        // One name left: the existing sole-named rule gives her the line spoken while content was shared.
        assert!(attribute_to_sole_named_speaker(&mut lines, &mut t).is_some());
        prune_unused_speakers(&lines, &mut t);
        assert_eq!(remote_names(&lines, &t), ["Priya Natarajan"]);
    }

    #[test]
    fn a_user_typed_name_is_not_stripped() {
        let mut t = SpeakerTable::new();
        let k = t.key_for_user_name("Content").expect("key");
        let mut lines = vec![line(0, 0, 1_000, &k, SpeakerSource::User)];
        let mut roster = Vec::new();
        assert!(strip_non_person_speakers(&mut lines, &mut t, &mut roster).is_empty());
        assert_eq!(lines[0].speaker_key, k);
    }

    #[test]
    fn island_joins_the_speaker_on_both_sides() {
        let mut t = SpeakerTable::new();
        let a = t.key_for_cluster("speaker_00");
        let b = t.key_for_cluster("speaker_01");
        let c = t.key_for_cluster("speaker_02");
        let mut lines = vec![
            d(0, 0, 9_000, &a),
            d(1, 9_500, 1_500, &b), // island
            d(2, 11_200, 8_000, &a),
            d(3, 30_000, 1_500, &b), // 10 s of silence before: not an island
            d(4, 32_000, 6_000, &a),
            d(5, 38_500, 1_000, &b), // different speakers on each side: not an island
            d(6, 40_000, 6_000, &c),
            d(7, 46_500, 6_000, &b), // too long to be an island
            d(8, 53_000, 6_000, &c),
        ];
        assert_eq!(
            smooth_islands(&mut lines, &t, &PostPassOptions::default()),
            1
        );
        assert_eq!(lines[1].speaker_key, a);
        assert_eq!(lines[3].speaker_key, b);
        assert_eq!(lines[5].speaker_key, b);
        assert_eq!(lines[7].speaker_key, b);
    }

    #[test]
    fn a_named_island_is_kept() {
        let mut t = SpeakerTable::new();
        let a = t.key_for_cluster("speaker_00");
        let jon = t.key_for_ax_name("Jon Doe");
        let mut lines = vec![
            d(0, 0, 9_000, &a),
            ax(1, 9_500, 1_200, &jon),
            d(2, 11_000, 8_000, &a),
        ];
        assert_eq!(
            smooth_islands(&mut lines, &t, &PostPassOptions::default()),
            0
        );
        assert_eq!(
            absorb_tiny_speakers(&mut lines, &t, &PostPassOptions::default()),
            0
        );
        assert_eq!(lines[1].speaker_key, jon, "Teams said Jon spoke");
    }

    #[test]
    fn tiny_unnamed_speakers_join_their_nearest_neighbour() {
        let mut t = SpeakerTable::new();
        let priya = t.key_for_ax_name("Priya Natarajan");
        let jon = t.key_for_ax_name("Jon Doe");
        let p1 = t.key_for_cluster("speaker_05");
        let p2 = t.key_for_cluster("speaker_09");
        let real = t.key_for_cluster("speaker_02");
        let mut lines = vec![
            ax(0, 0, 120_000, &priya),
            d(1, 121_000, 3_000, &p1), // 1 s after Priya, 6 s before Jon
            ax(2, 130_000, 100_000, &jon),
            d(3, 231_000, 60_000, &real), // an unnamed person who really spoke for a minute
            d(4, 300_000, 2_000, &p2),    // 9 s after `real`, 0.5 s before Jon
            ax(5, 302_500, 90_000, &jon),
        ];
        let n = absorb_tiny_speakers(&mut lines, &t, &PostPassOptions::default());
        assert_eq!(n, 2);
        assert_eq!(lines[1].speaker_key, priya);
        assert_eq!(lines[1].speaker_source, SpeakerSource::Ax);
        assert_eq!(lines[4].speaker_key, jon);
        assert_eq!(lines[3].speaker_key, real, "a minute of speech is a person");
        prune_unused_speakers(&lines, &mut t);
        refresh_display_names(&mut lines, &t);
        assert_eq!(
            remote_names(&lines, &t),
            ["Jon Doe", "Priya Natarajan", "Speaker 1"]
        );
    }

    #[test]
    fn two_adjacent_tiny_speakers_survive_as_one_when_alone() {
        // No one else spoke: nothing to fold into but each other, and a quarter of the speech is never tiny.
        let mut t = SpeakerTable::new();
        let a = t.key_for_cluster("speaker_00");
        let b = t.key_for_cluster("speaker_01");
        let mut lines = vec![d(0, 0, 3_000, &a), d(1, 4_000, 4_000, &b)];
        assert_eq!(
            absorb_tiny_speakers(&mut lines, &t, &PostPassOptions::default()),
            0
        );
        // A lone speaker is never folded.
        let mut one = vec![d(0, 0, 1_000, &a)];
        assert_eq!(
            absorb_tiny_speakers(&mut one, &t, &PostPassOptions::default()),
            0
        );
    }

    #[test]
    fn tiny_limit_scales_with_the_meeting_and_stops_at_the_ceiling() {
        let mut t = SpeakerTable::new();
        let main = t.key_for_cluster("speaker_00");
        let small = t.key_for_cluster("speaker_01");
        let opts = PostPassOptions::default();
        // 15 minutes of remote speech: limit 13.5 s. 12 s is tiny, 14 s is not.
        for (ms, folded) in [(12_000, 1), (14_000, 0)] {
            let mut lines = vec![
                d(0, 0, 450_000, &main),
                d(1, 451_000, ms, &small),
                d(2, 470_000, 450_000 - ms, &main),
            ];
            assert_eq!(absorb_tiny_speakers(&mut lines, &t, &opts), folded, "{ms}");
        }
        // Two hours: the limit stays 20 s.
        let mut lines = vec![d(0, 0, 7_200_000, &main), d(1, 7_201_000, 21_000, &small)];
        assert_eq!(absorb_tiny_speakers(&mut lines, &t, &opts), 0);
    }

    #[test]
    fn roster_caps_unnamed_speakers_only_when_names_cover_the_call() {
        let mut t = SpeakerTable::new();
        let priya = t.key_for_ax_name("Priya Natarajan");
        let jon = t.key_for_ax_name("Jon Doe");
        let x = t.key_for_cluster("speaker_03");
        let y = t.key_for_cluster("speaker_04");
        let roster = vec!["Priya Natarajan".to_owned(), "Jon Doe".to_owned()];
        let opts = PostPassOptions::default();
        let build = |named_ms: u64| {
            vec![
                ax(0, 0, named_ms, &priya),
                d(1, named_ms + 1_000, 40_000, &x),
                ax(2, named_ms + 42_000, named_ms, &jon),
                d(3, 2 * named_ms + 50_000, 30_000, &y),
            ]
        };
        // 200 s named of 270 s: Teams was naming people, so two roster people means two remote speakers.
        let mut lines = build(100_000);
        assert_eq!(roster_remote_cap(&roster, &lines, &t, &opts), Some(2));
        assert_eq!(cap_to_roster(&mut lines, &t, 2), 2);
        assert_eq!(lines[1].speaker_key, priya);
        assert_eq!(lines[3].speaker_key, jon);
        // 40 s named of 110 s: names were mostly missing, the roster is not a limit.
        let lines = build(20_000);
        assert_eq!(roster_remote_cap(&roster, &lines, &t, &opts), None);
        // One roster person is the sole-named rule's business.
        let lines = build(100_000);
        assert_eq!(roster_remote_cap(&roster[..1], &lines, &t, &opts), None);
        // Interface labels on the roster do not raise the limit.
        let mut padded = roster.clone();
        padded.push("Shared content view".into());
        assert_eq!(roster_remote_cap(&padded, &lines, &t, &opts), Some(2));
    }

    #[test]
    fn cap_never_folds_named_speakers() {
        let mut t = SpeakerTable::new();
        let a = t.key_for_ax_name("A");
        let b = t.key_for_ax_name("B");
        let c = t.key_for_ax_name("C");
        let mut lines = vec![
            ax(0, 0, 10_000, &a),
            ax(1, 11_000, 10_000, &b),
            ax(2, 22_000, 10_000, &c),
        ];
        assert_eq!(cap_to_roster(&mut lines, &t, 2), 0);
        assert_eq!(remote_totals(&lines).len(), 3);
    }

    fn cl(s: u64, e: u64, sp: &str) -> Cluster {
        Cluster {
            start_ms: s,
            end_ms: e,
            speaker: sp.into(),
        }
    }

    /// A synthetic three-person Teams call as the pipeline sees it after recording: two remote people, each split
    /// by clustering into a main cluster and fragments, names from Teams on about two thirds of the lines, a
    /// stretch labelled "Shared content view" and two phantom clusters of a second or two.
    #[test]
    fn synthetic_three_person_call_ends_with_two_remote_speakers() {
        let mut t = SpeakerTable::new();
        let priya = t.key_for_ax_name("Priya Natarajan");
        let jon = t.key_for_ax_name("Jon Doe");
        let stage = t.key_for_ax_name("Shared content view");
        let run1 = t.allocate(SpeakerSource::Diarization, None);
        let run2 = t.allocate(SpeakerSource::Diarization, None);
        let mut roster = vec![
            "Priya Natarajan".to_owned(),
            "Jon Doe".to_owned(),
            "Shared content view".to_owned(),
        ];

        // Truth: Priya speaks in even 20 s turns, Jon in odd ones, for 10 minutes (30 turns of 18 s).
        let mut lines = Vec::new();
        let mut clusters = Vec::new();
        for turn in 0..30u32 {
            let start = u64::from(turn) * 20_000;
            let is_priya = turn % 2 == 0;
            // What the live resolver wrote: names on two of three turns, the stage label on turns 12..15,
            // provisional unnamed runs elsewhere.
            let (key, ss) = if (12..15).contains(&turn) {
                (&stage, SpeakerSource::Ax)
            } else if turn % 3 == 2 {
                (
                    if turn < 15 { &run1 } else { &run2 },
                    SpeakerSource::Diarization,
                )
            } else if is_priya {
                (&priya, SpeakerSource::Ax)
            } else {
                (&jon, SpeakerSource::Ax)
            };
            lines.push(line(turn, start, 18_000, key, ss));
            // What clustering produced: each voice is two big clusters (alternating by half of the call) ...
            let voice = match (is_priya, turn < 15) {
                (true, true) => "speaker_00",
                (true, false) => "speaker_03",
                (false, true) => "speaker_01",
                (false, false) => "speaker_04",
            };
            clusters.push(cl(start, start + 18_000, voice));
        }
        // ... plus two phantom fragments with their own short lines.
        lines.push(d(100, 138_200, 1_200, &run1));
        clusters.push(cl(138_200, 139_400, "speaker_07"));
        lines.push(d(101, 418_300, 1_400, &run2));
        clusters.push(cl(418_300, 419_700, "speaker_09"));

        let removed = strip_non_person_speakers(&mut lines, &mut t, &mut roster);
        assert_eq!(removed, ["Shared content view"]);
        let merged = merge_clusters(&lines, &clusters, &mut t, &MergeOptions::default());
        let mut lines = merged.lines;
        reconcile_ax_names(&mut lines, &mut t);
        assert_eq!(attribute_to_sole_named_speaker(&mut lines, &mut t), None);
        let report = run(&mut lines, &mut t, &roster, &PostPassOptions::default());
        prune_unused_speakers(&lines, &mut t);
        refresh_display_names(&mut lines, &t);

        assert_eq!(remote_names(&lines, &t), ["Jon Doe", "Priya Natarajan"]);
        assert_eq!(report.absorbed + report.capped + report.islands, 2);
        for l in lines.iter().filter(|l| l.id.seq() < 100) {
            let want = if l.id.seq() % 2 == 0 { &priya } else { &jon };
            assert_eq!(&l.speaker_key, want, "turn {}", l.id.seq());
        }
        assert_eq!(t.records().len(), 3, "Me, Priya, Jon");
    }

    /// Dry run of the whole post-pass on a real meeting folder (reads only, no clusters: it shows what the tidy
    /// path would do to the transcript as saved): `MT_REAL_MEETING=<dir> cargo test -p mt-transcribe --lib
    /// postpass_dry_run -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs MT_REAL_MEETING=<meeting dir>"]
    fn postpass_dry_run() {
        use mt_core::store::meeting_json::MeetingJson;
        let dir = std::env::var("MT_REAL_MEETING").expect("MT_REAL_MEETING");
        let dir = camino::Utf8Path::new(&dir);
        let (mut lines, _) = mt_core::store::transcript::read_transcript(dir).expect("transcript");
        let mut meeting: MeetingJson =
            serde_json::from_slice(&std::fs::read(dir.join("meeting.json")).expect("meeting.json"))
                .expect("json");
        let mut t = SpeakerTable::from_json(&meeting);
        let show = |lines: &[TranscriptLine], t: &SpeakerTable| {
            let mut v: Vec<(String, u64)> = remote_totals(lines)
                .iter()
                .map(|(k, ms)| (t.display_name(k), ms / 1000))
                .collect();
            v.sort_by_key(|x| std::cmp::Reverse(x.1));
            v
        };
        println!("before: {:?}", show(&lines, &t));
        let removed = strip_non_person_speakers(&mut lines, &mut t, &mut meeting.roster);
        let sole = attribute_to_sole_named_speaker(&mut lines, &mut t);
        let mut report = run(
            &mut lines,
            &mut t,
            &meeting.roster,
            &PostPassOptions::default(),
        );
        report.removed_labels = removed;
        prune_unused_speakers(&lines, &mut t);
        refresh_display_names(&mut lines, &t);
        println!("after:  {:?}", show(&lines, &t));
        println!(
            "roster {:?}; sole named {sole:?}; {report:?}",
            meeting.roster
        );
    }

    #[test]
    fn report_note_reads_as_a_sentence() {
        assert_eq!(PostPassReport::default().note(), None);
        let r = PostPassReport {
            removed_labels: vec!["Shared content view".into()],
            islands: 1,
            absorbed: 2,
            capped: 1,
        };
        assert_eq!(
            r.note().as_deref(),
            Some(
                "speaker cleanup: ignored Shared content view as a speaker; merged 3 briefly heard unnamed voices \
                 into the speakers around them; 1 short line joined the surrounding speaker"
            )
        );
    }
}
