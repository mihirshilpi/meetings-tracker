//! `SpeakerResolver` (BACKEND-SPEC 1.5.4): active-speaker timeline → `SpeakerKey`; roster collection.

use mt_core::ids::SpeakerKey;
use mt_core::store::speakers::SpeakerTable;
use mt_core::store::transcript::TranscriptLine;

pub struct SpeakerResolver {
    /// `(offset_ms, name)` from the observer's `active_speaker` events.
    timeline: Vec<(u64, Option<String>)>,
    roster: Vec<String>,
    /// Key allocated for the current run of unresolved system segments and the end of that run.
    unresolved_run: Option<(SpeakerKey, u64)>,
}

impl SpeakerResolver {
    pub fn new() -> Self {
        Self {
            timeline: Vec::new(),
            roster: Vec::new(),
            unresolved_run: None,
        }
    }

    pub fn record_active_speaker(&mut self, offset_ms: u64, name: Option<String>) {
        todo!()
    }

    pub fn record_roster(&mut self, names: &[String]) {
        todo!()
    }

    pub fn roster(&self) -> &[String] {
        &self.roster
    }

    /// The AX name active for the largest share of `[a, b)`, if that share `>= 0.5` and the name is non-null.
    pub fn name_for(&self, from_ms: u64, to_ms: u64) -> Option<String> {
        todo!()
    }

    /// Replaces `SpeakerKey::unresolved()` / mic placeholder keys before the line is written: AX name →
    /// `key_for_ax_name`; else one `allocate(Diarization, None)` per contiguous unresolved run `(<` 3 s gaps).
    pub fn resolve(&mut self, line: &mut TranscriptLine, speakers: &mut SpeakerTable) {
        todo!()
    }
}

impl Default for SpeakerResolver {
    fn default() -> Self {
        Self::new()
    }
}
