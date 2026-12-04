//! Acoustic echo cancellation for the microphone stream (docs/ECHO-CANCELLATION.md).
//!
//! On laptop speakers the microphone hears the remote side of the call, and that audio was transcribed a second
//! time as "Me". [`EchoCanceller`] removes it before transcription: the system-audio tap is the reference ("what
//! the speakers played"), the microphone is the capture, and WebRTC's AEC3 (pure Rust port, crate `sonora`)
//! subtracts the one from the other.
//!
//! Both streams are stamped on the meeting clock by the session, so they are aligned by sample position instead of
//! arrival order. AEC3 only cancels echo that arrives *after* its reference, and the two capture paths have
//! different, drifting latencies. The microphone is therefore held back by [`ECHO_LOOKAHEAD_MS`] and paired with
//! reference audio that far ahead of it, which keeps the delay AEC3 sees positive (true delay + lookahead) and well
//! inside the range its delay estimator covers. Holding back only delays delivery: every chunk keeps the meeting
//! offset and the length it arrived with.
//!
//! This module is pure (no I/O, no clock): the session drives it from one task and passes the time in. Two clocks
//! appear in the API. `start` is a position on the meeting clock in samples (what the audio is about); `now_ms` is
//! the time of the call itself in milliseconds on any monotonic clock (how long something has waited).

use std::collections::VecDeque;

use sonora::config::EchoCanceller as Aec3;
use sonora::{AudioProcessing, Config, StreamConfig};

use crate::constants::TAP_SAMPLE_RATE;

/// Sample rate of both streams.
const RATE: u64 = TAP_SAMPLE_RATE as u64;
/// AEC3 works on 10 ms frames.
const FRAME: usize = (TAP_SAMPLE_RATE / 100) as usize;

/// The microphone is paired with reference audio this far ahead of it on the meeting clock (see the module docs).
pub const ECHO_LOOKAHEAD_MS: u64 = 150;
/// A microphone chunk waits at most this long for its reference before it is processed against silence.
pub const ECHO_MAX_HOLD_MS: u64 = 500;
/// Without reference audio for this long the system stream counts as down and the microphone is not held at all.
pub const ECHO_REFERENCE_STALE_MS: u64 = 1_000;
/// Reference audio kept behind the newest sample (covers the hold plus scheduling jitter).
const REFERENCE_KEEP_MS: u64 = 3_000;
/// A hole in the reference longer than this restarts the reference buffer instead of being filled with silence.
const REFERENCE_MAX_GAP_MS: u64 = 2_000;

const fn ms_to_samples(ms: u64) -> u64 {
    ms * RATE / 1_000
}

/// Whether to cancel echo in the microphone stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EchoCancellation {
    /// On unless the output device is known to be headphones (checked again while recording).
    #[default]
    Auto,
    /// Always on.
    On,
    /// Always off: the microphone is passed through untouched.
    Off,
}

impl EchoCancellation {
    /// Environment variable overriding the mode (`auto`, `on`, `off`); for troubleshooting.
    pub const ENV: &'static str = "MT_ECHO_CANCELLATION";

    /// [`EchoCancellation::Auto`] unless [`EchoCancellation::ENV`] says otherwise.
    pub fn from_env() -> Self {
        std::env::var(Self::ENV)
            .ok()
            .and_then(|v| Self::parse(&v))
            .unwrap_or_default()
    }

    fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "on" | "1" | "true" => Some(Self::On),
            "off" | "0" | "false" => Some(Self::Off),
            _ => None,
        }
    }

    /// Whether the canceller should run for this output route.
    pub fn enabled_for(self, route: crate::output_route::OutputRoute) -> bool {
        match self {
            Self::On => true,
            Self::Off => false,
            // Unknown routes (USB, virtual devices) get cancellation: AEC3 backs off by itself when the
            // microphone carries no echo, while a missed speaker would bring the duplicated transcript back.
            Self::Auto => route != crate::output_route::OutputRoute::Headphones,
        }
    }
}

/// One microphone chunk, cleaned or (cancellation off) as it arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MicChunk {
    /// Position of the first sample on the meeting clock, in samples.
    pub start: u64,
    /// 16 kHz mono.
    pub samples: Vec<i16>,
}

impl MicChunk {
    fn end(&self) -> u64 {
        self.start + self.samples.len() as u64
    }
}

/// Counters for the log line at the end of a meeting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EchoStats {
    /// Microphone samples that went through AEC3.
    pub processed_samples: u64,
    /// Microphone samples passed through untouched (cancellation off).
    pub bypassed_samples: u64,
    /// Microphone samples processed after waiting [`ECHO_MAX_HOLD_MS`] without reference audio.
    pub timed_out_samples: u64,
}

/// Reference audio addressed by meeting-clock sample position; holes read as silence.
#[derive(Debug, Default)]
struct ReferenceBuffer {
    /// Position of `buf[0]`.
    base: u64,
    buf: VecDeque<i16>,
}

impl ReferenceBuffer {
    fn end(&self) -> u64 {
        self.base + self.buf.len() as u64
    }

    fn push(&mut self, start: u64, samples: &[i16]) {
        let end = self.end();
        if self.buf.is_empty() || start > end + ms_to_samples(REFERENCE_MAX_GAP_MS) {
            self.buf.clear();
            self.base = start;
        } else if start > end {
            self.buf
                .extend(std::iter::repeat_n(0, (start - end) as usize));
        }
        // The session's clock never goes back; an overlap would mean a caller bug, so the earlier audio wins.
        let skip = (self.end().saturating_sub(start) as usize).min(samples.len());
        self.buf.extend(&samples[skip..]);
        let keep = ms_to_samples(REFERENCE_KEEP_MS) as usize;
        if self.buf.len() > keep {
            let drop = self.buf.len() - keep;
            self.buf.drain(..drop);
            self.base += drop as u64;
        }
    }

    /// Fills `out` with the samples at `[start, start + out.len())`.
    fn read(&self, start: u64, out: &mut [i16]) {
        for (i, o) in out.iter_mut().enumerate() {
            let pos = start + i as u64;
            *o = pos
                .checked_sub(self.base)
                .and_then(|idx| self.buf.get(idx as usize).copied())
                .unwrap_or(0);
        }
    }
}

/// Removes the speakers' audio from the microphone stream. See the module docs.
pub struct EchoCanceller {
    apm: AudioProcessing,
    reference: ReferenceBuffer,
    /// Chunks waiting for their reference, oldest first, with their arrival time.
    held: VecDeque<(u64, MicChunk)>,
    /// When reference audio last arrived.
    reference_seen_ms: Option<u64>,
    enabled: bool,
    stats: EchoStats,
}

impl std::fmt::Debug for EchoCanceller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EchoCanceller")
            .field("enabled", &self.enabled)
            .field("held", &self.held.len())
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl EchoCanceller {
    /// A canceller that is on or off (see [`EchoCanceller::set_enabled`]).
    pub fn new(enabled: bool) -> Self {
        Self {
            apm: build_apm(),
            reference: ReferenceBuffer::default(),
            held: VecDeque::new(),
            reference_seen_ms: None,
            enabled,
            stats: EchoStats::default(),
        }
    }

    /// Whether microphone audio is being cleaned.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Turns cancellation on or off. Chunks already held are released by the next [`EchoCanceller::drain`] under
    /// the new setting; turning it on starts from a fresh AEC3 state.
    pub fn set_enabled(&mut self, enabled: bool) {
        if enabled && !self.enabled {
            self.apm = build_apm();
        }
        self.enabled = enabled;
    }

    /// Counters so far.
    pub fn stats(&self) -> EchoStats {
        self.stats
    }

    /// System audio (what the speakers play), starting at meeting-clock sample `start`.
    pub fn push_reference(&mut self, now_ms: u64, start: u64, samples: &[i16]) {
        if !samples.is_empty() {
            self.reference.push(start, samples);
            self.reference_seen_ms = Some(now_ms);
        }
    }

    /// A microphone chunk starting at meeting-clock sample `start`. It comes back from [`EchoCanceller::drain`].
    pub fn push_mic(&mut self, now_ms: u64, start: u64, samples: Vec<i16>) {
        if !samples.is_empty() {
            self.held.push_back((now_ms, MicChunk { start, samples }));
        }
    }

    /// Releases, in order, every held chunk that is ready: its reference has arrived, it waited
    /// [`ECHO_MAX_HOLD_MS`], the system stream is down, or cancellation is off.
    pub fn drain(&mut self, now_ms: u64, out: &mut Vec<MicChunk>) {
        let lookahead = ms_to_samples(ECHO_LOOKAHEAD_MS);
        let reference_live = self
            .reference_seen_ms
            .is_some_and(|seen| now_ms.saturating_sub(seen) < ECHO_REFERENCE_STALE_MS);
        while let Some((arrived_ms, front)) = self.held.front() {
            let have_reference = self.reference.end() >= front.end() + lookahead;
            let timed_out = now_ms.saturating_sub(*arrived_ms) >= ECHO_MAX_HOLD_MS;
            if self.enabled && reference_live && !have_reference && !timed_out {
                break;
            }
            let Some((_, chunk)) = self.held.pop_front() else {
                break;
            };
            let chunk = self.finish(chunk, self.enabled && reference_live && !have_reference);
            out.push(chunk);
        }
    }

    /// Releases everything that is still held (end of the meeting).
    pub fn flush(&mut self, out: &mut Vec<MicChunk>) {
        self.drain(u64::MAX, out);
    }

    fn finish(&mut self, mut chunk: MicChunk, timed_out: bool) -> MicChunk {
        let n = chunk.samples.len() as u64;
        if !self.enabled {
            self.stats.bypassed_samples += n;
            return chunk;
        }
        self.stats.processed_samples += n;
        if timed_out {
            self.stats.timed_out_samples += n;
        }
        let lookahead = ms_to_samples(ECHO_LOOKAHEAD_MS);
        let mut render = [0i16; FRAME];
        let mut scratch = [0i16; FRAME];
        let mut capture = [0i16; FRAME];
        let mut cleaned = [0i16; FRAME];
        let mut pos = chunk.start;
        for frame in chunk.samples.chunks_mut(FRAME) {
            // Chunks are 100 ms, so a short last frame is rare; it is padded with silence.
            capture.fill(0);
            capture[..frame.len()].copy_from_slice(frame);
            self.reference.read(pos + lookahead, &mut render);
            let ok = self.apm.process_render_i16(&render, &mut scratch).is_ok()
                && self.apm.process_capture_i16(&capture, &mut cleaned).is_ok();
            if ok {
                frame.copy_from_slice(&cleaned[..frame.len()]);
            }
            pos += frame.len() as u64;
        }
        chunk
    }
}

fn build_apm() -> AudioProcessing {
    let stream = StreamConfig::new(TAP_SAMPLE_RATE, 1);
    AudioProcessing::builder()
        .config(Config {
            echo_canceller: Some(Aec3::default()),
            ..Default::default()
        })
        .capture_config(stream)
        .render_config(stream)
        .build()
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::output_route::OutputRoute;

    const CHUNK: usize = 1_600;

    /// Deterministic speech-band noise with syllable-like bursts: wideband enough for AEC3 to adapt on.
    fn voice(seed: u64, len: usize) -> Vec<i16> {
        let mut state = seed | 1;
        let mut low = 0.0f64;
        (0..len)
            .map(|i| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let white = (state % 2_001) as f64 / 1_000.0 - 1.0;
                low += 0.35 * (white - low);
                let t = i as f64 / RATE as f64;
                let envelope = 0.55 + 0.45 * (2.0 * std::f64::consts::PI * 3.1 * t).sin();
                (low * envelope * 9_000.0) as i16
            })
            .collect()
    }

    /// What a microphone `delay` samples away from the speakers hears of `far`: direct path plus reflections.
    fn echo_of(far: &[i16], delay: usize) -> Vec<f64> {
        const TAPS: [(usize, f64); 5] = [
            (0, 0.5),
            (37, 0.22),
            (113, -0.15),
            (410, 0.1),
            (1_290, 0.05),
        ];
        (0..far.len())
            .map(|i| {
                TAPS.iter()
                    .filter_map(|(t, g)| i.checked_sub(delay + t).map(|j| f64::from(far[j]) * g))
                    .sum()
            })
            .collect()
    }

    fn mix(parts: &[&[f64]]) -> Vec<i16> {
        (0..parts[0].len())
            .map(|i| {
                parts
                    .iter()
                    .map(|p| p[i])
                    .sum::<f64>()
                    .clamp(-32_768.0, 32_767.0) as i16
            })
            .collect()
    }

    fn rms(x: &[i16]) -> f64 {
        (x.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    fn db(a: f64, b: f64) -> f64 {
        20.0 * ((a + 1e-9) / (b + 1e-9)).log10()
    }

    fn secs(a: f64, b: f64) -> std::ops::Range<usize> {
        (a * RATE as f64) as usize..(b * RATE as f64) as usize
    }

    /// Feeds both streams the way the session does (100 ms chunks, the reference `ref_late` chunks behind the
    /// microphone) and returns the cleaned microphone as one contiguous signal.
    fn run(aec: &mut EchoCanceller, far: &[i16], mic: &[i16], ref_late: usize) -> Vec<i16> {
        let mut out = Vec::new();
        let chunks = mic.len() / CHUNK;
        for k in 0..chunks + ref_late {
            let now_ms = (k as u64 + 1) * 100;
            if k < chunks {
                let a = k * CHUNK;
                aec.push_mic(now_ms, a as u64, mic[a..a + CHUNK].to_vec());
            }
            if let Some(r) = k.checked_sub(ref_late).filter(|r| *r < chunks) {
                let a = r * CHUNK;
                aec.push_reference(now_ms, a as u64, &far[a..a + CHUNK]);
            }
            aec.drain(now_ms, &mut out);
        }
        aec.flush(&mut out);
        let mut joined = Vec::with_capacity(mic.len());
        for c in out {
            assert_eq!(
                c.start as usize,
                joined.len(),
                "chunks stay in order and contiguous"
            );
            joined.extend(c.samples);
        }
        joined
    }

    #[test]
    fn removes_the_speakers_from_the_mic() {
        let far = voice(7, 20 * RATE as usize);
        // 0 ms: the mic path is no later than the tap; 60 ms: a typical speaker-to-mic delay; 250 ms: a slow output.
        for delay_ms in [0u64, 60, 250] {
            let echo = echo_of(&far, ms_to_samples(delay_ms) as usize);
            let mic = mix(&[&echo]);
            let mut aec = EchoCanceller::new(true);
            let out = run(&mut aec, &far, &mic, 0);
            assert_eq!(out.len(), mic.len());
            let erle = db(rms(&mic[secs(6.0, 20.0)]), rms(&out[secs(6.0, 20.0)]));
            assert!(
                erle > 25.0,
                "delay {delay_ms} ms: echo reduced by only {erle:.1} dB"
            );
        }
    }

    #[test]
    fn cancels_when_the_reference_arrives_after_the_mic() {
        // The tap helper delivers 300 ms behind the microphone; the hold absorbs it.
        let far = voice(7, 20 * RATE as usize);
        let mic = mix(&[&echo_of(&far, 800)]);
        let mut aec = EchoCanceller::new(true);
        let out = run(&mut aec, &far, &mic, 3);
        let erle = db(rms(&mic[secs(6.0, 20.0)]), rms(&out[secs(6.0, 20.0)]));
        assert!(erle > 25.0, "echo reduced by only {erle:.1} dB");
        assert_eq!(aec.stats().timed_out_samples, 0);
    }

    #[test]
    fn keeps_my_own_voice() {
        let n = 20 * RATE as usize;
        let far = voice(7, n);
        let me: Vec<f64> = voice(99, n)
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if secs(10.0, 16.0).contains(&i) {
                    f64::from(*s)
                } else {
                    0.0
                }
            })
            .collect();
        let echo = echo_of(&far, 960);
        let mic = mix(&[&echo, &me]);
        let mine = mix(&[&me]);
        let mut aec = EchoCanceller::new(true);
        let out = run(&mut aec, &far, &mic, 0);
        // While both sides talk, my voice survives (within 6 dB) ...
        let kept = db(rms(&out[secs(10.5, 16.0)]), rms(&mine[secs(10.5, 16.0)]));
        assert!(
            kept > -6.0 && kept < 3.0,
            "own voice changed by {kept:.1} dB"
        );
        // ... and once I stop, the remote side is gone again.
        let erle = db(rms(&mic[secs(17.0, 20.0)]), rms(&out[secs(17.0, 20.0)]));
        assert!(
            erle > 25.0,
            "echo reduced by only {erle:.1} dB after double talk"
        );
    }

    #[test]
    fn mic_without_echo_is_left_intact() {
        // Headphones that were not recognised: the reference plays, the mic hears only me.
        let n = 12 * RATE as usize;
        let far = voice(7, n);
        let me = voice(99, n);
        let mut aec = EchoCanceller::new(true);
        let out = run(&mut aec, &far, &me, 0);
        let kept = db(rms(&out[secs(4.0, 12.0)]), rms(&me[secs(4.0, 12.0)]));
        assert!(
            kept > -3.0 && kept < 1.0,
            "own voice changed by {kept:.1} dB"
        );
    }

    #[test]
    fn disabled_passes_chunks_through_untouched_and_at_once() {
        let mut aec = EchoCanceller::new(false);
        let mic = voice(3, CHUNK);
        aec.push_mic(400, 4_800, mic.clone());
        let mut out = Vec::new();
        aec.drain(400, &mut out);
        assert_eq!(
            out,
            vec![MicChunk {
                start: 4_800,
                samples: mic
            }]
        );
        assert_eq!(aec.stats().bypassed_samples, CHUNK as u64);
    }

    #[test]
    fn holds_until_the_reference_covers_the_lookahead() {
        let mut aec = EchoCanceller::new(true);
        let mut out = Vec::new();
        aec.push_mic(100, 0, vec![1; CHUNK]);
        aec.push_reference(100, 0, &vec![0; CHUNK]);
        aec.drain(100, &mut out);
        assert!(
            out.is_empty(),
            "reference ends at 100 ms, the chunk needs it up to 250 ms"
        );
        aec.push_reference(200, CHUNK as u64, &vec![0; 2 * CHUNK]);
        aec.drain(200, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].start, out[0].samples.len()), (0, CHUNK));
        assert_eq!(aec.stats().timed_out_samples, 0);
    }

    #[test]
    fn a_late_reference_costs_at_most_the_hold() {
        let mut aec = EchoCanceller::new(true);
        let mut out = Vec::new();
        aec.push_reference(90, 0, &vec![0; 160]);
        aec.push_mic(100, 0, vec![5; CHUNK]);
        aec.drain(100 + ECHO_MAX_HOLD_MS - 1, &mut out);
        assert!(out.is_empty());
        aec.push_reference(100 + ECHO_MAX_HOLD_MS, 160, &vec![0; 160]);
        aec.drain(100 + ECHO_MAX_HOLD_MS, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(aec.stats().timed_out_samples, CHUNK as u64);
    }

    #[test]
    fn without_system_audio_the_mic_is_not_held() {
        // System audio is off (no screen permission), or the tap died a while ago.
        let mut aec = EchoCanceller::new(true);
        let mut out = Vec::new();
        aec.push_mic(100, 0, vec![5; CHUNK]);
        aec.drain(100, &mut out);
        assert_eq!(out.len(), 1, "no reference ever arrived");
        aec.push_reference(200, 0, &vec![0; CHUNK]);
        aec.push_mic(200 + ECHO_REFERENCE_STALE_MS, 8_000, vec![5; CHUNK]);
        aec.drain(200 + ECHO_REFERENCE_STALE_MS, &mut out);
        assert_eq!(out.len(), 2, "the reference went stale");
        assert_eq!(aec.stats().timed_out_samples, 0);
    }

    #[test]
    fn odd_chunk_lengths_keep_their_length_and_position() {
        let mut aec = EchoCanceller::new(true);
        let mut out = Vec::new();
        aec.push_mic(0, 100, vec![9; 1_234]);
        aec.push_mic(0, 5_000, vec![9; 77]);
        aec.flush(&mut out);
        let shape: Vec<(u64, usize)> = out.iter().map(|c| (c.start, c.samples.len())).collect();
        assert_eq!(shape, vec![(100, 1_234), (5_000, 77)]);
    }

    #[test]
    fn reference_holes_read_as_silence_and_old_audio_is_dropped() {
        let mut r = ReferenceBuffer::default();
        r.push(100, &[1, 2, 3]);
        r.push(105, &[6, 7]);
        let mut got = [9i16; 9];
        r.read(99, &mut got);
        assert_eq!(got, [0, 1, 2, 3, 0, 0, 6, 7, 0]);
        // An overlap keeps what is already there.
        r.push(106, &[70, 8]);
        let mut got = [0i16; 3];
        r.read(105, &mut got);
        assert_eq!(got, [6, 7, 8]);
        // Only the last few seconds are kept.
        let keep = ms_to_samples(REFERENCE_KEEP_MS);
        r.push(108, &vec![4; 2 * keep as usize]);
        assert_eq!(r.buf.len() as u64, keep);
        assert_eq!(r.end(), 108 + 2 * keep);
        // A long hole restarts the buffer instead of filling it.
        let far = r.end() + ms_to_samples(REFERENCE_MAX_GAP_MS) + 1;
        r.push(far, &[5]);
        assert_eq!((r.base, r.buf.len()), (far, 1));
    }

    #[test]
    fn mode_follows_the_output_route() {
        use EchoCancellation::{Auto, Off, On};
        assert!(Auto.enabled_for(OutputRoute::Speakers));
        assert!(Auto.enabled_for(OutputRoute::Unknown));
        assert!(!Auto.enabled_for(OutputRoute::Headphones));
        assert!(On.enabled_for(OutputRoute::Headphones));
        assert!(!Off.enabled_for(OutputRoute::Speakers));
        assert_eq!(EchoCancellation::parse(" OFF "), Some(Off));
        assert_eq!(EchoCancellation::parse("on"), Some(On));
        assert_eq!(EchoCancellation::parse("auto"), Some(Auto));
        assert_eq!(EchoCancellation::parse("maybe"), None);
    }
}
