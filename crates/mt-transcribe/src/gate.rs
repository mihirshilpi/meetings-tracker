//! RMS gate with hangover in front of the WebSocket (BACKEND-SPEC 1.3.3); optional VAD hook, no impl in v1.

pub use crate::constants::{GATE_HANGOVER_MS, GATE_RMS};

/// Optional voice-activity model (Silero) hook. No implementation in v1.
pub trait VadModel: Send + 'static {
    /// Probability of speech in a 16 kHz chunk.
    fn speech_probability(&mut self, samples: &[i16]) -> f32;
}

pub struct Gate {
    threshold: f32,
    hangover_ms: u64,
    last_send_offset_ms: Option<u64>,
    vad: Option<Box<dyn VadModel>>,
}

impl Gate {
    pub fn new() -> Self {
        Self {
            threshold: GATE_RMS,
            hangover_ms: GATE_HANGOVER_MS,
            last_send_offset_ms: None,
            vad: None,
        }
    }

    pub fn with_vad(mut self, vad: Box<dyn VadModel>) -> Self {
        self.vad = Some(vad);
        self
    }

    /// Send when `rms >= 0.001` or within `GATE_HANGOVER_MS` after the last send.
    pub fn should_send(&mut self, offset_ms: u64, samples: &[i16]) -> bool {
        todo!()
    }

    pub fn reset(&mut self) {
        self.last_send_offset_ms = None;
    }
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}
