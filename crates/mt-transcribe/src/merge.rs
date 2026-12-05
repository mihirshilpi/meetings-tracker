//! Cluster merge, AX reconciliation and rename suggestions (BACKEND-SPEC 1.3.7). Pure functions.
//!
//! Precedence of speaker evidence (reference speaker-diarization note, DESIGN 3.2): user renames > AX names from the
//! meeting app > diarization clusters; the microphone is always "me".

use std::collections::{BTreeMap, HashMap, HashSet};

use mt_core::ids::SpeakerKey;
use mt_core::ipc::{self, Source, SpeakerSource, SuggestionOrigin};
use mt_core::store::meeting_json::MeetingJson;
use mt_core::store::speakers::{SpeakerStats, SpeakerTable, normalise_name};
use mt_core::store::transcript::TranscriptLine;

use crate::constants::SPEAKER_SUGGESTIONS_MAX;
use crate::diarize::Cluster;

/// How [`merge_clusters`] treats the transcript.
#[derive(Clone, Debug)]
pub struct MergeOptions {
    /// System
    pub diarized_source: Source,
    /// MAX_SPEAKER_COUNT = 8
    pub cap: Option<u32>,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            diarized_source: Source::System,
            cap: Some(crate::constants::MAX_SPEAKER_COUNT),
        }
    }
}

/// Output of [`merge_clusters`].
#[derive(Clone, Debug)]
pub struct MergeResult {
    /// All input lines, in input order, with speakers updated.
    pub lines: Vec<TranscriptLine>,
    /// One entry per line whose `speaker_key` changed (for `meeting://speakers_updated`).
    pub relabels: Vec<ipc::Relabel>,
    /// Distinct clusters that ended up labelling at least one line.
    pub clusters_used: u32,
}

/// For each line with source == diarized_source: pick the cluster with the largest overlap of [offset, offset+duration],
/// else the one nearest the midpoint; map cluster -> SpeakerKey via `speakers.key_for_cluster` unless the line already
/// has speaker_source == ax|user (AX names and user renames win over clusters). Mic lines are forced to `me`. Lines with
/// speaker_source == diarization from an earlier run are re-evaluated (rerun_diarization).
///
/// AX/cluster reconciliation by overlap happens here, because only here are both the clusters and the per-line AX
/// labels known: when one AX name leads a cluster (see [`cluster_is_named`]), the cluster *is* that person and its
/// unlabelled lines take the AX key (the AX record gains the cluster id) instead of a new "Speaker N" record.
/// Several clusters may take the same name; that is how an over-split voice becomes one speaker again.
pub fn merge_clusters(
    lines: &[TranscriptLine],
    clusters: &[Cluster],
    speakers: &mut SpeakerTable,
    opts: &MergeOptions,
) -> MergeResult {
    let clusters = match opts.cap {
        Some(cap) => cap_speaker_clusters(clusters.to_vec(), cap),
        None => clusters.to_vec(),
    };
    let mut out: Vec<TranscriptLine> = lines.to_vec();

    // 1. Best cluster per diarized line.
    let assigned: Vec<Option<&str>> = out
        .iter()
        .map(|l| {
            (l.source == opts.diarized_source)
                .then(|| best_cluster(l, &clusters))
                .flatten()
        })
        .collect();

    // 2. AX share per cluster (lines that keep their label: ax/user).
    let keeps = |l: &TranscriptLine, sp: &SpeakerTable| keeps_label(l, sp);
    let mut total_ms: HashMap<&str, u64> = HashMap::new();
    let mut ax_ms: HashMap<&str, HashMap<SpeakerKey, u64>> = HashMap::new();
    for (l, c) in out.iter().zip(&assigned) {
        let Some(c) = c else { continue };
        *total_ms.entry(c).or_default() += l.duration_ms.max(1);
        if keeps(l, speakers) && l.speaker_source == SpeakerSource::Ax {
            *ax_ms
                .entry(c)
                .or_default()
                .entry(l.speaker_key.clone())
                .or_default() += l.duration_ms.max(1);
        }
    }
    let mut cluster_key: BTreeMap<&str, SpeakerKey> = BTreeMap::new();
    for (c, per_key) in &ax_ms {
        let total = total_ms.get(c).copied().unwrap_or(0).max(1);
        if let Some((key, ms)) = per_key
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.as_str().cmp(a.0.as_str())))
            && cluster_is_named(*ms, per_key.values().sum(), total)
            && speakers.contains(key)
        {
            if let Some(r) = speakers.get_mut(key)
                && r.cluster.is_none()
            {
                r.cluster = Some((*c).to_owned());
            }
            cluster_key.insert(c, key.clone());
        }
    }

    // 3. Relabel.
    let mut relabels = Vec::new();
    let mut used: HashSet<&str> = HashSet::new();
    let mut changed: Vec<usize> = Vec::new();
    for (i, c) in assigned.iter().enumerate() {
        let line = &out[i];
        let (key, source) = if line.source == Source::Mic {
            (SpeakerKey::me(), SpeakerSource::Mic)
        } else if line.source != opts.diarized_source || keeps(line, speakers) {
            if let Some(c) = c
                && keeps(line, speakers)
            {
                used.insert(c);
            }
            continue;
        } else if let Some(c) = c {
            used.insert(c);
            let key = match cluster_key.get(c) {
                Some(k) => k.clone(),
                None => {
                    let k = speakers.key_for_cluster(c);
                    cluster_key.insert(c, k.clone());
                    k
                }
            };
            let source = speakers
                .get(&key)
                .map_or(SpeakerSource::Diarization, |r| r.source);
            (key, source)
        } else {
            continue;
        };
        let line = &mut out[i];
        if line.speaker_key != key || line.speaker_source != source {
            if line.speaker_key != key {
                relabels.push(ipc::Relabel {
                    segment_id: line.id.clone(),
                    speaker_key: key.clone(),
                });
            }
            line.speaker_key = key;
            line.speaker_source = source;
            changed.push(i);
        }
    }
    // Denormalised display names once every record exists (numbering depends on the whole table).
    for i in changed {
        let name = speakers.display_name(&out[i].speaker_key);
        out[i].speaker = Some(name);
    }
    MergeResult {
        lines: out,
        relabels,
        clusters_used: used.len() as u32,
    }
}

/// A line whose label is not re-evaluated: AX/user evidence on the line or on its record.
fn keeps_label(l: &TranscriptLine, speakers: &SpeakerTable) -> bool {
    if l.speaker_key.is_unresolved() {
        return false;
    }
    if matches!(l.speaker_source, SpeakerSource::Ax | SpeakerSource::User) {
        return true;
    }
    speakers
        .get(&l.speaker_key)
        .is_some_and(|r| matches!(r.source, SpeakerSource::Ax | SpeakerSource::User))
}

/// Largest overlap with `[offset, offset+duration]`; else the cluster nearest the line's midpoint.
fn best_cluster<'c>(l: &TranscriptLine, clusters: &'c [Cluster]) -> Option<&'c str> {
    let (s, e) = (l.offset_ms, l.end_ms().max(l.offset_ms.saturating_add(1)));
    let mut best: Option<(&Cluster, u64)> = None;
    for c in clusters {
        let ov = e.min(c.end_ms).saturating_sub(s.max(c.start_ms));
        if ov > 0 && best.is_none_or(|(_, b)| ov > b) {
            best = Some((c, ov));
        }
    }
    if let Some((c, _)) = best {
        return Some(c.speaker.as_str());
    }
    let mid = s + (e - s) / 2;
    clusters
        .iter()
        .min_by_key(|c| {
            if mid < c.start_ms {
                c.start_ms - mid
            } else {
                mid.saturating_sub(c.end_ms)
            }
        })
        .map(|c| c.speaker.as_str())
}

/// Keep top-`cap` by total duration; relabel the rest to the longest.
///
/// Ties on duration break on the cluster name so the result is deterministic. A `cap` of 0 is treated as 1.
// Revision R3: BACKEND-SPEC 4.1 says overflow clusters fold into "Speaker 8"; 1.3.7 (and this stub) say "the longest".
pub fn cap_speaker_clusters(clusters: Vec<Cluster>, cap: u32) -> Vec<Cluster> {
    let cap = cap.max(1) as usize;
    let mut totals: BTreeMap<String, u64> = BTreeMap::new();
    for c in &clusters {
        *totals.entry(c.speaker.clone()).or_default() += c.duration_ms();
    }
    if totals.len() <= cap {
        return clusters;
    }
    let mut ranked: Vec<(String, u64)> = totals.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let longest = ranked[0].0.clone();
    let keep: HashSet<String> = ranked.into_iter().take(cap).map(|(s, _)| s).collect();
    clusters
        .into_iter()
        .map(|mut c| {
            if !keep.contains(&c.speaker) {
                c.speaker = longest.clone();
            }
            c
        })
        .collect()
}

/// If a cluster's segments were mostly (>= 60% of speech ms) labelled with one AX name during the call, the cluster's
/// record is merged into that name's record (source stays ax). Returns the merges applied as (removed, kept).
///
/// Works on the speaker table after [`merge_clusters`]:
/// 1. **By cluster:** a diarization record whose `cluster` is also claimed by an AX record (merge_clusters attaches
///    the cluster to the AX record when the 60 % rule holds) is merged into that AX record.
/// 2. **By name:** a non-AX record whose name or `ax_name` normalises to an AX record's name or `ax_name` is merged
///    into the AX record.
///
/// Merged lines take the kept key, `speaker_source = ax` and its display name; the removed record is dropped from
/// the table. "me" is never merged.
pub fn reconcile_ax_names(
    lines: &mut [TranscriptLine],
    speakers: &mut SpeakerTable,
) -> Vec<(SpeakerKey, SpeakerKey)> {
    let mut merges: Vec<(SpeakerKey, SpeakerKey)> = Vec::new();
    let ax: Vec<(SpeakerKey, Option<String>, Vec<String>)> = speakers
        .records()
        .iter()
        .filter(|r| r.source == SpeakerSource::Ax && !r.key.is_me())
        .map(|r| {
            let names = [r.name.as_deref(), r.ax_name.as_deref()]
                .into_iter()
                .flatten()
                .map(normalise_name)
                .filter(|n| !n.is_empty())
                .collect();
            (r.key.clone(), r.cluster.clone(), names)
        })
        .collect();
    let others: Vec<(SpeakerKey, Option<String>, Vec<String>)> = speakers
        .records()
        .iter()
        .filter(|r| r.source != SpeakerSource::Ax && !r.key.is_me())
        .map(|r| {
            let names = [r.name.as_deref(), r.ax_name.as_deref()]
                .into_iter()
                .flatten()
                .map(normalise_name)
                .filter(|n| !n.is_empty())
                .collect();
            (r.key.clone(), r.cluster.clone(), names)
        })
        .collect();

    // By cluster first, then by name.
    for (okey, ocluster, _) in &others {
        if let Some(oc) = ocluster
            && let Some((akey, _, _)) = ax
                .iter()
                .find(|(_, ac, _)| ac.as_deref() == Some(oc.as_str()))
        {
            merges.push((okey.clone(), akey.clone()));
        }
    }
    for (okey, _, onames) in &others {
        if merges.iter().any(|(r, _)| r == okey) || onames.is_empty() {
            continue;
        }
        if let Some((akey, _, _)) = ax
            .iter()
            .find(|(_, _, anames)| anames.iter().any(|a| onames.contains(a)))
        {
            merges.push((okey.clone(), akey.clone()));
        }
    }

    for (removed, kept) in &merges {
        let removed_rec = speakers.get(removed).cloned();
        if let (Some(rr), Some(k)) = (removed_rec, speakers.get_mut(kept)) {
            if k.cluster.is_none() {
                k.cluster = rr.cluster;
            }
            if k.ax_name.is_none() {
                k.ax_name = rr.ax_name;
            }
        }
        let name = speakers.display_name(kept);
        for l in lines.iter_mut().filter(|l| &l.speaker_key == removed) {
            l.speaker_key = kept.clone();
            l.speaker_source = SpeakerSource::Ax;
            l.speaker = Some(name.clone());
        }
        let stats = SpeakerStats::from_lines(lines);
        if !speakers.remove_unused(removed, &stats) {
            tracing::warn!(%removed, "merge: reconciled record still in use; kept");
        }
    }
    merges
}

/// Suggestions for the rename popover (UI-SPEC 2.5): unassigned AX roster names from this meeting first ("this_call"),
/// then recent names by frequency ("recent"); at most `SPEAKER_SUGGESTIONS_MAX`.
///
/// "Unassigned" = no speaker record of this meeting carries that name or `ax_name` (case/space-insensitive). Recent
/// names are ordered by meeting count (desc), then alphabetically; names already assigned or already suggested from
/// the roster are skipped. `meetings` is the recent count for that name (0 when unknown).
pub fn suggestions(
    meeting: &MeetingJson,
    speakers: &SpeakerTable,
    recent: &[(String, u32)],
) -> Vec<ipc::Suggestion> {
    let assigned: HashSet<String> = speakers
        .records()
        .iter()
        .flat_map(|r| [r.name.as_deref(), r.ax_name.as_deref()])
        .flatten()
        .map(normalise_name)
        .collect();
    let recent_count: HashMap<String, u32> = recent
        .iter()
        .map(|(n, c)| (normalise_name(n), *c))
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for name in &meeting.roster {
        let n = normalise_name(name);
        if n.is_empty() || assigned.contains(&n) || !seen.insert(n.clone()) {
            continue;
        }
        out.push(ipc::Suggestion {
            name: name.trim().to_owned(),
            origin: SuggestionOrigin::ThisCall,
            meetings: recent_count.get(&n).copied().unwrap_or(0),
        });
    }
    let mut ranked: Vec<&(String, u32)> = recent.iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (name, count) in ranked {
        let n = normalise_name(name);
        if n.is_empty() || assigned.contains(&n) || !seen.insert(n) {
            continue;
        }
        out.push(ipc::Suggestion {
            name: name.trim().to_owned(),
            origin: SuggestionOrigin::Recent,
            meetings: *count,
        });
    }
    out.truncate(SPEAKER_SUGGESTIONS_MAX);
    out
}

/// Share of a cluster's speech that one AX name must cover for the cluster to be that person.
pub const AX_RECONCILE_SHARE: f64 = 0.60;
/// Share of a cluster's *named* speech that one AX name must hold when names cover only part of the cluster.
pub const AX_PURITY_SHARE: f64 = 0.70;
/// Named speech (ms) a cluster needs before [`AX_PURITY_SHARE`] is trusted.
pub const AX_PURITY_MIN_MS: u64 = 3_000;

/// Whether a cluster belongs to the AX name that leads it.
///
/// `top_ms` is the speech on lines carrying the leading name, `named_ms` on lines carrying any AX name, `total_ms`
/// all of the cluster's speech. Either the name covers [`AX_RECONCILE_SHARE`] of the whole cluster, or it holds
/// [`AX_PURITY_SHARE`] of the named part and that is at least [`AX_PURITY_MIN_MS`]. The second rule is what names a
/// cluster when Teams showed names for only part of the call (they appear late, or vanish while the user
/// presents): the unlabelled rest says nothing against the name, only lines carrying a *different* name do.
pub fn cluster_is_named(top_ms: u64, named_ms: u64, total_ms: u64) -> bool {
    let total = total_ms.max(1) as f64;
    let named = named_ms.max(1) as f64;
    top_ms as f64 / total >= AX_RECONCILE_SHARE
        || (top_ms >= AX_PURITY_MIN_MS && top_ms as f64 / named >= AX_PURITY_SHARE)
}

/// Drops speaker records no transcript line uses (never "me"). Returns how many were removed.
///
/// While a meeting is recorded every stretch of unnamed speech gets a provisional record; once clusters and names
/// are applied most of those label nothing. Left in place they were counted as people: a two-person call listed 24
/// speakers (field findings 2026-11-17).
pub fn prune_unused_speakers(lines: &[TranscriptLine], speakers: &mut SpeakerTable) -> usize {
    let stats = SpeakerStats::from_lines(lines);
    let keys: Vec<SpeakerKey> = speakers.records().iter().map(|r| r.key.clone()).collect();
    keys.iter()
        .filter(|k| speakers.remove_unused(k, &stats))
        .count()
}

/// When the meeting app named exactly one remote speaker in the whole meeting, every other system-audio line that
/// carries no name of its own is theirs too. Returns that person's name when anything changed.
///
/// This is what makes a one-to-one call come out as two speakers: voice clustering alone split one remote voice
/// into several "Speaker N". It is an inference, not an observation: someone who spoke only while names were
/// unavailable is attributed to the named person. Lines renamed by the user are left alone, and nothing happens
/// when two or more names were seen (then the clusters decide).
pub fn attribute_to_sole_named_speaker(
    lines: &mut [TranscriptLine],
    speakers: &mut SpeakerTable,
) -> Option<String> {
    let mut named = speakers
        .records()
        .iter()
        .filter(|r| r.source == SpeakerSource::Ax && !r.key.is_me());
    let sole = named.next()?.key.clone();
    if named.next().is_some() {
        return None;
    }
    let user_keys: HashSet<SpeakerKey> = speakers
        .records()
        .iter()
        .filter(|r| r.source == SpeakerSource::User)
        .map(|r| r.key.clone())
        .collect();
    let name = speakers.display_name(&sole);
    let mut changed = false;
    for l in lines.iter_mut().filter(|l| l.source == Source::System) {
        if l.speaker_key == sole
            || l.speaker_source == SpeakerSource::User
            || user_keys.contains(&l.speaker_key)
        {
            continue;
        }
        l.speaker_key = sole.clone();
        l.speaker_source = SpeakerSource::Ax;
        l.speaker = Some(name.clone());
        changed = true;
    }
    changed.then_some(name)
}

/// Mic lines shorter than this many words are never judged echo: "Okay. Yeah." matches anything.
pub const ECHO_MIN_WORDS: usize = 5;
/// Share of a mic line's word pairs that must also occur in nearby system audio for the line to be echo.
pub const ECHO_PAIR_SHARE: f64 = 0.6;
/// How far apart (ms) the two transcriptions of the same speech can land (the engines cut segments differently).
pub const ECHO_WINDOW_MS: u64 = 30_000;

/// Ids of mic lines that are the other side's voice picked up by the microphone (no headphones): the same words
/// are in the system-audio transcript within [`ECHO_WINDOW_MS`]. Such a line shows the remote speaker's sentence a
/// second time under "Me".
///
/// A line is echo when at least [`ECHO_PAIR_SHARE`] of its adjacent word pairs occur in the system text around it.
/// What the user says themselves does not appear in system audio, so their own lines stay; a mic line that mixes
/// both stays too unless the echo dominates it.
pub fn mic_echo_lines(lines: &[TranscriptLine]) -> Vec<mt_core::ids::SegmentId> {
    fn words(text: &str) -> Vec<String> {
        text.split(|c: char| !(c.is_alphanumeric() || c == '\''))
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    }
    let system: Vec<(u64, u64, Vec<String>)> = lines
        .iter()
        .filter(|l| l.source == Source::System)
        .map(|l| (l.offset_ms, l.end_ms(), words(&l.text)))
        .collect();
    let mut out = Vec::new();
    for l in lines.iter().filter(|l| l.source == Source::Mic) {
        let mine = words(&l.text);
        if mine.len() < ECHO_MIN_WORDS {
            continue;
        }
        let (from, to) = (
            l.offset_ms.saturating_sub(ECHO_WINDOW_MS),
            l.end_ms().saturating_add(ECHO_WINDOW_MS),
        );
        let mut theirs: HashSet<(&str, &str)> = HashSet::new();
        for (start, end, w) in &system {
            if *end >= from && *start <= to {
                theirs.extend(w.windows(2).map(|p| (p[0].as_str(), p[1].as_str())));
            }
        }
        if theirs.is_empty() {
            continue;
        }
        let pairs = mine.len() - 1;
        let hits = mine
            .windows(2)
            .filter(|p| theirs.contains(&(p[0].as_str(), p[1].as_str())))
            .count();
        if hits as f64 / pairs as f64 >= ECHO_PAIR_SHARE {
            out.push(l.id.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mt_core::ids::SegmentId;

    fn line(
        source: Source,
        seq: u32,
        off: u64,
        dur: u64,
        key: SpeakerKey,
        ss: SpeakerSource,
    ) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(source, seq),
            offset_ms: off,
            duration_ms: dur,
            source,
            speaker_key: key,
            speaker: None,
            speaker_source: ss,
            text: format!("line {seq}"),
            words: vec![],
            engine: "orukeet/online_ws".into(),
            truncated: false,
            asr_text: None,
        }
    }

    fn sys(seq: u32, off: u64, dur: u64) -> TranscriptLine {
        line(
            Source::System,
            seq,
            off,
            dur,
            SpeakerKey::unresolved(),
            SpeakerSource::Diarization,
        )
    }

    fn cl(s: u64, e: u64, sp: &str) -> Cluster {
        Cluster {
            start_ms: s,
            end_ms: e,
            speaker: sp.into(),
        }
    }

    #[test]
    fn majority_overlap_then_nearest_midpoint() {
        let mut t = SpeakerTable::new();
        let lines = vec![
            sys(0, 0, 4_000),      // 1 s with 00, 3 s with 01 → 01
            sys(1, 10_000, 1_000), // no overlap, nearest 01 ends at 4 000, 02 starts at 12 000 → 02
            line(
                Source::Mic,
                0,
                500,
                500,
                SpeakerKey::unresolved(),
                SpeakerSource::Diarization,
            ),
        ];
        let clusters = vec![
            cl(0, 1_000, "speaker_00"),
            cl(1_000, 4_000, "speaker_01"),
            cl(12_000, 13_000, "speaker_02"),
        ];
        let r = merge_clusters(&lines, &clusters, &mut t, &MergeOptions::default());
        let k01 = t.key_for_cluster("speaker_01");
        let k02 = t.key_for_cluster("speaker_02");
        assert_eq!(r.lines[0].speaker_key, k01);
        assert_eq!(r.lines[1].speaker_key, k02);
        assert!(r.lines[2].speaker_key.is_me(), "mic forced to me");
        assert_eq!(r.lines[2].speaker_source, SpeakerSource::Mic);
        assert_eq!(r.relabels.len(), 3);
        assert_eq!(r.clusters_used, 2);
        assert_eq!(r.lines[0].speaker.as_deref(), Some("Speaker 1"));
        // speaker_00 got no line, so no record was allocated for it.
        assert!(
            t.records()
                .iter()
                .all(|rec| rec.cluster.as_deref() != Some("speaker_00"))
        );
    }

    #[test]
    fn cap_folds_into_longest() {
        let mut cs = Vec::new();
        for i in 0..10u64 {
            cs.push(cl(
                i * 10_000,
                i * 10_000 + 1_000 + i * 100,
                &format!("speaker_{i:02}"),
            ));
        }
        let capped = cap_speaker_clusters(cs, 8);
        let names: HashSet<&str> = capped.iter().map(|c| c.speaker.as_str()).collect();
        assert_eq!(names.len(), 8);
        // speaker_00 and speaker_01 are the two shortest; they fold into speaker_09 (longest).
        assert_eq!(capped[0].speaker, "speaker_09");
        assert_eq!(capped[1].speaker, "speaker_09");
        assert_eq!(capped[2].speaker, "speaker_02");
        assert_eq!(
            cap_speaker_clusters(vec![cl(0, 1, "speaker_00")], 0).len(),
            1
        );
    }

    #[test]
    fn ax_and_user_labels_survive_rerun_and_rediarization_relabels() {
        let mut t = SpeakerTable::new();
        let priya = t.key_for_ax_name("Priya Natarajan");
        let tom = t.allocate(SpeakerSource::Diarization, None);
        t.rename(&tom, "Tom Reilly").expect("rename");
        let old = t.key_for_cluster("speaker_07");
        let lines = vec![
            line(
                Source::System,
                0,
                0,
                1_000,
                priya.clone(),
                SpeakerSource::Ax,
            ),
            line(
                Source::System,
                1,
                2_000,
                1_000,
                tom.clone(),
                SpeakerSource::Diarization,
            ),
            line(
                Source::System,
                2,
                4_000,
                1_000,
                old.clone(),
                SpeakerSource::Diarization,
            ),
        ];
        let clusters = vec![
            cl(0, 1_000, "speaker_00"),
            cl(2_000, 3_000, "speaker_00"),
            cl(4_000, 5_000, "speaker_01"),
        ];
        let r = merge_clusters(&lines, &clusters, &mut t, &MergeOptions::default());
        assert_eq!(r.lines[0].speaker_key, priya, "AX wins");
        assert_eq!(r.lines[1].speaker_key, tom, "user rename wins");
        assert_ne!(
            r.lines[2].speaker_key, old,
            "an earlier diarization label is re-evaluated"
        );
        assert_eq!(r.relabels.len(), 1);
    }

    #[test]
    fn ax_majority_claims_cluster_for_unlabelled_lines() {
        let mut t = SpeakerTable::new();
        let priya = t.key_for_ax_name("Priya Natarajan");
        let lines = vec![
            line(
                Source::System,
                0,
                0,
                3_000,
                priya.clone(),
                SpeakerSource::Ax,
            ),
            line(
                Source::System,
                1,
                3_000,
                1_000,
                SpeakerKey::unresolved(),
                SpeakerSource::Diarization,
            ),
            sys(2, 10_000, 1_000),
        ];
        let clusters = vec![cl(0, 4_000, "speaker_00"), cl(10_000, 11_000, "speaker_01")];
        let r = merge_clusters(&lines, &clusters, &mut t, &MergeOptions::default());
        assert_eq!(r.lines[1].speaker_key, priya, "75 % of speaker_00 is Priya");
        assert_eq!(r.lines[1].speaker_source, SpeakerSource::Ax);
        assert_eq!(
            t.get(&priya).and_then(|p| p.cluster.as_deref()),
            Some("speaker_00")
        );
        assert_ne!(r.lines[2].speaker_key, priya);
    }

    #[test]
    fn a_partly_named_cluster_takes_the_name_unless_names_disagree() {
        // 60 % of the whole cluster.
        assert!(cluster_is_named(6_000, 6_000, 10_000));
        // 20 % of the cluster is named, all of it one name, 4 s of evidence: named.
        assert!(cluster_is_named(4_000, 4_000, 20_000));
        // Same share, but only 2 s of evidence: not enough.
        assert!(!cluster_is_named(2_000, 2_000, 10_000));
        // Two names split the named part 60/40: a mixed cluster stays unnamed.
        assert!(!cluster_is_named(6_000, 10_000, 30_000));

        let mut t = SpeakerTable::new();
        let priya = t.key_for_ax_name("Priya Natarajan");
        let jon = t.key_for_ax_name("Jon Doe");
        let lines = vec![
            sys(0, 0, 10_000),
            sys(1, 11_000, 10_000),
            line(
                Source::System,
                2,
                22_000,
                5_000,
                priya.clone(),
                SpeakerSource::Ax,
            ),
            // A second cluster that is half Priya, half Jon.
            line(
                Source::System,
                3,
                40_000,
                5_000,
                priya.clone(),
                SpeakerSource::Ax,
            ),
            line(
                Source::System,
                4,
                46_000,
                5_000,
                jon.clone(),
                SpeakerSource::Ax,
            ),
            sys(5, 52_000, 5_000),
        ];
        let clusters = vec![
            cl(0, 27_000, "speaker_00"),
            cl(40_000, 57_000, "speaker_01"),
        ];
        let r = merge_clusters(&lines, &clusters, &mut t, &MergeOptions::default());
        assert_eq!(
            r.lines[0].speaker_key, priya,
            "named on 5 s of 25 s, nobody else"
        );
        assert_eq!(r.lines[1].speaker_key, priya);
        assert_ne!(r.lines[5].speaker_key, priya, "mixed cluster");
        assert_ne!(r.lines[5].speaker_key, jon);
    }

    #[test]
    fn reconcile_by_cluster_then_by_name() {
        let mut t = SpeakerTable::new();
        // Earlier run: speaker_00 got its own record s1; later Priya's AX record claimed the same cluster.
        let d = t.key_for_cluster("speaker_00");
        let priya = t.key_for_ax_name("Priya Natarajan");
        if let Some(p) = t.get_mut(&priya) {
            p.cluster = Some("speaker_00".into());
        }
        // A user-named record that matches an AX name.
        let tom_ax = t.key_for_ax_name("Tom Reilly");
        let tom_user = t.allocate(SpeakerSource::User, Some("tom  reilly".into()));
        let mut lines = vec![
            line(
                Source::System,
                0,
                0,
                1_000,
                d.clone(),
                SpeakerSource::Diarization,
            ),
            line(
                Source::System,
                1,
                1_000,
                1_000,
                priya.clone(),
                SpeakerSource::Ax,
            ),
            line(
                Source::System,
                2,
                2_000,
                1_000,
                tom_user.clone(),
                SpeakerSource::User,
            ),
        ];
        let merges = reconcile_ax_names(&mut lines, &mut t);
        assert_eq!(
            merges,
            vec![
                (d.clone(), priya.clone()),
                (tom_user.clone(), tom_ax.clone())
            ]
        );
        assert_eq!(lines[0].speaker_key, priya);
        assert_eq!(lines[0].speaker_source, SpeakerSource::Ax);
        assert_eq!(lines[2].speaker_key, tom_ax);
        assert!(!t.contains(&d) && !t.contains(&tom_user));
        assert!(t.contains(&SpeakerKey::me()));
        assert_eq!(lines[0].speaker.as_deref(), Some("Priya Natarajan"));
    }

    fn meeting(roster: &[&str]) -> MeetingJson {
        let mut v = serde_json::json!({
            "id": "2026-10-31T14-02-11Z-k7m2qz",
            "app": "teams",
            "started_at": "2026-10-31T14:02:11.412Z",
        });
        v["roster"] = serde_json::json!(roster);
        serde_json::from_value(v).expect("meeting json")
    }

    #[test]
    fn suggestions_this_call_first_then_recent_by_count() {
        let mut t = SpeakerTable::new();
        t.key_for_ax_name("Priya Natarajan");
        let m = meeting(&[
            "Priya Natarajan",
            "Tom R. (Guest)",
            "Ana Silva",
            "ana  silva",
        ]);
        let recent = vec![
            ("Zed".to_owned(), 2),
            ("Bob".to_owned(), 5),
            ("Ana Silva".to_owned(), 3),
            ("Priya Natarajan".to_owned(), 9),
            ("Cy".to_owned(), 2),
        ];
        let s = suggestions(&m, &t, &recent);
        let names: Vec<(&str, SuggestionOrigin)> =
            s.iter().map(|x| (x.name.as_str(), x.origin)).collect();
        assert_eq!(
            names,
            vec![
                ("Tom R. (Guest)", SuggestionOrigin::ThisCall),
                ("Ana Silva", SuggestionOrigin::ThisCall),
                ("Bob", SuggestionOrigin::Recent),
                ("Cy", SuggestionOrigin::Recent),
                ("Zed", SuggestionOrigin::Recent),
            ]
        );
        assert_eq!(s[1].meetings, 3);
        let many: Vec<(String, u32)> = (0..20).map(|i| (format!("N{i:02}"), 20 - i)).collect();
        assert_eq!(suggestions(&m, &t, &many).len(), SPEAKER_SUGGESTIONS_MAX);
    }

    fn said(source: Source, seq: u32, off: u64, dur: u64, text: &str) -> TranscriptLine {
        let mut l = line(
            source,
            seq,
            off,
            dur,
            if source == Source::Mic {
                SpeakerKey::me()
            } else {
                SpeakerKey::unresolved()
            },
            if source == Source::Mic {
                SpeakerSource::Mic
            } else {
                SpeakerSource::Diarization
            },
        );
        l.text = text.into();
        l
    }

    // The shape of the real two-person call of 2026-11-17: 17 provisional records nobody uses any more, one name
    // from Teams on the last lines, five voice clusters for one remote voice.
    #[test]
    fn two_person_call_ends_with_two_speakers() {
        let mut t = SpeakerTable::new();
        for _ in 0..17 {
            t.allocate(SpeakerSource::Diarization, None);
        }
        let named = t.key_for_ax_name("Jennifer McKenney");
        let mut lines: Vec<TranscriptLine> = Vec::new();
        for (i, c) in [
            "speaker_04",
            "speaker_00",
            "speaker_15",
            "speaker_03",
            "speaker_06",
        ]
        .iter()
        .enumerate()
        {
            let key = t.key_for_cluster(c);
            let i = i as u32;
            lines.push(line(
                Source::System,
                i,
                u64::from(i) * 30_000,
                14_000,
                key,
                SpeakerSource::Diarization,
            ));
        }
        lines.push(line(
            Source::System,
            9,
            667_000,
            15_000,
            named.clone(),
            SpeakerSource::Ax,
        ));
        lines.push(line(
            Source::Mic,
            0,
            1_000,
            2_000,
            SpeakerKey::me(),
            SpeakerSource::Mic,
        ));
        assert_eq!(t.records().len(), 24);

        let who = attribute_to_sole_named_speaker(&mut lines, &mut t);
        assert_eq!(who.as_deref(), Some("Jennifer McKenney"));
        assert_eq!(prune_unused_speakers(&lines, &mut t), 22);
        let names: Vec<String> = t.records().iter().map(|r| t.display_name(&r.key)).collect();
        assert_eq!(names, ["Me", "Jennifer McKenney"]);
        assert!(
            lines
                .iter()
                .filter(|l| l.source == Source::System)
                .all(|l| l.speaker_key == named && l.speaker_source == SpeakerSource::Ax)
        );
    }

    #[test]
    fn two_named_speakers_are_left_to_the_clusters() {
        let mut t = SpeakerTable::new();
        let a = t.key_for_ax_name("Priya");
        let b = t.key_for_ax_name("Jon");
        let c = t.key_for_cluster("speaker_02");
        let mut lines = vec![
            line(Source::System, 0, 0, 1_000, a, SpeakerSource::Ax),
            line(Source::System, 1, 2_000, 1_000, b, SpeakerSource::Ax),
            line(
                Source::System,
                2,
                4_000,
                1_000,
                c.clone(),
                SpeakerSource::Diarization,
            ),
        ];
        assert_eq!(attribute_to_sole_named_speaker(&mut lines, &mut t), None);
        assert_eq!(lines[2].speaker_key, c);
        assert_eq!(prune_unused_speakers(&lines, &mut t), 0);
    }

    #[test]
    fn a_user_rename_survives_the_sole_speaker_rule() {
        let mut t = SpeakerTable::new();
        let named = t.key_for_ax_name("Priya");
        let renamed = t.key_for_user_name("Guest from Acme").expect("key");
        let mut lines = vec![
            line(Source::System, 0, 0, 1_000, named, SpeakerSource::Ax),
            line(
                Source::System,
                1,
                2_000,
                1_000,
                renamed.clone(),
                SpeakerSource::User,
            ),
        ];
        assert_eq!(attribute_to_sole_named_speaker(&mut lines, &mut t), None);
        assert_eq!(lines[1].speaker_key, renamed);
    }

    #[test]
    fn mic_echo_of_the_other_side_is_found_and_own_speech_kept() {
        // Wording from the real call: the remote sentence appears under "Me" 13 s before the system-audio segment.
        let lines = vec![
            said(
                Source::Mic,
                0,
                675_000,
                9_000,
                "I think. Okay. Then maybe share this with her but when you're on that call",
            ),
            said(
                Source::Mic,
                1,
                690_000,
                8_000,
                "I don't know. I'm surprised she hasn't moved the meeting. She usually moves it. Um so I'll see",
            ),
            said(
                Source::System,
                0,
                688_000,
                14_000,
                "But just I don't know. I'm surprised she hasn't moved the meeting. She usually moves it. Um, so I'll see if she actually meets with me today.",
            ),
            said(Source::Mic, 2, 700_000, 1_000, "Okay. Yeah."),
            // Same words, but half an hour away: not echo.
            said(
                Source::Mic,
                3,
                2_500_000,
                8_000,
                "I'm surprised she hasn't moved the meeting. She usually moves it.",
            ),
        ];
        let echo = mic_echo_lines(&lines);
        assert_eq!(echo, vec![lines[1].id.clone()]);
    }

    /// Dry run on a real meeting folder (reads only): `MT_REAL_MEETING=<dir> cargo test -p mt-transcribe --lib
    /// real_meeting_dry_run -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs MT_REAL_MEETING=<meeting dir>"]
    fn real_meeting_dry_run() {
        let dir = std::env::var("MT_REAL_MEETING").expect("MT_REAL_MEETING");
        let dir = camino::Utf8Path::new(&dir);
        let (mut lines, _) = mt_core::store::transcript::read_transcript(dir).expect("transcript");
        let meeting: MeetingJson =
            serde_json::from_slice(&std::fs::read(dir.join("meeting.json")).expect("meeting.json"))
                .expect("json");
        let mut t = SpeakerTable::from_json(&meeting);
        let before = t.records().len();
        let echo = mic_echo_lines(&lines);
        let mic = lines.iter().filter(|l| l.source == Source::Mic).count();
        println!("mic lines {mic}, echo {}", echo.len());
        for l in lines.iter().filter(|l| echo.contains(&l.id)) {
            println!(
                "  ECHO {:>4}s {}",
                l.offset_ms / 1000,
                l.text.chars().take(90).collect::<String>()
            );
        }
        for l in lines
            .iter()
            .filter(|l| l.source == Source::Mic && !echo.contains(&l.id))
        {
            println!(
                "  KEEP {:>4}s {}",
                l.offset_ms / 1000,
                l.text.chars().take(90).collect::<String>()
            );
        }
        lines.retain(|l| !echo.contains(&l.id));
        let who = attribute_to_sole_named_speaker(&mut lines, &mut t);
        let pruned = prune_unused_speakers(&lines, &mut t);
        let names: Vec<String> = t.records().iter().map(|r| t.display_name(&r.key)).collect();
        println!(
            "speakers {before} -> {} {names:?}; sole named {who:?}; pruned {pruned}",
            names.len()
        );
    }
}
