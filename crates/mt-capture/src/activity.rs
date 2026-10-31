//! Audio activity monitor, port of `meetingAudioActivityMonitor.js` (BACKEND-SPEC 1.2.7).

use std::time::Instant;

use mt_core::ipc::Source;

pub use crate::constants::{
    ACTIVITY_MIC_RMS, ACTIVITY_MIC_TAIL_MS, ACTIVITY_SYSTEM_RMS, ACTIVITY_SYSTEM_TAIL_MS,
};

#[derive(Debug)]
pub struct ChannelActivity {
    threshold: f32,
    tail_ms: u64,
    pending: bool,
    last_active_at: Option<Instant>,
    active: bool,
}

impl ChannelActivity {
    pub fn new(threshold: f32, tail_ms: u64) -> Self {
        Self {
            threshold,
            tail_ms,
            pending: false,
            last_active_at: None,
            active: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }
}

#[derive(Debug)]
pub struct ActivityMonitor {
    pub mic: ChannelActivity,
    pub system: ChannelActivity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activity {
    pub mic_active: bool,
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
        todo!()
    }

    /// Some on change only.
    pub fn tick(&mut self, now: Instant) -> Option<Activity> {
        todo!()
    }

    pub fn reset(&mut self) {
        todo!()
    }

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
