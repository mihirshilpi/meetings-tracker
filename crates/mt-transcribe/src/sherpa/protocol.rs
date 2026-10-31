//! sherpa-onnx WebSocket wire types and helpers (BACKEND-SPEC 1.3.3, 1.3.4).

use bytes::Bytes;
use serde::Deserialize;

/// One JSON text frame from the server. Unknown fields ignored.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct SherpaResult {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tokens: Vec<String>,
    #[serde(default)]
    pub timestamps: Vec<f64>,
    #[serde(default)]
    pub segment: u32,
    /// Seconds of audio the server has received when this segment started.
    #[serde(default, alias = "start")]
    pub start_time: f64,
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
    pub fn parse(text: &str, current_segment: u32) -> Option<SherpaResult> {
        todo!()
    }
}

/// i16 -> f32 LE bytes for the online server's binary frames.
pub fn encode_f32_le(samples: &[i16]) -> Bytes {
    todo!()
}

/// Offline request: `[i32 LE 16000][i32 LE num_bytes][f32 LE samples]`, split into <= 32 000-byte frames.
pub fn encode_offline_request(samples: &[i16]) -> Vec<Bytes> {
    todo!()
}
