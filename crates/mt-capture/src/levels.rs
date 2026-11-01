//! 20 Hz level meter for the UI (BACKEND-SPEC 1.2.10).
//!
//! `push` accumulates squared samples per source; `sample` (called every 50 ms) turns the window into
//! `level = min(1, sqrt(4 * rms))` and appends `max(mic, system)` to a ring of 24 bars. Audio arrives in 100 ms
//! chunks while sampling runs at 20 Hz, so a window without new samples holds the previous level with a decay
//! instead of flickering to zero.

use std::collections::VecDeque;

use mt_core::ipc::{self, Source};

pub use crate::constants::{LEVELS_BARS, LEVELS_HZ};
use crate::pcm::sum_squares;

/// Per-window decay applied when a source delivered nothing in the window.
const HOLD_DECAY: f32 = 0.7;

/// The live levels of one recording.
pub struct LevelsMeter {
    bars: VecDeque<f32>,
    mic_acc: (f64, usize),
    system_acc: (f64, usize),
    last_mic: f32,
    last_system: f32,
}

impl LevelsMeter {
    /// Silent meter with 24 zero bars.
    pub fn new() -> Self {
        Self {
            bars: std::iter::repeat_n(0.0, LEVELS_BARS).collect(),
            mic_acc: (0.0, 0),
            system_acc: (0.0, 0),
            last_mic: 0.0,
            last_system: 0.0,
        }
    }

    /// Adds samples of one source to the current window.
    pub fn push(&mut self, source: Source, samples: &[i16]) {
        let acc = match source {
            Source::Mic => &mut self.mic_acc,
            Source::System => &mut self.system_acc,
        };
        acc.0 += sum_squares(samples);
        acc.1 += samples.len();
    }

    /// Called at 20 Hz (every 50 ms). mic/system = sqrt(rms_of_window) clamped 0..1 (rms 0..0.25 -> 0..1 via
    /// sqrt(rms*4)); bars = last 24 windows of max(mic, system).
    pub fn sample(&mut self) -> ipc::Levels {
        let mic = window_level(std::mem::take(&mut self.mic_acc), self.last_mic);
        let system = window_level(std::mem::take(&mut self.system_acc), self.last_system);
        self.last_mic = mic;
        self.last_system = system;
        if self.bars.len() >= LEVELS_BARS {
            self.bars.pop_front();
        }
        self.bars.push_back(mic.max(system));
        ipc::Levels {
            mic,
            system,
            bars: self.bars.iter().copied().collect(),
        }
    }
}

fn window_level((sum, n): (f64, usize), previous: f32) -> f32 {
    if n == 0 {
        let held = previous * HOLD_DECAY;
        return if held < 1e-3 { 0.0 } else { held };
    }
    let rms = (sum / n as f64).sqrt() as f32;
    (rms * 4.0).sqrt().clamp(0.0, 1.0)
}

impl Default for LevelsMeter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(amplitude: i16, n: usize) -> Vec<i16> {
        (0..n)
            .map(|i| if i % 2 == 0 { amplitude } else { -amplitude })
            .collect()
    }

    #[test]
    fn always_24_bars_in_range() {
        let mut m = LevelsMeter::new();
        let l = m.sample();
        assert_eq!(l.bars.len(), LEVELS_BARS);
        assert!(l.bars.iter().all(|b| *b == 0.0));
        for i in 0..100 {
            m.push(Source::Mic, &square((i * 300) as i16, 800));
            m.push(Source::System, &square(i16::MAX, 800));
            let l = m.sample();
            assert_eq!(l.bars.len(), LEVELS_BARS);
            assert!(l.bars.iter().all(|b| (0.0..=1.0).contains(b)));
            assert!((0.0..=1.0).contains(&l.mic) && (0.0..=1.0).contains(&l.system));
        }
    }

    #[test]
    fn formula_sqrt_of_four_rms() {
        let mut m = LevelsMeter::new();
        // rms 0.0625 → sqrt(0.25) = 0.5
        m.push(Source::System, &square(2048, 1600));
        let l = m.sample();
        assert!((l.system - 0.5).abs() < 1e-3, "{}", l.system);
        assert_eq!(l.mic, 0.0);
        assert!((l.bars[LEVELS_BARS - 1] - 0.5).abs() < 1e-3);
        // rms ≥ 0.25 saturates.
        m.push(Source::Mic, &square(16_384, 100));
        assert_eq!(m.sample().mic, 1.0);
    }

    #[test]
    fn twenty_hz_decimation_one_bar_per_sample() {
        // 1 s of 100 ms chunks against 20 samples: one bar per sample, empty windows decay instead of dropping.
        let mut m = LevelsMeter::new();
        let mut bars = Vec::new();
        for tick in 0..LEVELS_HZ as usize {
            if tick % 2 == 0 {
                m.push(Source::System, &square(2048, 1600));
            }
            bars.push(*m.sample().bars.last().expect("bar"));
        }
        assert_eq!(bars.len(), 20);
        for pair in bars.chunks(2) {
            assert!((pair[0] - 0.5).abs() < 1e-3);
            assert!(
                pair[1] > 0.3 && pair[1] < pair[0],
                "held with decay: {pair:?}"
            );
        }
        // The ring keeps only the last 24.
        for _ in 0..30 {
            m.sample();
        }
        assert_eq!(m.sample().bars.len(), LEVELS_BARS);
    }

    #[test]
    fn decays_to_zero_without_audio() {
        let mut m = LevelsMeter::new();
        m.push(Source::Mic, &square(8000, 1600));
        assert!(m.sample().mic > 0.0);
        let mut last = 1.0;
        for _ in 0..40 {
            last = m.sample().mic;
        }
        assert_eq!(last, 0.0);
    }
}
