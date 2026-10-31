//! Launch-time recovery (BACKEND-SPEC 3.4, table 5.8): acts on `mt_core::store::journal::scan_for_recovery`.

use mt_core::index::Index;
use mt_core::paths::AppPaths;
use mt_core::store::journal::RecoveryItem;

/// What recovery did for one item (for logging and tests).
#[derive(Clone, Debug, PartialEq)]
pub enum RecoveryAction {
    FinishedRecording {
        id: mt_core::ids::MeetingId,
    },
    ResumedProcessing {
        id: mt_core::ids::MeetingId,
        stage: mt_core::ipc::ProcessingStage,
        attempt: u32,
    },
    Reindexed {
        id: mt_core::ids::MeetingId,
    },
    MarkedUnreadable {
        id: mt_core::ids::MeetingId,
    },
    DeletedRow {
        id: mt_core::ids::MeetingId,
    },
    SkippedOtherInstance {
        id: mt_core::ids::MeetingId,
        pid: u32,
    },
}

/// Runs the decision table; emits `meeting://recovered` per recovered meeting and queues processing.
pub async fn recover(
    paths: &AppPaths,
    index: &mut Index,
    items: Vec<RecoveryItem>,
) -> crate::Result<Vec<RecoveryAction>> {
    todo!()
}
