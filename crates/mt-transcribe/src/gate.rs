//! RMS gate with hangover in front of the WebSocket (BACKEND-SPEC 1.3.3); optional VAD hook, no impl in v1.
//!
//! A chunk is sent when it is speech-like (`rms >= GATE_RMS` on the f32 scale) or when it starts within
//! `GATE_HANGOVER_MS` of the end of the last speech-like chunk. Hangover chunks do not extend the hangover, so pure
//! silence after speech is sent for exactly the hangover and then dropped.

use mt_core::audio::rms_i16;

pub use crate::constants::{GATE_HANGOVER_MS, GATE_RMS};

/// Speech probability above which a [`VadModel`] counts a chunk as speech.
pub const VAD_SPEECH_PROBABILITY: f32 = 0.5;

/// Optional voice-activity model (Silero) hook. No implementation in v1.
pub trait VadModel: Send + 'static {
    /// Probability of speech in a 16 kHz chunk.
    fn speech_probability(&mut self, samples: &[i16]) -> f32;
}

/// RMS gate (plus optional VAD) with hangover; one per audio source.
pub struct Gate {
    threshold: f32,
    hangover_ms: u64,
    /// Meeting offset at which the last speech-like chunk ended.
    last_send_offset_ms: Option<u64>,
    /// Behind a `Mutex` only so `Gate` is `Sync` (stream tasks hold it across awaits); never contended.
    vad: Option<std::sync::Mutex<Box<dyn VadModel>>>,
}

impl Gate {
    /// The v1 gate: `GATE_RMS` threshold, `GATE_HANGOVER_MS` hangover, no VAD.
    pub fn new() -> Self {
        Self {
            threshold: GATE_RMS,
            hangover_ms: GATE_HANGOVER_MS,
            last_send_offset_ms: None,
            vad: None,
        }
    }

    /// Adds a VAD model: a chunk is speech when the RMS gate opens **and** the model agrees.
    pub fn with_vad(mut self, vad: Box<dyn VadModel>) -> Self {
        self.vad = Some(std::sync::Mutex::new(vad));
        self
    }

    /// Whether this chunk is speech-like on its own (no hangover).
    pub fn is_speech(&mut self, samples: &[i16]) -> bool {
        if samples.is_empty() || rms_i16(samples) < self.threshold {
            return false;
        }
        match self.vad.as_mut() {
            Some(vad) => {
                // `get_mut` needs no locking; a poisoned VAD (it panicked earlier) falls back to RMS only.
                match vad.get_mut() {
                    Ok(v) => v.speech_probability(samples) >= VAD_SPEECH_PROBABILITY,
                    Err(_) => true,
                }
            }
            None => true,
        }
    }

    /// Send when `rms >= 0.001` or within `GATE_HANGOVER_MS` after the last send.
    ///
    /// `offset_ms` is the meeting offset of the chunk's first sample (16 kHz).
    pub fn should_send(&mut self, offset_ms: u64, samples: &[i16]) -> bool {
        self.classify(offset_ms, samples).0
    }

    /// `(send, speech)` for one chunk: `send` as [`Gate::should_send`], `speech` as [`Gate::is_speech`], with the
    /// VAD stepped once. The offline chunker cuts on `speech`, so the hangover does not delay the cut.
    pub fn classify(&mut self, offset_ms: u64, samples: &[i16]) -> (bool, bool) {
        if self.is_speech(samples) {
            let dur = samples_to_ms(samples.len());
            self.last_send_offset_ms = Some(offset_ms.saturating_add(dur));
            return (true, true);
        }
        let send = match self.last_send_offset_ms {
            Some(end) => offset_ms < end.saturating_add(self.hangover_ms),
            None => false,
        };
        (send, false)
    }

    /// Forgets the last speech chunk (stream reconnect or source restart).
    pub fn reset(&mut self) {
        self.last_send_offset_ms = None;
    }
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}

/// Duration of `n` samples at 16 kHz in whole milliseconds.
pub(crate) fn samples_to_ms(n: usize) -> u64 {
    (n as u64).saturating_mul(1_000) / 16_000
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 100 ms chunk with the given f32-scale amplitude (square wave so RMS == amplitude).
    fn chunk(amp: f32) -> Vec<i16> {
        let v = (amp * 32_768.0) as i16;
        (0..1_600)
            .map(|i| if i % 2 == 0 { v } else { -v })
            .collect()
    }

    #[test]
    fn pure_silence_is_never_sent() {
        let mut g = Gate::new();
        for i in 0..50 {
            assert!(!g.should_send(i * 100, &chunk(0.0)));
        }
        assert!(!g.should_send(0, &[]));
    }

    #[test]
    fn threshold_is_inclusive_at_gate_rms() {
        let mut g = Gate::new();
        assert!(!g.should_send(0, &chunk(0.0005)));
        assert!(g.should_send(100, &chunk(0.002)));
    }

    #[test]
    fn hangover_carries_800_ms_then_closes() {
        let mut g = Gate::new();
        assert!(g.should_send(0, &chunk(0.1))); // speech 0..100
        let sent: Vec<bool> = (1..=12)
            .map(|i| g.should_send(i * 100, &chunk(0.0)))
            .collect();
        // Chunks starting at 100..=800 are inside the hangover (end 100 + 800 = 900); 900 and later are not.
        assert_eq!(sent.iter().filter(|s| **s).count(), 8);
        assert!(sent[..8].iter().all(|s| *s));
        assert!(sent[8..].iter().all(|s| !*s));
    }

    #[test]
    fn speech_renews_hangover_and_reset_forgets() {
        let mut g = Gate::new();
        assert!(g.should_send(0, &chunk(0.1)));
        assert!(g.should_send(500, &chunk(0.0)));
        assert!(g.should_send(600, &chunk(0.1))); // ends 700
        assert!(g.should_send(1_400, &chunk(0.0)));
        assert!(!g.should_send(1_500, &chunk(0.0)));
        g.reset();
        assert!(!g.should_send(1_500, &chunk(0.0)));
    }

    struct Never;
    impl VadModel for Never {
        fn speech_probability(&mut self, _: &[i16]) -> f32 {
            0.0
        }
    }

    #[test]
    fn vad_can_veto_loud_non_speech() {
        let mut g = Gate::new().with_vad(Box::new(Never));
        assert!(!g.should_send(0, &chunk(0.5)));
    }
}
