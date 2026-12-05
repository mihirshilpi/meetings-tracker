//! Segment accumulator: latest-wins per server segment, partials, finals, truncation (BACKEND-SPEC 1.3.5).
//!
//! The server reports text per *segment* (the text since its last endpoint reset), repeating the whole segment text
//! on every decode tick. The accumulator keeps the latest result per segment number, turns a closed segment
//! (`is_final`, or a later segment number arriving) into exactly one [`TranscriptLine`], and emits a partial only
//! when the open segment's text changed.
//!
//! Time mapping: the server's `start_time` counts seconds of audio *it received*. Because the gate drops silence,
//! that is not meeting time. [`SegmentAccumulator::note_sent`] records `(stream_ms, meeting_offset_ms)` at every
//! discontinuity so [`SegmentAccumulator::map_stream_time`] can map back. Offsets passed to `note_sent` are meeting
//! offsets (the same `offset_ms` the pipeline passes to `StreamHandle::push`).

use std::collections::BTreeMap;

use mt_core::ids::{SegmentId, SpeakerKey};
use mt_core::ipc::{Source, SpeakerSource};
use mt_core::store::transcript::{TranscriptLine, Word};

use crate::constants::{ACCUMULATOR_MAP_ENTRIES, SEGMENT_MIN_DURATION_MS, SEGMENT_TAIL_PAD_MS};
use crate::sherpa::protocol::{SAMPLE_RATE, SherpaResult};

/// Default end of a word that has no following token (`start + 200 ms`).
const WORD_DEFAULT_MS: u64 = 200;
/// Upper bound for a segment duration estimated without timestamps (rule3 caps segments at 20 s).
const MAX_ESTIMATED_DURATION_MS: u64 = 30_000;
/// How far past the audio actually sent a result may claim to be (the server's end-of-stream tail padding is
/// 0.6 s). Anything later is a corrupt time and is clamped, so one bad frame cannot put a line hours (or
/// `u64::MAX` ms) into the future.
const MAX_AHEAD_OF_SENT_MS: u64 = 5_000;
/// Server segment numbers advance by one per endpoint. A result this far ahead of the closed ones is corrupt; taking
/// it would mark every real segment that follows as an already-closed repeat and silence the stream for good.
const MAX_SEGMENT_JUMP: u32 = 10_000;
/// Tolerance when deciding whether a sent chunk is contiguous with the previous one.
const CONTIGUITY_TOLERANCE_MS: u64 = 2;

/// Per-stream accumulator. One per WebSocket connection; [`SegmentAccumulator::rebase`] on reconnect.
pub struct SegmentAccumulator {
    source: Source,
    source_start_ms: u64,
    /// Audio ms actually SENT (gate drops).
    stream_time_offset_ms: u64,
    /// Samples actually sent (exact; `stream_time_offset_ms` is derived from it).
    sent_samples: u64,
    /// (sent_stream_ms, meeting_offset_ms), compacted to the last 600 entries.
    sent_map: Vec<(u64, u64)>,
    segments: BTreeMap<u32, SherpaResult>,
    /// Every server segment below this number has been closed.
    finalized_upto: u32,
    next_seq: u32,
    engine_name: String,
    last_partial: String,
    emitted: u32,
}

/// What one server message produced.
#[derive(Debug, Clone, PartialEq)]
pub enum AccOutput {
    /// The open segment's text changed ("" clears).
    Partial(String),
    /// A closed segment.
    Final(TranscriptLine),
}

impl SegmentAccumulator {
    /// `first_seq` seeds the per-source segment id counter (`SourceStream::next_seq`).
    pub fn new(source: Source, source_start_ms: u64, first_seq: u32, engine_name: &str) -> Self {
        Self {
            source,
            source_start_ms,
            stream_time_offset_ms: 0,
            sent_samples: 0,
            sent_map: Vec::new(),
            segments: BTreeMap::new(),
            finalized_upto: 0,
            next_seq: first_seq,
            engine_name: engine_name.to_owned(),
            last_partial: String::new(),
            emitted: 0,
        }
    }

    /// Call for every chunk actually sent to the server so server time maps to meeting time.
    pub fn note_sent(&mut self, offset_ms: u64, n_samples: usize) {
        if n_samples == 0 {
            return;
        }
        let stream_ms = self.stream_time_offset_ms;
        let contiguous = self.sent_map.last().is_some_and(|&(s, m)| {
            let predicted = m.saturating_add(stream_ms.saturating_sub(s));
            predicted.abs_diff(offset_ms) <= CONTIGUITY_TOLERANCE_MS
        });
        if !contiguous {
            self.sent_map.push((stream_ms, offset_ms));
            if self.sent_map.len() > ACCUMULATOR_MAP_ENTRIES {
                let excess = self.sent_map.len() - ACCUMULATOR_MAP_ENTRIES;
                self.sent_map.drain(..excess);
            }
        }
        self.sent_samples = self.sent_samples.saturating_add(n_samples as u64);
        self.stream_time_offset_ms =
            self.sent_samples.saturating_mul(1_000) / u64::from(SAMPLE_RATE);
    }

    /// Feeds one server result; returns what it produced, in order (closed segments before the new partial).
    pub fn push(&mut self, r: SherpaResult) -> Vec<AccOutput> {
        let mut out = Vec::new();
        let seg = r.segment;
        if seg < self.finalized_upto {
            // A repeat of an already closed segment (servers re-send the final tick): idempotent.
            return out;
        }
        if seg - self.finalized_upto > MAX_SEGMENT_JUMP {
            tracing::warn!(
                segment = seg,
                closed_upto = self.finalized_upto,
                "ignoring a result with a corrupt segment number"
            );
            return out;
        }
        // A later segment number closes every earlier open segment (4.6 "segment advanced").
        let earlier: Vec<u32> = self.segments.range(..seg).map(|(k, _)| *k).collect();
        for k in earlier {
            if let Some(prev) = self.segments.remove(&k)
                && let Some(line) = self.make_line(&prev, false)
            {
                out.push(AccOutput::Final(line));
            }
        }
        self.finalized_upto = self.finalized_upto.max(seg);

        let text = r.text.trim().to_owned();
        if r.is_final {
            self.segments.remove(&seg);
            self.finalized_upto = seg.saturating_add(1);
            match self.make_line(&r, false) {
                Some(line) => out.push(AccOutput::Final(line)),
                None if !self.last_partial.is_empty() => {
                    out.push(AccOutput::Partial(String::new()))
                }
                None => {}
            }
            self.last_partial.clear();
        } else {
            self.segments.insert(seg, r);
            if text != self.last_partial {
                self.last_partial = text.clone();
                out.push(AccOutput::Partial(text));
            }
        }
        out
    }

    /// Emits the current non-final segment as final with truncated=true, if non-empty.
    pub fn flush_truncated(&mut self) -> Option<TranscriptLine> {
        self.flush(true)
    }

    /// Emits the open segment (if it has text) as a final line with the given truncation flag and clears it.
    ///
    /// Used with `truncated=false` when the server acknowledged `Done` (4.6 "pending partial emitted as Final").
    pub fn flush(&mut self, truncated: bool) -> Option<TranscriptLine> {
        let pending = std::mem::take(&mut self.segments);
        self.last_partial.clear();
        let mut line = None;
        for (seg, r) in pending {
            self.finalized_upto = self.finalized_upto.max(seg.saturating_add(1));
            if let Some(l) = self.make_line(&r, truncated) {
                line = Some(l);
            }
        }
        line
    }

    /// Reconnect: server numbering restarts at 0; ids keep counting (BACKEND-SPEC 1.3.3).
    ///
    /// Open segments are dropped (flush them first); the time map starts over from `source_start_ms`.
    pub fn rebase(&mut self, source_start_ms: u64) {
        self.source_start_ms = source_start_ms;
        self.stream_time_offset_ms = 0;
        self.sent_samples = 0;
        self.sent_map.clear();
        self.segments.clear();
        self.finalized_upto = 0;
        self.last_partial.clear();
    }

    /// The id sequence number the next final line will get.
    pub fn next_seq(&self) -> u32 {
        self.next_seq
    }

    /// Final lines emitted since construction (rebase does not reset it).
    pub fn emitted(&self) -> u32 {
        self.emitted
    }

    /// Audio milliseconds sent on the current connection.
    pub fn sent_ms(&self) -> u64 {
        self.stream_time_offset_ms
    }

    /// The server segment number a frame without one belongs to: the open segment, else the next one.
    pub fn current_segment(&self) -> u32 {
        self.segments
            .last_key_value()
            .map_or(self.finalized_upto, |(k, _)| *k)
    }

    /// Whether a non-final segment with text is open.
    pub fn has_pending(&self) -> bool {
        self.segments.values().any(|r| !r.text.trim().is_empty())
    }

    /// Maps the server's `start_time` (seconds of audio received) to a meeting offset.
    pub fn map_stream_time(&self, start_time_s: f64) -> u64 {
        let t = secs_to_ms(start_time_s);
        let idx = self.sent_map.partition_point(|&(s, _)| s <= t);
        if idx == 0 {
            return match self.sent_map.first() {
                // Before the first recorded chunk (compacted away): extrapolate backwards from it.
                Some(&(s, m)) => m.saturating_sub(s - t),
                None => self.source_start_ms.saturating_add(t),
            };
        }
        let (s, m) = self.sent_map[idx - 1];
        m.saturating_add(t - s)
    }

    fn make_line(&mut self, r: &SherpaResult, truncated: bool) -> Option<TranscriptLine> {
        let text = r.text.trim();
        if text.is_empty() {
            return None;
        }
        let sent_end = self.map_stream_time(self.stream_time_offset_ms as f64 / 1_000.0);
        let latest = sent_end.saturating_add(MAX_AHEAD_OF_SENT_MS);
        let at = |secs: f64| self.map_stream_time(secs).min(latest);
        let offset_ms = at(r.start_time);
        let end_ms = match r.timestamps.iter().copied().reduce(f64::max) {
            Some(last) => at(r.start_time + last).saturating_add(SEGMENT_TAIL_PAD_MS),
            None => sent_end.min(offset_ms.saturating_add(MAX_ESTIMATED_DURATION_MS)),
        };
        let duration_ms = end_ms
            .saturating_sub(offset_ms)
            .max(SEGMENT_MIN_DURATION_MS);
        let words = build_words(&r.tokens, &r.timestamps, |ts| at(r.start_time + ts));
        let (speaker_key, speaker_source) = placeholder_speaker(self.source);
        let line = TranscriptLine {
            id: SegmentId::new(self.source, self.next_seq),
            offset_ms,
            duration_ms,
            source: self.source,
            speaker_key,
            speaker: None,
            speaker_source,
            text: text.to_owned(),
            words,
            engine: self.engine_name.clone(),
            truncated,
            asr_text: None,
        };
        self.next_seq = self.next_seq.saturating_add(1);
        self.emitted = self.emitted.saturating_add(1);
        Some(line)
    }
}

/// The placeholder speaker of a fresh segment (1.3.1): `me`/mic for the microphone, the unresolved sentinel for
/// system audio (the Tauri `SpeakerResolver` replaces it before the line is written).
pub(crate) fn placeholder_speaker(source: Source) -> (SpeakerKey, SpeakerSource) {
    match source {
        Source::Mic => (SpeakerKey::me(), SpeakerSource::Mic),
        Source::System => (SpeakerKey::unresolved(), SpeakerSource::Diarization),
    }
}

/// Seconds (finite, non-negative) to whole milliseconds.
pub(crate) fn secs_to_ms(s: f64) -> u64 {
    if s.is_finite() && s > 0.0 {
        // Clamped by the float-to-int cast semantics (saturating) and bounded by the check above.
        (s * 1_000.0).round() as u64
    } else {
        0
    }
}

/// Words from `zip(tokens, timestamps)`: a leading `▁`/space starts a word and is stripped; pieces without a
/// boundary marker are merged into the previous word. `end_ms` is the next word's start, or `start + 200`.
pub(crate) fn build_words(
    tokens: &[String],
    timestamps: &[f64],
    map: impl Fn(f64) -> u64,
) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    let mut last_token_start = 0u64;
    for (tok, &ts) in tokens.iter().zip(timestamps) {
        if tok.is_empty() {
            continue;
        }
        let start = map(ts);
        last_token_start = start;
        let boundary = tok.starts_with('▁') || tok.starts_with(char::is_whitespace);
        let piece = tok.trim_start_matches(|c: char| c == '▁' || c.is_whitespace());
        match words.last_mut() {
            Some(w) if !boundary => w.t.push_str(piece),
            _ => words.push(Word {
                t: piece.to_owned(),
                start_ms: start,
                end_ms: start,
            }),
        }
    }
    let n = words.len();
    for i in 0..n {
        let end = if i + 1 < n {
            words[i + 1].start_ms
        } else {
            last_token_start.saturating_add(WORD_DEFAULT_MS)
        };
        words[i].end_ms = end.max(words[i].start_ms);
    }
    words.retain(|w| !w.t.trim().is_empty());
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn res(seg: u32, text: &str, start: f64, is_final: bool) -> SherpaResult {
        SherpaResult {
            text: text.into(),
            segment: seg,
            start_time: start,
            is_final,
            ..Default::default()
        }
    }

    fn acc() -> SegmentAccumulator {
        SegmentAccumulator::new(Source::System, 10_000, 0, "orukeet/online_ws")
    }

    fn finals(out: &[AccOutput]) -> Vec<&TranscriptLine> {
        out.iter()
            .filter_map(|o| match o {
                AccOutput::Final(l) => Some(l),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn latest_wins_and_partials_only_on_change() {
        let mut a = acc();
        assert_eq!(
            a.push(res(0, " hello", 0.0, false)),
            vec![AccOutput::Partial("hello".into())]
        );
        assert!(
            a.push(res(0, " hello", 0.0, false)).is_empty(),
            "same text: no event"
        );
        assert_eq!(
            a.push(res(0, " hello there", 0.0, false)),
            vec![AccOutput::Partial("hello there".into())]
        );
        let out = a.push(res(0, " hello there friend", 0.0, true));
        let f = finals(&out);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].text, "hello there friend");
        assert_eq!(f[0].id.as_str(), SegmentId::new(Source::System, 0).as_str());
        assert!(f[0].speaker_key.is_unresolved());
        assert!(!f[0].truncated);
        // Repeated final tick is idempotent.
        assert!(a.push(res(0, " hello there friend", 0.0, true)).is_empty());
        assert_eq!(a.emitted(), 1);
    }

    #[test]
    fn segment_advance_emits_final_for_previous() {
        let mut a = acc();
        a.push(res(0, "first part", 0.0, false));
        let out = a.push(res(1, "second", 2.0, false));
        assert_eq!(out.len(), 2);
        match (&out[0], &out[1]) {
            (AccOutput::Final(l), AccOutput::Partial(p)) => {
                assert_eq!(l.text, "first part");
                assert_eq!(p, "second");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(a.next_seq(), 1);
    }

    #[test]
    fn empty_final_clears_partial_without_a_line() {
        let mut a = acc();
        a.push(res(0, "uh", 0.0, false));
        assert_eq!(
            a.push(res(0, "", 0.0, true)),
            vec![AccOutput::Partial(String::new())]
        );
        assert_eq!(a.emitted(), 0);
    }

    #[test]
    fn mic_lines_are_me() {
        let mut a = SegmentAccumulator::new(Source::Mic, 0, 7, "x");
        let out = a.push(res(0, "hi", 0.0, true));
        let f = finals(&out);
        assert!(f[0].speaker_key.is_me());
        assert_eq!(f[0].speaker_source, SpeakerSource::Mic);
        assert_eq!(f[0].id.seq(), 7);
    }

    #[test]
    fn sent_time_mapping_with_gated_gaps() {
        let mut a = acc();
        // 1 s sent contiguously from meeting 10 000, then a 5 s gap (gated), then 1 s from 16 000.
        for i in 0..10 {
            a.note_sent(10_000 + i * 100, 1_600);
        }
        for i in 0..10 {
            a.note_sent(16_000 + i * 100, 1_600);
        }
        assert_eq!(a.sent_ms(), 2_000);
        assert_eq!(a.map_stream_time(0.0), 10_000);
        assert_eq!(a.map_stream_time(0.5), 10_500);
        assert_eq!(a.map_stream_time(1.0), 16_000);
        assert_eq!(a.map_stream_time(1.25), 16_250);
        // Only two discontinuities recorded.
        assert_eq!(a.sent_map.len(), 2);
    }

    #[test]
    fn corrupt_times_and_segment_numbers_do_not_poison_the_stream() {
        let mut a = acc();
        a.note_sent(10_000, 16_000 * 2);
        // A start time far past the audio sent (1e300 s): clamped near the sent audio, not u64::MAX.
        let mut r = res(0, "hello", 1e300, true);
        r.timestamps = vec![0.0, 1e300];
        r.tokens = vec![" hel".into(), "lo".into()];
        let out = a.push(r);
        let l = finals(&out)[0].clone();
        assert!(
            l.offset_ms <= 12_000 + MAX_AHEAD_OF_SENT_MS,
            "{}",
            l.offset_ms
        );
        assert!(
            l.end_ms()
                <= 12_000 + MAX_AHEAD_OF_SENT_MS + SEGMENT_TAIL_PAD_MS + SEGMENT_MIN_DURATION_MS
        );
        assert!(l.words.iter().all(|w| w.end_ms < 20_000), "{:?}", l.words);
        // A garbage segment number is ignored; the real next segment still produces a line.
        assert!(a.push(res(u32::MAX, "garbage", 1.0, true)).is_empty());
        let out = a.push(res(1, "next line", 1.5, true));
        assert_eq!(finals(&out).len(), 1, "{out:?}");
        assert_eq!(finals(&out)[0].text, "next line");
    }

    #[test]
    fn mapping_without_sent_audio_uses_source_start() {
        let a = acc();
        assert_eq!(a.map_stream_time(1.5), 11_500);
    }

    #[test]
    fn map_compaction_keeps_last_entries() {
        let mut a = acc();
        for i in 0..(ACCUMULATOR_MAP_ENTRIES as u64 + 50) {
            // every chunk discontinuous
            a.note_sent(i * 1_000, 1_600);
        }
        assert_eq!(a.sent_map.len(), ACCUMULATOR_MAP_ENTRIES);
        // Recent times still map exactly.
        let last = (ACCUMULATOR_MAP_ENTRIES as u64 + 49) as f64 * 0.1;
        assert_eq!(
            a.map_stream_time(last),
            (ACCUMULATOR_MAP_ENTRIES as u64 + 49) * 1_000
        );
    }

    #[test]
    fn duration_from_timestamps_and_words_merge_subwords() {
        let mut a = acc();
        a.note_sent(10_000, 16_000 * 3);
        let r = SherpaResult {
            text: " so the next item, ok".into(),
            tokens: vec![
                " so".into(),
                " the".into(),
                " ne".into(),
                "xt".into(),
                "▁item".into(),
                ",".into(),
                " ok".into(),
            ],
            timestamps: vec![0.1, 0.3, 0.5, 0.6, 0.8, 0.9, 1.2],
            segment: 0,
            start_time: 1.0,
            is_final: true,
        };
        let out = a.push(r);
        let l = finals(&out)[0].clone();
        assert_eq!(l.offset_ms, 11_000);
        // last timestamp 1.2 s after start → 12 200 + 300 pad → 1 500 ms
        assert_eq!(l.duration_ms, 1_500);
        let ws: Vec<&str> = l.words.iter().map(|w| w.t.as_str()).collect();
        assert_eq!(ws, vec!["so", "the", "next", "item,", "ok"]);
        assert_eq!(l.words[0].start_ms, 11_100);
        assert_eq!(l.words[0].end_ms, 11_300);
        assert_eq!(l.words[2].end_ms, 11_800);
        assert_eq!(l.words[4].end_ms, 12_400);
    }

    #[test]
    fn minimum_duration_applies() {
        let mut a = acc();
        let out = a.push(SherpaResult {
            text: "a".into(),
            tokens: vec![],
            timestamps: vec![],
            ..Default::default()
        });
        assert!(out.iter().all(|o| matches!(o, AccOutput::Partial(_))));
        let l = a.flush(false).expect("pending");
        assert_eq!(l.duration_ms, SEGMENT_MIN_DURATION_MS);
    }

    #[test]
    fn idle_timeout_flush_marks_truncated_once() {
        let mut a = acc();
        a.push(res(3, "cut off mid", 4.0, false));
        assert!(a.has_pending());
        let l = a.flush_truncated().expect("line");
        assert!(l.truncated);
        assert_eq!(l.text, "cut off mid");
        assert!(a.flush_truncated().is_none());
        assert!(!a.has_pending());
        // A late repeat of the flushed segment is ignored.
        assert!(a.push(res(3, "cut off mid", 4.0, true)).is_empty());
    }

    #[test]
    fn reconnect_renumbering_keeps_ids_counting() {
        let mut a = acc();
        a.note_sent(10_000, 16_000);
        a.push(res(0, "before", 0.0, true));
        a.push(res(1, "open", 0.5, false));
        assert!(a.flush_truncated().is_some());
        a.rebase(42_000);
        a.note_sent(42_000, 16_000);
        // Server restarts numbering at 0 on the new connection.
        let out = a.push(res(0, "after", 0.25, true));
        let l = finals(&out)[0].clone();
        assert_eq!(l.id.seq(), 2);
        assert_eq!(l.offset_ms, 42_250);
        assert_eq!(a.emitted(), 3);
    }
}
