//! Speaker diarization via `sherpa-onnx-diarize` (BACKEND-SPEC 1.3.6).

use std::time::Duration;

use camino::Utf8Path;
use mt_core::paths::{ModelPaths, SidecarPaths};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::Result;

#[derive(Clone, Debug)]
pub struct DiarizeConfig {
    pub models: ModelPaths,
    pub sidecars: SidecarPaths,
    /// -1
    pub num_clusters: i32,
    /// 0.55
    pub threshold: f32,
    /// 0.2
    pub min_on: f32,
    /// 0.5
    pub min_off: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    pub start_ms: u64,
    pub end_ms: u64,
    /// speaker_00
    pub speaker: String,
}

#[derive(Clone, Debug)]
pub struct DiarizeOutcome {
    pub clusters: Vec<Cluster>,
    pub exit_code: i32,
    pub elapsed: Duration,
    pub stderr_tail: String,
    pub timed_out: bool,
}

pub struct Diarizer {
    cfg: DiarizeConfig,
}

impl Diarizer {
    pub fn new(cfg: DiarizeConfig) -> Self {
        Self { cfg }
    }

    /// Binary + two models present.
    pub fn available(&self) -> bool {
        todo!()
    }

    /// wav must be 16 kHz mono PCM16. Timeout = max(60 min, 2 s per audio second + 60 s). Non-zero exit -> empty
    /// clusters (not an error). Progress (stderr "progress NN%") is reported <= 2 Hz.
    pub async fn run(
        &self,
        wav: &Utf8Path,
        progress: mpsc::Sender<f32>,
        cancel: CancellationToken,
    ) -> Result<DiarizeOutcome> {
        todo!()
    }

    /// `^(\d+\.?\d*)\s+--\s+(\d+\.?\d*)\s+(speaker_\d+)$` per trimmed line.
    pub fn parse_stdout(s: &str) -> Vec<Cluster> {
        todo!()
    }

    /// `max(60 min, 2 s × audio_s + 60 s)`.
    pub fn timeout_for(audio_s: u64) -> Duration {
        todo!()
    }
}
