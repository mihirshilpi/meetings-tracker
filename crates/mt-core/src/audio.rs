//! PCM helpers and the 16 kHz WAV writer (BACKEND-SPEC 1.1.16).

use camino::Utf8Path;

use crate::Result;

pub const SAMPLE_RATE: u32 = 16_000;

/// sqrt(mean(x^2)) / 32768, so 0..1 scale (matches OpenWhispr's normalised thresholds).
pub fn rms_i16(samples: &[i16]) -> f32 {
    todo!()
}

pub fn peak_i16(samples: &[i16]) -> f32 {
    todo!()
}

pub fn rms_f32(samples: &[f32]) -> f32 {
    todo!()
}

/// x / 32768.0
pub fn i16_to_f32(src: &[i16], dst: &mut Vec<f32>) {
    todo!()
}

/// clamp, round
pub fn f32_to_i16(src: &[f32], dst: &mut Vec<i16>) {
    todo!()
}

/// Little-endian bytes to samples. A trailing odd byte is dropped; use `BytesToI16` to carry it across reads.
pub fn bytes_to_i16_le(bytes: &[u8]) -> Vec<i16> {
    todo!()
}

/// Stateful byte-to-sample converter that carries an odd trailing byte to the next `push`.
#[derive(Debug, Default)]
pub struct BytesToI16 {
    carry: Option<u8>,
}

impl BytesToI16 {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8], out: &mut Vec<i16>) {
        todo!()
    }
}

/// `hound::WavWriter` over a `BufWriter<File>`, 16 kHz PCM16 mono.
pub struct WavWriter16k {
    inner: Option<hound::WavWriter<std::io::BufWriter<std::fs::File>>>,
    data_bytes: u64,
}

impl WavWriter16k {
    /// Writes a header with len 0; `finalize` patches it.
    pub fn create(path: &Utf8Path) -> Result<Self> {
        todo!()
    }

    /// Flushes to the OS every 1 s of audio (32 000 bytes) so a crash loses <= 1 s.
    pub fn write(&mut self, samples: &[i16]) -> Result<()> {
        todo!()
    }

    pub fn data_bytes(&self) -> u64 {
        self.data_bytes
    }

    /// hound finalize (patches header) + fsync.
    pub fn finalize(self) -> Result<()> {
        todo!()
    }
}
