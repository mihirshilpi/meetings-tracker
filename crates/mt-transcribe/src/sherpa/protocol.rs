//! sherpa-onnx WebSocket wire types and helpers (BACKEND-SPEC 1.3.3, 1.3.4).
//!
//! Online server: the client sends binary frames of raw f32 LE mono 16 kHz samples and the text frame `Done`; the
//! server answers with one JSON text frame per decode tick and the text `Done!` once drained. Offline server: one
//! binary request `[i32 LE sample_rate][i32 LE num_bytes][f32 LE samples]` (may be split across frames), one JSON
//! text reply, then the client sends `Done` and both sides close.

use bytes::{BufMut, Bytes, BytesMut};
use serde::Deserialize;

use crate::constants::OFFLINE_FRAME_BYTES;

/// Sample rate of every stream (BACKEND-SPEC conventions: all audio inside the process is 16 kHz mono).
pub const SAMPLE_RATE: u32 = 16_000;

/// One JSON text frame from the server. Unknown fields ignored.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct SherpaResult {
    /// Text of the current segment only (since the last endpoint reset).
    #[serde(default)]
    pub text: String,
    /// Sub-word tokens of `text`; a leading `▁` or space marks a word boundary.
    #[serde(default)]
    pub tokens: Vec<String>,
    /// Seconds relative to the segment start, one per token.
    #[serde(default)]
    pub timestamps: Vec<f64>,
    /// 0-based segment counter; restarts at 0 on every new connection.
    #[serde(default)]
    pub segment: u32,
    /// Seconds of audio the server has received when this segment started.
    #[serde(default, alias = "start")]
    pub start_time: f64,
    /// The endpoint detector fired (or the stream drained): this segment is closed.
    #[serde(default)]
    pub is_final: bool,
}

/// Sent by the client to end a stream.
pub const DONE: &str = "Done";
/// Sent by the server after the last result.
pub const DONE_ACK: &str = "Done!";

impl SherpaResult {
    /// Parses a text frame. A non-JSON text other than `Done!` becomes `{text: <that>, segment: current, is_final: false}`
    /// (per `parakeetWsResult.js`).
    ///
    /// Returns `None` for `Done!`, for empty frames and for JSON that is not a result object (for example an array,
    /// or an object whose fields have the wrong types).
    pub fn parse(text: &str, current_segment: u32) -> Option<SherpaResult> {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed == DONE_ACK {
            return None;
        }
        match serde_json::from_str::<serde_json::Value>(trimmed) {
            Ok(value @ serde_json::Value::Object(_)) => {
                match serde_json::from_value::<SherpaResult>(value) {
                    Ok(mut r) => {
                        // Defensive: NaN/negative times would poison the time mapping.
                        if !r.start_time.is_finite() || r.start_time < 0.0 {
                            r.start_time = 0.0;
                        }
                        r.timestamps
                            .iter_mut()
                            .filter(|t| !t.is_finite() || **t < 0.0)
                            .for_each(|t| *t = 0.0);
                        Some(r)
                    }
                    Err(e) => {
                        tracing::debug!(error = %e, "sherpa: ignoring malformed result object");
                        None
                    }
                }
            }
            Ok(_) => None,
            Err(_) => Some(SherpaResult {
                text: trimmed.to_owned(),
                segment: current_segment,
                ..SherpaResult::default()
            }),
        }
    }
}

/// i16 -> f32 LE bytes for the online server's binary frames (`x / 32768`).
pub fn encode_f32_le(samples: &[i16]) -> Bytes {
    let mut out = BytesMut::with_capacity(samples.len() * 4);
    for &s in samples {
        out.put_f32_le(f32::from(s) / 32_768.0);
    }
    out.freeze()
}

/// Offline request: `[i32 LE 16000][i32 LE num_bytes][f32 LE samples]`, split into <= 32 000-byte frames.
///
/// The header travels in the first frame. An utterance is at most 15 s (960 000 bytes), far below `i32::MAX`; a
/// longer input is clamped to the largest whole number of samples an `i32` byte count can describe.
pub fn encode_offline_request(samples: &[i16]) -> Vec<Bytes> {
    const MAX_SAMPLES: usize = (i32::MAX as usize) / 4;
    let samples = &samples[..samples.len().min(MAX_SAMPLES)];
    let num_bytes = samples.len() * 4;
    let mut all = BytesMut::with_capacity(8 + num_bytes);
    // Both values fit in i32: SAMPLE_RATE is 16 000 and num_bytes is clamped above.
    all.put_i32_le(SAMPLE_RATE as i32);
    all.put_i32_le(num_bytes as i32);
    for &s in samples {
        all.put_f32_le(f32::from(s) / 32_768.0);
    }
    let all = all.freeze();
    let mut frames = Vec::with_capacity(all.len().div_ceil(OFFLINE_FRAME_BYTES));
    let mut start = 0;
    while start < all.len() {
        let end = (start + OFFLINE_FRAME_BYTES).min(all.len());
        frames.push(all.slice(start..end));
        start = end;
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_upstream_json_and_ignores_unknown_fields() {
        let s = r#"{"text":" so the next item","tokens":[" so"," the"," next"," item"],"timestamps":[0.32,0.56,0.88,1.20],
            "ys_probs":[-0.1],"lm_probs":[],"context_scores":[],"words":[],"num_trailing_blanks":3,
            "segment":3,"start_time":41.28,"is_final":false,"is_eof":false}"#;
        let r = SherpaResult::parse(s, 0).expect("parses");
        assert_eq!(r.text, " so the next item");
        assert_eq!(r.tokens.len(), 4);
        assert_eq!(r.segment, 3);
        assert!((r.start_time - 41.28).abs() < 1e-9);
        assert!(!r.is_final);
    }

    #[test]
    fn start_alias_and_defaults() {
        let r = SherpaResult::parse(r#"{"text":"hi","start":2.5}"#, 7).expect("parses");
        assert_eq!(r.segment, 0, "segment defaults to 0 when absent");
        assert!((r.start_time - 2.5).abs() < 1e-9);
        assert!(r.tokens.is_empty());
    }

    #[test]
    fn non_json_text_becomes_partial_of_current_segment() {
        let r = SherpaResult::parse("hello there", 4).expect("fallback");
        assert_eq!(r.text, "hello there");
        assert_eq!(r.segment, 4);
        assert!(!r.is_final);
    }

    #[test]
    fn done_ack_empty_and_non_object_are_none() {
        assert!(SherpaResult::parse("Done!", 0).is_none());
        assert!(SherpaResult::parse("  Done!\n", 0).is_none());
        assert!(SherpaResult::parse("", 0).is_none());
        assert!(SherpaResult::parse("[1,2]", 0).is_none());
        assert!(SherpaResult::parse(r#"{"text": 5}"#, 0).is_none());
    }

    #[test]
    fn bad_times_are_sanitised() {
        let r = SherpaResult::parse(
            r#"{"text":"a","start_time":-3,"timestamps":[-1.0, 0.5]}"#,
            0,
        )
        .expect("parses");
        assert_eq!(r.start_time, 0.0);
        assert_eq!(r.timestamps, vec![0.0, 0.5]);
    }

    #[test]
    fn f32_encoding_scales_and_is_little_endian() {
        let b = encode_f32_le(&[0, 16_384, -32_768]);
        assert_eq!(b.len(), 12);
        let vals: Vec<f32> = b
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        assert_eq!(vals, vec![0.0, 0.5, -1.0]);
    }

    #[test]
    fn offline_request_header_and_framing() {
        let samples = vec![100i16; 16_000]; // 1 s = 64 000 bytes + 8 header
        let frames = encode_offline_request(&samples);
        let total: usize = frames.iter().map(|f| f.len()).sum();
        assert_eq!(total, 8 + 64_000);
        assert!(frames.iter().all(|f| f.len() <= OFFLINE_FRAME_BYTES));
        assert_eq!(frames.len(), 3);
        let h = &frames[0];
        assert_eq!(i32::from_le_bytes([h[0], h[1], h[2], h[3]]), 16_000);
        assert_eq!(i32::from_le_bytes([h[4], h[5], h[6], h[7]]), 64_000);
        assert_eq!(encode_offline_request(&[]).len(), 1, "header-only request");
    }
}
