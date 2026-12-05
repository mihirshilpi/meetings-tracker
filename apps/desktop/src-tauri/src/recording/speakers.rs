//! `SpeakerResolver` (BACKEND-SPEC 1.5.4): active-speaker timeline → `SpeakerKey`; roster collection.
//!
//! For a system segment `[a, b)` the AX name active for the largest share of the segment wins when that share is at
//! least 50 % and the name is non-null. Otherwise the segment is unresolved, which must never reach disk: one
//! `allocate(Diarization, None)` per contiguous run of unresolved segments separated by less than 3 s, so a long
//! monologue with AX off is one "Speaker 1". Mic segments are always "me".

use std::collections::HashMap;

use mt_core::ids::SpeakerKey;
use mt_core::ipc::{Source, SpeakerSource};
use mt_core::store::speakers::{
    SpeakerTable, clean_person_name, is_non_person_name, normalise_name,
};
use mt_core::store::transcript::TranscriptLine;

use crate::consts::{SPEAKER_SHARE_MIN, UNRESOLVED_RUN_GAP_MS};

pub struct SpeakerResolver {
    /// `(offset_ms, name)` from the observer's `active_speaker` events.
    timeline: Vec<(u64, Option<String>)>,
    roster: Vec<String>,
    /// Key allocated for the current run of unresolved system segments and the end of that run.
    unresolved_run: Option<(SpeakerKey, u64)>,
}

impl SpeakerResolver {
    pub fn new() -> Self {
        Self {
            timeline: Vec::new(),
            roster: Vec::new(),
            unresolved_run: None,
        }
    }

    /// Adds a change point. Consecutive repeats are folded; out-of-order points are inserted in place.
    pub fn record_active_speaker(&mut self, offset_ms: u64, name: Option<String>) {
        // A window label in place of a name ("Shared content view") is "nobody known", not a speaker.
        let name = name
            .map(|n| clean_person_name(&n))
            .filter(|n| !is_non_person_name(n));
        let pos = self.timeline.partition_point(|(t, _)| *t <= offset_ms);
        if pos > 0 && self.timeline[pos - 1].1 == name {
            return;
        }
        if pos > 0 && self.timeline[pos - 1].0 == offset_ms {
            self.timeline[pos - 1].1 = name;
            return;
        }
        self.timeline.insert(pos, (offset_ms, name));
    }

    /// Adds roster names (deduplicated case/space-insensitively, first spelling wins).
    pub fn record_roster(&mut self, names: &[String]) {
        for n in names {
            let Some(n) = mt_core::store::speakers::clean_participant_name(n) else {
                continue;
            };
            let n = clean_person_name(&n);
            if is_non_person_name(&n) {
                continue;
            };
            let n = n.as_str();
            let norm = normalise_name(n);
            if !self.roster.iter().any(|r| normalise_name(r) == norm) {
                self.roster.push(n.to_owned());
            }
        }
    }

    pub fn roster(&self) -> &[String] {
        &self.roster
    }

    /// The name active at `offset_ms` (for partials and the tray), `None` before the first change.
    pub fn name_at(&self, offset_ms: u64) -> Option<&str> {
        let pos = self.timeline.partition_point(|(t, _)| *t <= offset_ms);
        pos.checked_sub(1)
            .and_then(|i| self.timeline[i].1.as_deref())
    }

    /// The AX name active for the largest share of `[a, b)`, if that share `>= 0.5` and the name is non-null.
    pub fn name_for(&self, from_ms: u64, to_ms: u64) -> Option<String> {
        if to_ms <= from_ms {
            return self.name_at(from_ms).map(str::to_owned);
        }
        let total = (to_ms - from_ms) as f64;
        let mut share: HashMap<Option<&str>, u64> = HashMap::new();
        // Time before the first change point counts as "nobody".
        let first = self.timeline.first().map_or(to_ms, |(t, _)| *t);
        if first > from_ms {
            *share.entry(None).or_default() += first.min(to_ms) - from_ms;
        }
        for (i, (start, name)) in self.timeline.iter().enumerate() {
            let end = self.timeline.get(i + 1).map_or(u64::MAX, |(t, _)| *t);
            let lo = (*start).max(from_ms);
            let hi = end.min(to_ms);
            if hi > lo {
                *share.entry(name.as_deref()).or_default() += hi - lo;
            }
        }
        let (best, ms) = share
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))?;
        let best = best?;
        (ms as f64 / total >= SPEAKER_SHARE_MIN).then(|| best.to_owned())
    }

    /// Replaces `SpeakerKey::unresolved()` / mic placeholder keys before the line is written: AX name →
    /// `key_for_ax_name`; else one `allocate(Diarization, None)` per contiguous unresolved run `(<` 3 s gaps).
    pub fn resolve(&mut self, line: &mut TranscriptLine, speakers: &mut SpeakerTable) {
        if line.source == Source::Mic {
            line.speaker_key = SpeakerKey::me();
            line.speaker_source = SpeakerSource::Mic;
        } else if line.speaker_key.is_unresolved() || !speakers.contains(&line.speaker_key) {
            match self.name_for(line.offset_ms, line.end_ms()) {
                Some(name) => {
                    line.speaker_key = speakers.key_for_ax_name(&name);
                    line.speaker_source = SpeakerSource::Ax;
                    self.unresolved_run = None;
                }
                None => {
                    let key = match &mut self.unresolved_run {
                        Some((key, end))
                            if speakers.contains(key)
                                && line.offset_ms.saturating_sub(*end) < UNRESOLVED_RUN_GAP_MS =>
                        {
                            *end = (*end).max(line.end_ms());
                            key.clone()
                        }
                        _ => {
                            let key = speakers.allocate(SpeakerSource::Diarization, None);
                            self.unresolved_run = Some((key.clone(), line.end_ms()));
                            key
                        }
                    };
                    line.speaker_key = key;
                    line.speaker_source = SpeakerSource::Diarization;
                }
            }
        }
        line.speaker = Some(speakers.display_name(&line.speaker_key));
    }
}

impl Default for SpeakerResolver {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mt_core::ids::SegmentId;

    fn line(source: Source, seq: u32, offset_ms: u64, duration_ms: u64) -> TranscriptLine {
        TranscriptLine {
            id: SegmentId::new(source, seq),
            offset_ms,
            duration_ms,
            source,
            speaker_key: match source {
                Source::Mic => SpeakerKey::me(),
                Source::System => SpeakerKey::unresolved(),
            },
            speaker: None,
            speaker_source: SpeakerSource::Diarization,
            text: "x".into(),
            words: vec![],
            engine: "test".into(),
            truncated: false,
            asr_text: None,
        }
    }

    #[test]
    fn share_rule() {
        let mut r = SpeakerResolver::new();
        r.record_active_speaker(1_000, Some("Priya".into()));
        r.record_active_speaker(5_000, Some("Jon".into()));
        r.record_active_speaker(9_000, None);
        assert_eq!(r.name_for(0, 1_000), None, "before any change point");
        assert_eq!(r.name_for(1_000, 4_000).as_deref(), Some("Priya"));
        // 3 s Priya / 1 s Jon.
        assert_eq!(r.name_for(2_000, 6_000).as_deref(), Some("Priya"));
        // exactly 50 % each: tie broken deterministically, share 0.5 passes.
        assert!(r.name_for(3_000, 7_000).is_some());
        // 1 s Jon, 3 s nobody → nobody wins.
        assert_eq!(r.name_for(8_000, 12_000), None);
        // 40 % Jon, 30 % Priya, 30 % before: below the 50 % bar.
        assert_eq!(r.name_for(0, 10_000).map(|_| ()), None);
        assert_eq!(r.name_at(6_000), Some("Jon"));
        assert_eq!(r.name_for(6_000, 6_000).as_deref(), Some("Jon"));
    }

    #[test]
    fn repeats_are_folded_and_out_of_order_inserted() {
        let mut r = SpeakerResolver::new();
        r.record_active_speaker(1_000, Some("A".into()));
        r.record_active_speaker(2_000, Some("A".into()));
        r.record_active_speaker(500, Some("B".into()));
        assert_eq!(r.timeline.len(), 2);
        assert_eq!(r.name_at(700), Some("B"));
        r.record_active_speaker(1_000, Some("C".into()));
        assert_eq!(r.name_at(1_200), Some("C"));
    }

    #[test]
    fn resolves_ax_names_and_mic() {
        let mut r = SpeakerResolver::new();
        let mut t = SpeakerTable::new();
        r.record_active_speaker(0, Some("Priya Natarajan".into()));
        let mut l = line(Source::System, 0, 1_000, 2_000);
        r.resolve(&mut l, &mut t);
        assert_eq!(l.speaker_source, SpeakerSource::Ax);
        assert_eq!(l.speaker.as_deref(), Some("Priya Natarajan"));
        let key = l.speaker_key.clone();
        let mut l2 = line(Source::System, 1, 4_000, 2_000);
        r.resolve(&mut l2, &mut t);
        assert_eq!(l2.speaker_key, key, "same AX name, same key");
        let mut m = line(Source::Mic, 0, 1_000, 1_000);
        r.resolve(&mut m, &mut t);
        assert!(m.speaker_key.is_me());
        assert_eq!(m.speaker_source, SpeakerSource::Mic);
    }

    #[test]
    fn unresolved_runs_share_one_key() {
        let mut r = SpeakerResolver::new();
        let mut t = SpeakerTable::new();
        let mut keys = Vec::new();
        // A monologue: 10 segments 1 s apart → one key.
        for i in 0..10u32 {
            let mut l = line(Source::System, i, u64::from(i) * 5_000, 4_000);
            r.resolve(&mut l, &mut t);
            assert!(!l.speaker_key.is_unresolved());
            assert_eq!(l.speaker_source, SpeakerSource::Diarization);
            keys.push(l.speaker_key);
        }
        assert!(keys.windows(2).all(|w| w[0] == w[1]));
        // A gap of UNRESOLVED_RUN_GAP_MS starts a new run.
        let mut l = line(Source::System, 10, 49_000 + UNRESOLVED_RUN_GAP_MS, 1_000);
        r.resolve(&mut l, &mut t);
        assert_ne!(l.speaker_key, keys[0]);
        // An AX-resolved segment breaks the run too.
        r.record_active_speaker(60_000, Some("Jon".into()));
        let mut ax = line(Source::System, 11, 60_000, 1_000);
        r.resolve(&mut ax, &mut t);
        r.record_active_speaker(61_000, None);
        let mut after = line(Source::System, 12, 61_500, 1_000);
        r.resolve(&mut after, &mut t);
        assert_ne!(after.speaker_key, l.speaker_key);
        assert!(t.contains(&after.speaker_key));
    }

    #[test]
    fn window_labels_are_never_speakers_or_roster_members() {
        let mut r = SpeakerResolver::new();
        let mut t = SpeakerTable::new();
        r.record_active_speaker(0, Some("Jason Huang".into()));
        r.record_active_speaker(4_000, Some("Shared content view".into()));
        assert_eq!(r.name_at(5_000), None);
        let mut l = line(Source::System, 0, 4_000, 4_000);
        r.resolve(&mut l, &mut t);
        assert_eq!(l.speaker_source, SpeakerSource::Diarization);
        r.record_roster(&[
            "Shared content view".into(),
            "Jason Huang".into(),
            "Nesa Kumar In a call".into(),
        ]);
        assert_eq!(r.roster(), ["Jason Huang", "Nesa Kumar"]);
    }

    #[test]
    fn roster_dedupes() {
        let mut r = SpeakerResolver::new();
        r.record_roster(&[
            "Jon Doe".into(),
            " jon  doe".into(),
            "".into(),
            "Alex".into(),
        ]);
        assert_eq!(r.roster(), ["Jon Doe", "Alex"]);
    }
}
