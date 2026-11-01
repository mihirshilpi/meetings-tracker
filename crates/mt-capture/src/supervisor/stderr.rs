//! Line splitter tolerant of partial reads and non-JSON lines (BACKEND-SPEC 1.2.1 rule 2).

use crate::constants::STDERR_MAX_LINE_BYTES;

/// Splits a byte stream on `\n` only; a line longer than `max_line` is truncated (with a warning) and the rest of
/// it, up to the next `\n`, is discarded.
///
/// The splitter never allocates more than `max_line` bytes for the pending line, so a misbehaving child cannot make
/// the supervisor grow without bound.
#[derive(Debug)]
pub struct LineSplitter {
    buf: Vec<u8>,
    max_line: usize,
    discarding: bool,
}

impl LineSplitter {
    /// A splitter that truncates lines at `max_line` bytes (minimum 1).
    pub fn new(max_line: usize) -> Self {
        Self {
            buf: Vec::new(),
            max_line: max_line.max(1),
            discarding: false,
        }
    }

    /// Feeds a chunk; returns the complete lines (without `\n`, lossy UTF-8).
    ///
    /// A line that exceeds the limit is returned as soon as the limit is reached (truncated to `max_line` bytes);
    /// the remainder of that line is dropped.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            let newline = rest.iter().position(|&b| b == b'\n');
            let (segment, terminated) = match newline {
                Some(i) => (&rest[..i], true),
                None => (rest, false),
            };
            rest = match newline {
                Some(i) => &rest[i + 1..],
                None => &[],
            };

            if self.discarding {
                if terminated {
                    self.discarding = false;
                }
                continue;
            }

            let room = self.max_line - self.buf.len();
            if segment.len() > room {
                self.buf.extend_from_slice(&segment[..room]);
                tracing::warn!(
                    max_line = self.max_line,
                    "sidecar output line exceeds the limit; truncated"
                );
                out.push(self.take_line());
                // Drop the remainder of this line unless the newline is already in this segment.
                self.discarding = !terminated;
                continue;
            }

            self.buf.extend_from_slice(segment);
            if terminated {
                out.push(self.take_line());
            }
        }
        out
    }

    /// The unterminated tail at EOF, if any.
    pub fn finish(self) -> Option<String> {
        if self.discarding || self.buf.is_empty() {
            None
        } else {
            Some(String::from_utf8_lossy(&self.buf).into_owned())
        }
    }

    fn take_line(&mut self) -> String {
        let line = String::from_utf8_lossy(&self.buf).into_owned();
        self.buf.clear();
        line
    }
}

impl Default for LineSplitter {
    fn default() -> Self {
        Self::new(STDERR_MAX_LINE_BYTES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_across_arbitrary_boundaries() {
        let input = b"alpha\nbeta\n\ngamma";
        for cut in 0..input.len() {
            let mut s = LineSplitter::new(1024);
            let mut lines = s.push(&input[..cut]);
            lines.extend(s.push(&input[cut..]));
            assert_eq!(lines, vec!["alpha", "beta", ""], "cut at {cut}");
            assert_eq!(s.finish().as_deref(), Some("gamma"));
        }
    }

    #[test]
    fn splits_on_newline_only() {
        let mut s = LineSplitter::new(64);
        assert_eq!(s.push(b"a\rb\n"), vec!["a\rb"]);
        assert_eq!(s.finish(), None);
    }

    #[test]
    fn truncates_long_lines_and_resyncs() {
        let mut s = LineSplitter::new(4);
        let mut lines = s.push(b"0123456789");
        lines.extend(s.push(b"abc\nok\n"));
        assert_eq!(lines, vec!["0123", "ok"]);
        assert_eq!(s.finish(), None);
    }

    #[test]
    fn truncated_line_terminated_in_same_chunk() {
        let mut s = LineSplitter::new(3);
        assert_eq!(s.push(b"abcdef\nxy\n"), vec!["abc", "xy"]);
    }

    #[test]
    fn exact_limit_is_not_truncated() {
        let mut s = LineSplitter::new(3);
        assert_eq!(s.push(b"abc\n"), vec!["abc"]);
        assert_eq!(s.push(b"abc"), Vec::<String>::new());
        assert_eq!(s.push(b"\n"), vec!["abc"]);
    }

    #[test]
    fn lossy_utf8() {
        let mut s = LineSplitter::new(16);
        assert_eq!(s.push(&[0xff, b'a', b'\n']), vec!["\u{fffd}a"]);
    }
}
