//! Line splitter tolerant of partial reads and non-JSON lines (BACKEND-SPEC 1.2.1 rule 2).

use crate::constants::STDERR_MAX_LINE_BYTES;

/// Splits on `\n` only; a line longer than `max_line` is truncated (with a warning) and the rest discarded.
#[derive(Debug)]
pub struct LineSplitter {
    buf: Vec<u8>,
    max_line: usize,
    discarding: bool,
}

impl LineSplitter {
    pub fn new(max_line: usize) -> Self {
        Self {
            buf: Vec::new(),
            max_line,
            discarding: false,
        }
    }

    /// Feeds a chunk; returns the complete lines (without `\n`, lossy UTF-8).
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        todo!()
    }

    /// The unterminated tail at EOF, if any.
    pub fn finish(self) -> Option<String> {
        todo!()
    }
}

impl Default for LineSplitter {
    fn default() -> Self {
        Self::new(STDERR_MAX_LINE_BYTES)
    }
}
