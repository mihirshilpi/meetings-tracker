//! 20 Hz level meter for the UI (BACKEND-SPEC 1.2.10).

use mt_core::ipc::{self, Source};

pub use crate::constants::{LEVELS_BARS, LEVELS_HZ};

pub struct LevelsMeter {
    bars: std::collections::VecDeque<f32>,
    mic_acc: (f64, usize),
    system_acc: (f64, usize),
}

impl LevelsMeter {
    pub fn new() -> Self {
        todo!()
    }

    pub fn push(&mut self, source: Source, samples: &[i16]) {
        todo!()
    }

    /// Called at 20 Hz (every 50 ms). mic/system = sqrt(rms_of_window) clamped 0..1 (rms 0..0.25 -> 0..1 via
    /// sqrt(rms*4)); bars = last 24 windows of max(mic, system).
    pub fn sample(&mut self) -> ipc::Levels {
        todo!()
    }
}

impl Default for LevelsMeter {
    fn default() -> Self {
        Self::new()
    }
}
