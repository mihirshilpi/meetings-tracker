//! Audio activity monitor, port of `meetingAudioActivityMonitor.js` (BACKEND-SPEC 1.2.7).
//!
//! Energy based and timer free: `record_chunk` flags a channel once a chunk's RMS crosses its threshold (OpenWhispr
//! values: mic 0.006, system 0.004), and the 1 s `tick` turns the flag into `last_active_at`; a channel stays active
//! for its tail (mic 2 s, system 1 s). Activity is judged from sample energy, never chunk arrival, because the tap
//! streams digital zeros during silence.

use std::time::{Duration, Instant};

use mt_core::ipc::Source;

use crate::pcm::rms_i16;

pub use crate::constants::{
    ACTIVITY_MIC_RMS, ACTIVITY_MIC_TAIL_MS, ACTIVITY_SYSTEM_RMS, ACTIVITY_SYSTEM_TAIL_MS,
};

/// Activity state of one channel.
#[derive(Debug)]
pub struct ChannelActivity {
    threshold: f32,
    tail_ms: u64,
    pending: bool,
    last_active_at: Option<Instant>,
    active: bool,
}

impl ChannelActivity {
    /// A channel with an RMS `threshold` (0..1 full scale) and a hangover of `tail_ms`.
    pub fn new(threshold: f32, tail_ms: u64) -> Self {
        Self {
            threshold,
            tail_ms,
            pending: false,
            last_active_at: None,
            active: false,
        }
    }

    /// Active as of the last tick.
    pub fn is_active(&self) -> bool {
        self.active
    }

    fn record(&mut self, samples: &[i16]) {
        if self.pending || samples.is_empty() {
            return;
        }
        if rms_i16(samples) >= self.threshold {
            self.pending = true;
        }
    }

    fn tick(&mut self, now: Instant) -> bool {
        if std::mem::take(&mut self.pending) {
            self.last_active_at = Some(now);
        }
        let active = self.last_active_at.is_some_and(|t| {
            now.saturating_duration_since(t) < Duration::from_millis(self.tail_ms)
        });
        let changed = active != self.active;
        self.active = active;
        changed
    }

    fn reset(&mut self) {
        self.pending = false;
        self.last_active_at = None;
        self.active = false;
    }
}

/// Both channels of one meeting.
#[derive(Debug)]
pub struct ActivityMonitor {
    /// The user's microphone.
    pub mic: ChannelActivity,
    /// The system-audio tap.
    pub system: ChannelActivity,
}

/// What auto-end sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activity {
    /// Someone is talking into our mic.
    pub mic_active: bool,
    /// Remote audio is playing.
    pub system_active: bool,
}

impl ActivityMonitor {
    /// mic: 0.006 / tail 2000; system: 0.004 / tail 1000.
    pub fn new() -> Self {
        Self {
            mic: ChannelActivity::new(ACTIVITY_MIC_RMS, ACTIVITY_MIC_TAIL_MS),
            system: ChannelActivity::new(ACTIVITY_SYSTEM_RMS, ACTIVITY_SYSTEM_TAIL_MS),
        }
    }

    /// Sets pending once per tick when rms >= threshold (skips RMS once pending).
    pub fn record_chunk(&mut self, source: Source, samples: &[i16]) {
        match source {
            Source::Mic => self.mic.record(samples),
            Source::System => self.system.record(samples),
        }
    }

    /// Some on change only.
    pub fn tick(&mut self, now: Instant) -> Option<Activity> {
        let mic = self.mic.tick(now);
        let system = self.system.tick(now);
        (mic || system).then(|| self.current())
    }

    /// Back to inactive with no pending energy.
    pub fn reset(&mut self) {
        self.mic.reset();
        self.system.reset();
    }

    /// The state as of the last tick.
    pub fn current(&self) -> Activity {
        Activity {
            mic_active: self.mic.active,
            system_active: self.system.active,
        }
    }
}

impl Default for ActivityMonitor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rms: f32) -> Vec<i16> {
        // Square wave: RMS equals amplitude.
        let a = (rms * 32768.0).round() as i16;
        (0..1600).map(|i| if i % 2 == 0 { a } else { -a }).collect()
    }

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn thresholds_match_openwhispr() {
        let t0 = Instant::now();
        let mut m = ActivityMonitor::new();
        m.record_chunk(Source::Mic, &tone(0.005));
        m.record_chunk(Source::System, &tone(0.0035));
        assert_eq!(m.tick(t0), None);
        m.record_chunk(Source::Mic, &tone(0.0065));
        assert_eq!(
            m.tick(t0 + ms(1000)),
            Some(Activity {
                mic_active: true,
                system_active: false
            })
        );
        m.record_chunk(Source::System, &tone(0.0045));
        assert_eq!(
            m.tick(t0 + ms(2000)),
            Some(Activity {
                mic_active: true,
                system_active: true
            })
        );
    }

    #[test]
    fn tails_hold_activity() {
        let t0 = Instant::now();
        let mut m = ActivityMonitor::new();
        m.record_chunk(Source::Mic, &tone(0.1));
        m.record_chunk(Source::System, &tone(0.1));
        assert!(m.tick(t0).is_some());
        // System tail 1 s: inactive at +1 s; mic tail 2 s: still active.
        assert_eq!(
            m.tick(t0 + ms(1000)),
            Some(Activity {
                mic_active: true,
                system_active: false
            })
        );
        assert_eq!(m.tick(t0 + ms(1500)), None);
        assert_eq!(
            m.tick(t0 + ms(2000)),
            Some(Activity {
                mic_active: false,
                system_active: false
            })
        );
        assert_eq!(m.tick(t0 + ms(3000)), None);
    }

    #[test]
    fn pending_is_once_per_tick_and_silence_never_counts() {
        let t0 = Instant::now();
        let mut m = ActivityMonitor::new();
        for _ in 0..50 {
            m.record_chunk(Source::System, &[0; 1600]);
        }
        assert_eq!(m.tick(t0), None);
        m.record_chunk(Source::System, &tone(0.2));
        m.record_chunk(Source::System, &[0; 1600]);
        assert!(m.system.pending);
        assert!(m.tick(t0 + ms(100)).is_some());
        assert!(!m.system.pending);
    }

    #[test]
    fn synthetic_speech_envelope() {
        // 1 s ticks; speech for 3 s, pause 0.5 s (bridged by the tail), silence afterwards.
        let t0 = Instant::now();
        let mut m = ActivityMonitor::new();
        let envelope = [0.05, 0.08, 0.02, 0.0, 0.0, 0.0];
        let mut states = Vec::new();
        for (i, rms) in envelope.iter().enumerate() {
            m.record_chunk(Source::System, &tone(*rms));
            m.tick(t0 + ms(i as u64 * 1000));
            states.push(m.current().system_active);
        }
        assert_eq!(states, [true, true, true, false, false, false]);
    }

    #[test]
    fn reset_clears_everything() {
        let t0 = Instant::now();
        let mut m = ActivityMonitor::new();
        m.record_chunk(Source::Mic, &tone(0.5));
        m.tick(t0);
        m.reset();
        assert_eq!(
            m.current(),
            Activity {
                mic_active: false,
                system_active: false
            }
        );
        assert_eq!(m.tick(t0 + ms(100)), None);
    }
}
