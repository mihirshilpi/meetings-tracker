//! `ProcessingRunner`: finalising → diarizing → indexing with `.processing.json`, retries (BACKEND-SPEC 4.3).

use mt_core::ids::MeetingId;
use mt_core::ipc::ProcessingStage;

pub struct ProcessingRunner {
    queue: parking_lot::Mutex<std::collections::VecDeque<ProcessingJob>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessingJob {
    pub meeting_id: MeetingId,
    pub from: ProcessingStage,
    /// `rerun_diarization`
    pub force: bool,
    pub attempt: u32,
}

/// What to do with a stage given its attempt count (`attempt ≥ 3` ⇒ skip and note it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageDecision {
    Run,
    Skip,
}

impl ProcessingRunner {
    pub fn new() -> Self {
        Self {
            queue: parking_lot::Mutex::new(Default::default()),
        }
    }

    /// Queues (FIFO, one job per meeting) and runs in a background task.
    pub async fn run(
        &self,
        meeting_id: MeetingId,
        from: ProcessingStage,
        force: bool,
    ) -> crate::Result<()> {
        todo!()
    }

    /// Cancels at the next stage boundary (resume within RESUME_WINDOW).
    pub fn cancel(&self, meeting_id: &MeetingId) -> bool {
        todo!()
    }
}

impl Default for ProcessingRunner {
    fn default() -> Self {
        Self::new()
    }
}

pub fn stage_decision(attempt: u32) -> StageDecision {
    if attempt >= crate::consts::PROCESSING_MAX_ATTEMPTS {
        StageDecision::Skip
    } else {
        StageDecision::Run
    }
}

pub fn next_stage(stage: ProcessingStage) -> Option<ProcessingStage> {
    match stage {
        ProcessingStage::Finalising => Some(ProcessingStage::Diarizing),
        ProcessingStage::Diarizing => Some(ProcessingStage::Indexing),
        ProcessingStage::Indexing => None,
    }
}
