//! Tidying of speaker labels after a meeting: the rules that turn "who Teams marked as talking, when it did" plus
//! voice clusters into a short, believable speaker list. Pure functions.
//!
//! Written from the transcripts of 73 real meetings (2026-11-02 to 2026-12-03). What went wrong in them:
//!
//! - a label of the meeting window ("Shared content view") was taken for a person and credited with up to 596 lines;
//! - every stretch of speech Teams did not mark became its own "Speaker N", so a call listed five or six speakers
//!   with one line each;
//! - when Teams marked a single person in a five-person call, everything was given to that person.
//!
//! Order matters and [`tidy_attribution`] fixes it: non-people are removed first (their lines become unnamed), then
//! the one-remote-person rule, then short unnamed stretches between two lines of the same person are given to that
//! person, and what is still unnamed and tiny is pooled into one record.

use std::collections::{HashMap, HashSet};

use mt_core::ids::SpeakerKey;
use mt_core::ipc::{Source, SpeakerSource};
use mt_core::store::speakers::{
    SpeakerStats, SpeakerTable, clean_person_name, is_non_person_name, normalise_name,
};
use mt_core::store::transcript::TranscriptLine;

/// An unnamed speaker with less speech than this (ms) and at most [`WEAK_MAX_LINES`] lines is "weak": too little to
/// be treated as a participant of their own.
pub const WEAK_MAX_MS: u64 = 15_000;
/// See [`WEAK_MAX_MS`].
pub const WEAK_MAX_LINES: u32 = 2;
/// Longest silence (ms) between an unnamed stretch and the named lines on either side for the stretch to be theirs.
pub const GAP_FILL_MAX_GAP_MS: u64 = 20_000;
/// Longest unnamed stretch (ms of speech) that is filled from its neighbours.
pub const GAP_FILL_MAX_RUN_MS: u64 = 30_000;
/// With voice clusters and two or more people on the roster, an unnamed voice with at least this much speech (ms)
/// is someone else and is not given to the only named person.
pub const OTHER_VOICE_MIN_MS: u64 = 30_000;
/// ... and at least this share of all remote speech.
pub const OTHER_VOICE_MIN_SHARE: f64 = 0.10;

/// What [`tidy_attribution`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TidyReport {
    /// Lines that carried a non-person label.
    pub non_person_lines: usize,
    /// Non-person labels removed (display spelling).
    pub non_person_names: Vec<String>,
    /// The person every remaining remote line was given to, if the one-remote-person rule applied.
    pub sole: Option<String>,
    /// Unnamed lines given to the person speaking on both sides of them.
    pub gap_filled: usize,
    /// Unnamed speaker records folded into one.
    pub pooled: usize,
    /// Speaker records removed because nothing uses them.
    pub pruned: usize,
}

impl TidyReport {
    /// Whether any transcript line changed.
    pub fn changed_lines(&self) -> bool {
        self.non_person_lines > 0 || self.sole.is_some() || self.gap_filled > 0 || self.pooled > 0
    }
}

/// A record whose identity is evidence (a name from the meeting app or from the user), not a number.
fn is_named(speakers: &SpeakerTable, key: &SpeakerKey) -> bool {
    !key.is_me()
        && speakers
            .get(key)
            .is_some_and(|r| matches!(r.source, SpeakerSource::Ax | SpeakerSource::User))
}

fn is_unnamed(speakers: &SpeakerTable, key: &SpeakerKey) -> bool {
    !key.is_me() && !is_named(speakers, key)
}

fn set_speaker(line: &mut TranscriptLine, key: &SpeakerKey, speakers: &SpeakerTable) {
    line.speaker_key = key.clone();
    line.speaker_source = speakers
        .get(key)
        .map_or(SpeakerSource::Diarization, |r| r.source);
    line.speaker = Some(speakers.display_name(key));
}

/// People on the roster: window labels and the user's own entry are not counted.
pub fn roster_people(roster: &[String], me_names: &[&str]) -> Vec<String> {
    let me: HashSet<String> = me_names.iter().map(|n| normalise_name(n)).collect();
    let mut seen = HashSet::new();
    roster
        .iter()
        .map(|n| clean_person_name(n))
        .filter(|n| !is_non_person_name(n))
        .filter(|n| !me.contains(&normalise_name(n)))
        .filter(|n| seen.insert(normalise_name(n)))
        .collect()
}

/// Takes the name away from records that are a window label, not a person. Their lines move to one unnamed record
/// so the later rules can place them. Returns `(lines moved, labels removed)`.
pub fn drop_non_person_speakers(
    lines: &mut [TranscriptLine],
    speakers: &mut SpeakerTable,
) -> (usize, Vec<String>) {
    let bad: Vec<(SpeakerKey, String)> = speakers
        .records()
        .iter()
        .filter(|r| !r.key.is_me() && r.source != SpeakerSource::User)
        .filter_map(|r| {
            let label = r.ax_name.as_deref().or(r.name.as_deref())?;
            is_non_person_name(label).then(|| (r.key.clone(), label.to_owned()))
        })
        .collect();
    if bad.is_empty() {
        return (0, Vec::new());
    }
    let bad_keys: HashSet<&SpeakerKey> = bad.iter().map(|(k, _)| k).collect();
    let mut moved = 0;
    let mut target: Option<SpeakerKey> = None;
    for line in lines.iter_mut() {
        if !bad_keys.contains(&line.speaker_key) {
            continue;
        }
        let key = target
            .get_or_insert_with(|| speakers.allocate(SpeakerSource::Diarization, None))
            .clone();
        set_speaker(line, &key, speakers);
        moved += 1;
    }
    let stats = SpeakerStats::from_lines(lines);
    for (key, _) in &bad {
        speakers.remove_unused(key, &stats);
    }
    // Numbering of unnamed records depends on the whole table.
    for l in lines.iter_mut() {
        if is_unnamed(speakers, &l.speaker_key) && l.source == Source::System {
            l.speaker = Some(speakers.display_name(&l.speaker_key));
        }
    }
    (moved, bad.into_iter().map(|(_, n)| n).collect())
}

/// The one-remote-person rule. Every remote line without a name of its own goes to one person when
///
/// - the meeting app named exactly one remote speaker in the whole meeting, or
/// - it named nobody and the roster holds exactly one other person (a one-to-one call).
///
/// It is an inference. It is held back where it is most likely wrong: when voice clusters exist, the roster shows
/// two or more other people, and an unnamed voice has a real share of the speech ([`OTHER_VOICE_MIN_MS`],
/// [`OTHER_VOICE_MIN_SHARE`]), that voice stays a speaker of its own. With one other person on the roster the call
/// is one-to-one and everything remote is theirs, however the voice was split. Lines the user renamed are never
/// touched. Returns the person's name when a line changed.
pub fn attribute_to_sole_speaker(
    lines: &mut [TranscriptLine],
    speakers: &mut SpeakerTable,
    roster: &[String],
    clusters_ran: bool,
) -> Option<String> {
    let people = roster_people(roster, &[]);
    let named: Vec<SpeakerKey> = speakers
        .records()
        .iter()
        .filter(|r| r.source == SpeakerSource::Ax && !r.key.is_me())
        .map(|r| r.key.clone())
        .collect();
    let has_system = lines.iter().any(|l| l.source == Source::System);
    let sole = match named.as_slice() {
        [one] => one.clone(),
        [] if people.len() == 1 && has_system => {
            // A user-named record with that name is the same person; do not make a second one.
            speakers.key_for_ax_name(&people[0])
        }
        _ => return None,
    };
    let user_keys: HashSet<SpeakerKey> = speakers
        .records()
        .iter()
        .filter(|r| r.source == SpeakerSource::User)
        .map(|r| r.key.clone())
        .collect();

    // Voices that are somebody else.
    let mut other: HashSet<SpeakerKey> = HashSet::new();
    if clusters_ran && people.len() >= 2 {
        let mut per_key: HashMap<SpeakerKey, u64> = HashMap::new();
        let mut total = 0u64;
        for l in lines.iter().filter(|l| l.source == Source::System) {
            total += l.duration_ms;
            *per_key.entry(l.speaker_key.clone()).or_default() += l.duration_ms;
        }
        for (key, ms) in per_key {
            if key != sole
                && is_unnamed(speakers, &key)
                && ms >= OTHER_VOICE_MIN_MS
                && ms as f64 >= total as f64 * OTHER_VOICE_MIN_SHARE
            {
                other.insert(key);
            }
        }
    }

    let mut changed = false;
    for l in lines.iter_mut() {
        if l.source != Source::System
            || l.speaker_key == sole
            || l.speaker_source == SpeakerSource::User
            || user_keys.contains(&l.speaker_key)
            || other.contains(&l.speaker_key)
        {
            continue;
        }
        set_speaker(l, &sole, speakers);
        l.speaker_source = SpeakerSource::Ax;
        changed = true;
    }
    if !changed {
        // A record made from the roster that labels nothing must not linger.
        let stats = SpeakerStats::from_lines(lines);
        speakers.remove_unused(&sole, &stats);
        return None;
    }
    Some(speakers.display_name(&sole))
}

/// Gives a short unnamed stretch to the person who speaks on both sides of it.
///
/// Teams' speaking mark drops out in pauses, so in the middle of one person's turn a sentence or two arrives with
/// no name. A stretch is filled when the remote lines before and after it carry the same name, each within
/// [`GAP_FILL_MAX_GAP_MS`], and the stretch is at most [`GAP_FILL_MAX_RUN_MS`] of speech. When voice clusters
/// exist only weak unnamed speakers are filled: a clustered voice with real speech is a person, also between two
/// lines of somebody else. Returns the number of lines changed.
pub fn fill_gaps(
    lines: &mut [TranscriptLine],
    speakers: &SpeakerTable,
    clusters_ran: bool,
) -> usize {
    let stats = SpeakerStats::from_lines(lines);
    let weak = |key: &SpeakerKey| {
        stats
            .0
            .get(key)
            .is_none_or(|(n, ms)| *n <= WEAK_MAX_LINES && *ms < WEAK_MAX_MS)
    };
    // Remote lines in time order.
    let mut order: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i].source == Source::System)
        .collect();
    order.sort_by_key(|&i| (lines[i].offset_ms, i));
    let fillable = |l: &TranscriptLine| {
        l.speaker_source != SpeakerSource::User
            && is_unnamed(speakers, &l.speaker_key)
            && (!clusters_ran || weak(&l.speaker_key))
    };

    let mut filled = 0;
    let mut p = 0;
    while p < order.len() {
        if !fillable(&lines[order[p]]) {
            p += 1;
            continue;
        }
        let start = p;
        let mut end = p;
        while end + 1 < order.len() && fillable(&lines[order[end + 1]]) {
            end += 1;
        }
        p = end + 1;
        if start == 0 || end + 1 >= order.len() {
            continue;
        }
        let (before, after) = (&lines[order[start - 1]], &lines[order[end + 1]]);
        let run_ms: u64 = order[start..=end]
            .iter()
            .map(|&i| lines[i].duration_ms)
            .sum();
        let gap_before = lines[order[start]]
            .offset_ms
            .saturating_sub(before.end_ms());
        let gap_after = after.offset_ms.saturating_sub(lines[order[end]].end_ms());
        if before.speaker_key != after.speaker_key
            || !is_named(speakers, &before.speaker_key)
            || run_ms > GAP_FILL_MAX_RUN_MS
            || gap_before > GAP_FILL_MAX_GAP_MS
            || gap_after > GAP_FILL_MAX_GAP_MS
        {
            continue;
        }
        let key = before.speaker_key.clone();
        for &i in &order[start..=end] {
            set_speaker(&mut lines[i], &key, speakers);
            filled += 1;
        }
    }
    filled
}

/// Folds unnamed speakers into one record, so leftovers show as a single "Speaker N" and not as a row of one-line
/// speakers. Returns how many records went away.
///
/// With voice clusters only the weak ones are folded: an unnamed voice with real speech is a person and keeps its
/// record. Without clusters every unnamed record is folded, because then a numbered speaker is not a voice at
/// all, only a stretch of speech Teams did not mark, cut wherever two minutes passed; showing those as different
/// people claimed something nobody measured (a 25-minute call listed 28 of them).
pub fn pool_unnamed(
    lines: &mut [TranscriptLine],
    speakers: &mut SpeakerTable,
    clusters_ran: bool,
) -> usize {
    let stats = SpeakerStats::from_lines(lines);
    let user_lines: HashSet<SpeakerKey> = lines
        .iter()
        .filter(|l| l.speaker_source == SpeakerSource::User)
        .map(|l| l.speaker_key.clone())
        .collect();
    let weak: Vec<SpeakerKey> = speakers
        .records()
        .iter()
        .filter(|r| is_unnamed(speakers, &r.key) && !user_lines.contains(&r.key))
        .filter(|r| {
            stats.0.get(&r.key).is_some_and(|(n, ms)| {
                *n > 0 && (!clusters_ran || (*n <= WEAK_MAX_LINES && *ms < WEAK_MAX_MS))
            })
        })
        .map(|r| r.key.clone())
        .collect();
    if weak.len() < 2 {
        return 0;
    }
    let keep = weak[0].clone();
    let fold: HashSet<&SpeakerKey> = weak[1..].iter().collect();
    for line in lines.iter_mut() {
        if fold.contains(&line.speaker_key) {
            set_speaker(line, &keep, speakers);
        }
    }
    if let Some(r) = speakers.get_mut(&keep) {
        // The pooled record is several voices; it must not claim one cluster.
        r.cluster = None;
    }
    let stats = SpeakerStats::from_lines(lines);
    weak[1..]
        .iter()
        .filter(|k| speakers.remove_unused(k, &stats))
        .count()
}

/// Strips presence words from names the meeting app supplied ("Nesa Kumar In a call"). Names the user typed stay.
fn clean_speaker_names(speakers: &mut SpeakerTable) {
    let keys: Vec<SpeakerKey> = speakers
        .records()
        .iter()
        .filter(|r| r.source == SpeakerSource::Ax && !r.key.is_me())
        .map(|r| r.key.clone())
        .collect();
    for key in keys {
        if let Some(r) = speakers.get_mut(&key) {
            if let Some(n) = r.name.as_deref() {
                r.name = Some(clean_person_name(n));
            }
            if let Some(n) = r.ax_name.as_deref() {
                r.ax_name = Some(clean_person_name(n));
            }
        }
    }
}

/// All of the above in the order that works, then removal of records nothing uses and a refresh of the display
/// names (numbering depends on the whole table). `clusters_ran` says whether voice clusters were applied to
/// `lines` before the call.
pub fn tidy_attribution(
    lines: &mut [TranscriptLine],
    speakers: &mut SpeakerTable,
    roster: &[String],
    clusters_ran: bool,
) -> TidyReport {
    clean_speaker_names(speakers);
    let (non_person_lines, non_person_names) = drop_non_person_speakers(lines, speakers);
    let sole = attribute_to_sole_speaker(lines, speakers, roster, clusters_ran);
    let gap_filled = fill_gaps(lines, speakers, clusters_ran);
    let pooled = pool_unnamed(lines, speakers, clusters_ran);
    let pruned = crate::merge::prune_unused_speakers(lines, speakers);
    for l in lines.iter_mut() {
        if l.source == Source::Mic {
            continue;
        }
        let name = speakers.display_name(&l.speaker_key);
        if l.speaker.as_deref() != Some(name.as_str()) {
            l.speaker = Some(name);
        }
    }
    TidyReport {
        non_person_lines,
        non_person_names,
        sole,
        gap_filled,
        pooled,
        pruned,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mt_core::ids::SegmentId;

    fn sys(seq: u32, off: u64, dur: u64, key: &SpeakerKey, t: &SpeakerTable) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(Source::System, seq),
            offset_ms: off,
            duration_ms: dur,
            source: Source::System,
            speaker_key: key.clone(),
            speaker: Some(t.display_name(key)),
            speaker_source: t.get(key).map_or(SpeakerSource::Diarization, |r| r.source),
            text: format!("line {seq}"),
            words: vec![],
            engine: "test".into(),
            truncated: false,
            asr_text: None,
        }
    }

    fn names(lines: &[TranscriptLine]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.speaker.clone().unwrap_or_default())
            .collect()
    }

    fn roster(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn window_labels_are_not_people() {
        assert!(is_non_person_name("Shared content view"));
        assert!(is_non_person_name("  shared   CONTENT view "));
        assert!(is_non_person_name(""));
        assert!(!is_non_person_name("Jason Huang"));
        assert_eq!(
            roster_people(
                &roster(&[
                    "Shared content view",
                    "Jason Huang",
                    "jason  huang",
                    "Mihir Shilpi"
                ]),
                &["Mihir Shilpi"]
            ),
            ["Jason Huang"]
        );
    }

    /// 2026-12-03 16:46, "ARR reconciliation": one other person, all 98 remote lines under "Shared content view".
    #[test]
    fn shared_content_view_in_a_one_to_one_call_becomes_the_other_person() {
        let mut t = SpeakerTable::new();
        let scv = t.key_for_ax_name("Shared content view");
        let mut lines: Vec<_> = (0..5)
            .map(|i| sys(i, u64::from(i) * 10_000, 8_000, &scv, &t))
            .collect();
        let r = tidy_attribution(
            &mut lines,
            &mut t,
            &roster(&["Shared content view", "Anthony Ward"]),
            false,
        );
        assert_eq!(r.non_person_lines, 5);
        assert_eq!(r.sole.as_deref(), Some("Anthony Ward"));
        assert!(names(&lines).iter().all(|n| n == "Anthony Ward"));
        assert_eq!(
            t.records().len(),
            2,
            "me and Anthony Ward are left: {:?}",
            t.records()
        );
        assert!(lines.iter().all(|l| l.speaker_source == SpeakerSource::Ax));
    }

    /// 2026-12-03 15:59: "Shared content view" 86 lines next to named people. Its lines lose the label; those
    /// between two lines of one person go to that person, the rest become one unnamed speaker.
    #[test]
    fn shared_content_view_among_named_people_is_filled_or_left_unnamed() {
        let mut t = SpeakerTable::new();
        let scv = t.key_for_ax_name("Shared content view");
        let isa = t.key_for_ax_name("Isabella Xiong");
        let jan = t.key_for_ax_name("Janet Jozwik");
        let mut lines = vec![
            sys(0, 0, 5_000, &isa, &t),
            sys(1, 6_000, 5_000, &scv, &t),
            sys(2, 12_000, 5_000, &isa, &t),
            sys(3, 18_000, 5_000, &scv, &t),
            sys(4, 24_000, 5_000, &jan, &t),
        ];
        let r = tidy_attribution(
            &mut lines,
            &mut t,
            &roster(&["Isabella Xiong", "Janet Jozwik", "Shared content view"]),
            false,
        );
        assert_eq!(r.non_person_lines, 2);
        assert_eq!(r.sole, None);
        assert_eq!(r.gap_filled, 1);
        assert_eq!(
            names(&lines),
            [
                "Isabella Xiong",
                "Isabella Xiong",
                "Isabella Xiong",
                "Speaker 1",
                "Janet Jozwik"
            ]
        );
    }

    /// 2026-12-02 15:02: four named people and "Speaker 1" to "Speaker 5" with one line each.
    #[test]
    fn one_line_speakers_are_pooled_into_one() {
        let mut t = SpeakerTable::new();
        let yana = t.key_for_ax_name("Yana Davis");
        let jason = t.key_for_ax_name("Jason Huang");
        let mut lines = vec![sys(0, 0, 5_000, &yana, &t)];
        let mut seq = 1;
        for i in 0..4u64 {
            let k = t.allocate(SpeakerSource::Diarization, None);
            lines.push(sys(seq, 100_000 + i * 200_000, 4_000, &k, &t));
            seq += 1;
            lines.push(sys(
                seq,
                110_000 + i * 200_000,
                5_000,
                if i % 2 == 0 { &jason } else { &yana },
                &t,
            ));
            seq += 1;
        }
        let r = tidy_attribution(
            &mut lines,
            &mut t,
            &roster(&["Yana Davis", "Jason Huang", "Rajesh Kumar"]),
            true,
        );
        assert_eq!(r.sole, None);
        assert_eq!(r.pooled, 3);
        let mut distinct: Vec<String> = names(&lines);
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct, ["Jason Huang", "Speaker 1", "Yana Davis"]);
        assert_eq!(t.records().len(), 4, "me, two named, one pooled");
    }

    #[test]
    fn a_gap_is_not_filled_across_a_long_silence_or_a_long_stretch() {
        let mut t = SpeakerTable::new();
        let a = t.key_for_ax_name("Ann Lee");
        let b = t.key_for_ax_name("Bo Chen");
        let u1 = t.allocate(SpeakerSource::Diarization, None);
        let u2 = t.allocate(SpeakerSource::Diarization, None);
        let u3 = t.allocate(SpeakerSource::Diarization, None);
        let mut lines = vec![
            sys(0, 0, 5_000, &a, &t),
            // 40 s of unnamed speech between two lines of Ann: too long to assume.
            sys(1, 6_000, 20_000, &u1, &t),
            sys(2, 27_000, 20_000, &u1, &t),
            sys(3, 48_000, 5_000, &a, &t),
            // Short, but the next named line is a minute away.
            sys(4, 54_000, 4_000, &u2, &t),
            sys(5, 120_000, 5_000, &a, &t),
            // Between two different people.
            sys(6, 126_000, 4_000, &u3, &t),
            sys(7, 131_000, 5_000, &b, &t),
        ];
        assert_eq!(fill_gaps(&mut lines, &t, false), 0);
    }

    #[test]
    fn with_clusters_a_real_voice_between_two_lines_of_one_person_stays() {
        let mut t = SpeakerTable::new();
        let a = t.key_for_ax_name("Ann Lee");
        let b = t.key_for_ax_name("Bo Chen");
        let voice = t.key_for_cluster("speaker_03");
        let scrap = t.key_for_cluster("speaker_07");
        let mut lines = vec![
            sys(0, 0, 5_000, &a, &t),
            sys(1, 6_000, 6_000, &voice, &t),
            sys(2, 13_000, 5_000, &a, &t),
            sys(3, 19_000, 2_000, &scrap, &t),
            sys(4, 22_000, 5_000, &a, &t),
            sys(5, 60_000, 9_000, &voice, &t),
            sys(6, 70_000, 9_000, &voice, &t),
            sys(7, 80_000, 5_000, &b, &t),
        ];
        assert_eq!(fill_gaps(&mut lines, &t, true), 1);
        assert_eq!(
            lines[1].speaker_key, voice,
            "24 s over three lines: a person"
        );
        assert_eq!(lines[3].speaker_key, a, "a 2 s scrap inside Ann's turn");
        // Without clusters the numbered keys are only stretches of unmarked speech, so both are filled.
        let mut again = vec![
            sys(0, 0, 5_000, &a, &t),
            sys(1, 6_000, 6_000, &voice, &t),
            sys(2, 13_000, 5_000, &a, &t),
        ];
        assert_eq!(fill_gaps(&mut again, &t, false), 1);
    }

    /// 2026-11-18 15:59: five people on the roster, Teams marked one, all 67 remote lines went to that one.
    #[test]
    fn one_named_person_does_not_swallow_another_clustered_voice_in_a_group_call() {
        let mut t = SpeakerTable::new();
        let jason = t.key_for_ax_name("Jason Huang");
        let other = t.key_for_cluster("speaker_02");
        let scrap = t.key_for_cluster("speaker_05");
        let mut lines = vec![
            sys(0, 0, 60_000, &jason, &t),
            sys(1, 61_000, 20_000, &other, &t),
            sys(2, 82_000, 20_000, &other, &t),
            sys(3, 103_000, 3_000, &scrap, &t),
            sys(4, 107_000, 60_000, &jason, &t),
        ];
        let group = roster(&["Jason Huang", "Tom Griffiths", "Janet Jozwik"]);
        let mut grouped = lines.clone();
        let mut tg = t.clone();
        let who = attribute_to_sole_speaker(&mut grouped, &mut tg, &group, true);
        assert_eq!(who.as_deref(), Some("Jason Huang"));
        assert_eq!(grouped[1].speaker_key, other);
        assert_eq!(grouped[2].speaker_key, other);
        assert_eq!(
            grouped[3].speaker_key, jason,
            "3 s is not another participant"
        );

        // One other person on the roster: a one-to-one call, the split voice is all theirs.
        let who = attribute_to_sole_speaker(&mut lines, &mut t, &roster(&["Jason Huang"]), true);
        assert_eq!(who.as_deref(), Some("Jason Huang"));
        assert!(lines.iter().all(|l| l.speaker_key == jason));
    }

    #[test]
    fn user_renames_are_never_overridden() {
        let mut t = SpeakerTable::new();
        let jason = t.key_for_ax_name("Jason Huang");
        let u = t.allocate(SpeakerSource::Diarization, None);
        let (lynn, _) = t.rename(&u, "Lynn").expect("rename");
        let mut lines = vec![
            sys(0, 0, 5_000, &jason, &t),
            sys(1, 6_000, 4_000, &lynn, &t),
            sys(2, 11_000, 5_000, &jason, &t),
        ];
        let r = tidy_attribution(&mut lines, &mut t, &roster(&["Jason Huang"]), false);
        assert_eq!(names(&lines), ["Jason Huang", "Lynn", "Jason Huang"]);
        assert!(!r.changed_lines());
    }

    #[test]
    fn nothing_is_invented_without_evidence() {
        let mut t = SpeakerTable::new();
        let u = t.allocate(SpeakerSource::Diarization, None);
        let mut lines = vec![sys(0, 0, 30_000, &u, &t), sys(1, 31_000, 30_000, &u, &t)];
        // Two people on the roster, nobody marked as speaking: stay "Speaker 1".
        let r = tidy_attribution(&mut lines, &mut t, &roster(&["Ann Lee", "Bo Chen"]), false);
        assert_eq!(r, TidyReport::default());
        assert_eq!(names(&lines), ["Speaker 1", "Speaker 1"]);
        assert_eq!(t.records().len(), 2);
    }

    /// Dry run of [`tidy_attribution`] on every meeting folder under a directory (reads only):
    /// `MT_REAL_MEETINGS=<meetings dir> cargo test -p mt-transcribe --lib all_real_meetings_dry_run -- --ignored
    /// --nocapture`. Prints remote speakers and line counts before and after for each meeting that changes.
    #[test]
    #[ignore = "needs MT_REAL_MEETINGS=<dir of meeting folders>"]
    fn all_real_meetings_dry_run() {
        use mt_core::store::meeting_json::MeetingJson;
        fn tally(lines: &[TranscriptLine]) -> Vec<(String, usize)> {
            let mut m: HashMap<String, usize> = HashMap::new();
            for l in lines.iter().filter(|l| l.source == Source::System) {
                *m.entry(l.speaker.clone().unwrap_or_default()).or_default() += 1;
            }
            let mut v: Vec<_> = m.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            v
        }
        let root = std::env::var("MT_REAL_MEETINGS").expect("MT_REAL_MEETINGS");
        let mut dirs: Vec<_> = std::fs::read_dir(&root)
            .expect("dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.join("meeting.json").exists())
            .collect();
        dirs.sort();
        let (mut meetings, mut changed, mut speakers_before, mut speakers_after) = (0, 0, 0, 0);
        for d in dirs {
            let dir = camino::Utf8PathBuf::from_path_buf(d).expect("utf8");
            let Ok((mut lines, _)) = mt_core::store::transcript::read_transcript(&dir) else {
                continue;
            };
            let Ok(bytes) = std::fs::read(dir.join("meeting.json")) else {
                continue;
            };
            let Ok(meeting) = serde_json::from_slice::<MeetingJson>(&bytes) else {
                continue;
            };
            let mut t = SpeakerTable::from_json(&meeting);
            let before = tally(&lines);
            // Meetings that were diarized carry real voice clusters in their numbered speakers.
            let clusters_ran =
                meeting.diarization.status == mt_core::store::meeting_json::DiarizationStatus::Done;
            let report = tidy_attribution(&mut lines, &mut t, &meeting.roster, clusters_ran);
            let after = tally(&lines);
            meetings += 1;
            speakers_before += before.len();
            speakers_after += after.len();
            if before != after {
                changed += 1;
                println!(
                    "{}  roster {}\n   before {before:?}\n   after  {after:?}\n   {report:?}",
                    dir.file_name().unwrap_or_default(),
                    roster_people(&meeting.roster, &[]).len(),
                );
            }
        }
        println!(
            "{meetings} meetings, {changed} change; remote speakers {speakers_before} -> {speakers_after}"
        );
    }
}
