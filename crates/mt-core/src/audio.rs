//! PCM helpers and the 16 kHz WAV writer (BACKEND-SPEC 1.1.16).

use camino::{Utf8Path, Utf8PathBuf};

use crate::store::atomic::io_err;
use crate::{Error, Result};

pub const SAMPLE_RATE: u32 = 16_000;

/// Largest data chunk a RIFF header can describe, minus room for the header itself.
pub const MAX_WAV_DATA_BYTES: u64 = u32::MAX as u64 - 64;

/// Bytes per second of 16 kHz PCM16 mono.
pub const BYTES_PER_SECOND: u64 = SAMPLE_RATE as u64 * 2;

/// sqrt(mean(x^2)) / 32768, so 0..1 scale (matches OpenWhispr's normalised thresholds).
pub fn rms_i16(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    ((sum / samples.len() as f64).sqrt() / 32_768.0) as f32
}

/// max(|x|) / 32768 (0..1).
pub fn peak_i16(samples: &[i16]) -> f32 {
    samples
        .iter()
        .map(|s| f32::from(*s).abs())
        .fold(0.0f32, f32::max)
        / 32_768.0
}

/// sqrt(mean(x^2)) of f32 samples in [-1, 1]; non-finite samples count as 0.
pub fn rms_f32(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples
        .iter()
        .map(|s| {
            if s.is_finite() {
                f64::from(*s) * f64::from(*s)
            } else {
                0.0
            }
        })
        .sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// x / 32768.0
pub fn i16_to_f32(src: &[i16], dst: &mut Vec<f32>) {
    dst.reserve(src.len());
    dst.extend(src.iter().map(|s| f32::from(*s) / 32_768.0));
}

/// clamp, round
pub fn f32_to_i16(src: &[f32], dst: &mut Vec<i16>) {
    dst.reserve(src.len());
    dst.extend(src.iter().map(|s| {
        let v = if s.is_finite() { *s } else { 0.0 };
        // Clamped to the i16 range first, so the cast cannot overflow.
        (v * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
    }));
}

/// Little-endian bytes to samples. A trailing odd byte is dropped; use `BytesToI16` to carry it across reads.
pub fn bytes_to_i16_le(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect()
}

/// Stateful byte-to-sample converter that carries an odd trailing byte to the next `push`.
#[derive(Debug, Default)]
pub struct BytesToI16 {
    carry: Option<u8>,
}

impl BytesToI16 {
    /// A converter with no carried byte.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends the samples in `carry + bytes` to `out`, keeping a new odd trailing byte for the next call.
    pub fn push(&mut self, bytes: &[u8], out: &mut Vec<i16>) {
        let mut rest = bytes;
        if let Some(lo) = self.carry.take() {
            match rest.split_first() {
                Some((hi, tail)) => {
                    out.push(i16::from_le_bytes([lo, *hi]));
                    rest = tail;
                }
                None => {
                    self.carry = Some(lo);
                    return;
                }
            }
        }
        let chunks = rest.chunks_exact(2);
        self.carry = chunks.remainder().first().copied();
        out.reserve(rest.len() / 2);
        out.extend(chunks.map(|c| i16::from_le_bytes([c[0], c[1]])));
    }

    /// Whether an odd byte is waiting for its partner.
    pub fn has_carry(&self) -> bool {
        self.carry.is_some()
    }
}

/// `hound::WavWriter` over a `BufWriter<File>`, 16 kHz PCM16 mono.
pub struct WavWriter16k {
    inner: Option<hound::WavWriter<std::io::BufWriter<std::fs::File>>>,
    data_bytes: u64,
    path: Utf8PathBuf,
    unflushed_bytes: u64,
}

fn wav_err(path: &Utf8Path, e: hound::Error) -> Error {
    let source = match e {
        hound::Error::IoError(io) => io,
        other => std::io::Error::other(other.to_string()),
    };
    io_err(path, source)
}

impl WavWriter16k {
    /// Writes a header with len 0; `finalize` patches it. Creates the parent directory; truncates an existing file.
    pub fn create(path: &Utf8Path) -> Result<Self> {
        if let Some(dir) = path.parent().filter(|d| !d.as_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| io_err(dir, e))?;
        }
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let writer = hound::WavWriter::create(path, spec).map_err(|e| wav_err(path, e))?;
        Ok(Self {
            inner: Some(writer),
            data_bytes: 0,
            path: path.to_owned(),
            unflushed_bytes: 0,
        })
    }

    /// Flushes to the OS every 1 s of audio (32 000 bytes) so a crash loses <= 1 s.
    ///
    /// Each flush also rewrites the header sizes, so even an unfinalised file is mostly valid; recovery repairs the
    /// rest with `repair_wav_header`.
    pub fn write(&mut self, samples: &[i16]) -> Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let path = &self.path;
        let writer = self.inner.as_mut().ok_or_else(|| {
            io_err(
                path,
                std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "wav writer already finalised",
                ),
            )
        })?;
        let n = u32::try_from(samples.len()).map_err(|_| {
            io_err(
                path,
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "chunk too large"),
            )
        })?;
        // RIFF sizes are u32: refuse to grow past ~4 GiB (about 37 h of audio) instead of corrupting the header.
        if self.data_bytes + u64::from(n) * 2 > MAX_WAV_DATA_BYTES {
            return Err(io_err(
                path,
                std::io::Error::new(
                    std::io::ErrorKind::FileTooLarge,
                    "wav data would exceed 4 GiB",
                ),
            ));
        }
        let mut w = writer.get_i16_writer(n);
        for s in samples {
            w.write_sample(*s);
        }
        w.flush().map_err(|e| wav_err(path, e))?;
        let bytes = u64::from(n) * 2;
        self.data_bytes += bytes;
        self.unflushed_bytes += bytes;
        if self.unflushed_bytes >= BYTES_PER_SECOND {
            writer.flush().map_err(|e| wav_err(path, e))?;
            self.unflushed_bytes = 0;
        }
        Ok(())
    }

    /// PCM data bytes written so far (what `.recording.json` journals for header repair).
    pub fn data_bytes(&self) -> u64 {
        self.data_bytes
    }

    /// The file being written.
    pub fn path(&self) -> &Utf8Path {
        &self.path
    }

    /// hound finalize (patches header) + fsync.
    pub fn finalize(mut self) -> Result<()> {
        if let Some(w) = self.inner.take() {
            w.finalize().map_err(|e| wav_err(&self.path, e))?;
        }
        std::fs::File::open(&self.path)
            .and_then(|f| f.sync_all())
            .map_err(|e| io_err(&self.path, e))?;
        tracing::debug!(path = %self.path, data_bytes = self.data_bytes, "wav finalised");
        Ok(())
    }
}

/// Data bytes of a WAV file as its header states them (`None` when it cannot be read as a WAV).
pub fn wav_duration_ms(path: &Utf8Path) -> Option<u64> {
    let r = hound::WavReader::open(path).ok()?;
    let spec = r.spec();
    let rate = u64::from(spec.sample_rate.max(1));
    Some(u64::from(r.duration()) * 1000 / rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(rms_i16(&[]), 0.0);
        assert!((rms_i16(&[16_384, -16_384]) - 0.5).abs() < 1e-6);
        assert!((peak_i16(&[100, -32_768, 5]) - 1.0).abs() < 1e-6);
        assert!((rms_f32(&[0.5, -0.5, f32::NAN, 0.5]) - (0.75f32 / 4.0 * 1.0).sqrt()).abs() < 1e-6);
    }

    #[test]
    fn conversions_round_trip_and_clamp() {
        let src = [0i16, 1, -1, 32_767, -32_768, 12_345];
        let mut f = Vec::new();
        i16_to_f32(&src, &mut f);
        let mut back = Vec::new();
        f32_to_i16(&f, &mut back);
        assert_eq!(back, src);
        let mut clamped = Vec::new();
        f32_to_i16(&[2.0, -2.0, f32::INFINITY], &mut clamped);
        assert_eq!(clamped, vec![32_767, -32_768, 0]);
    }

    #[test]
    fn bytes_carry_across_reads() {
        let samples = [1i16, -2, 300, -32_768];
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(bytes_to_i16_le(&bytes[..7]), samples[..3]);
        for split in 0..bytes.len() {
            let mut conv = BytesToI16::new();
            let mut out = Vec::new();
            conv.push(&bytes[..split], &mut out);
            conv.push(&[], &mut out);
            conv.push(&bytes[split..], &mut out);
            assert_eq!(out, samples, "split at {split}");
            assert!(!conv.has_carry());
        }
    }

    #[test]
    fn wav_writer_writes_valid_file() {
        let d = tempfile::tempdir().expect("tempdir");
        let path = Utf8Path::from_path(d.path())
            .expect("utf8")
            .join("audio/system.wav");
        let mut w = WavWriter16k::create(&path).expect("create");
        let second: Vec<i16> = (0..SAMPLE_RATE).map(|i| (i % 100) as i16).collect();
        w.write(&second).expect("write");
        w.write(&second[..8_000]).expect("write");
        assert_eq!(w.data_bytes(), 48_000);
        // After a 1 s flush the data is on disk even without finalize.
        let on_disk = std::fs::metadata(&path).expect("meta").len();
        assert!(on_disk >= 44 + 32_000, "{on_disk}");
        w.finalize().expect("finalize");
        assert_eq!(wav_duration_ms(&path), Some(1_500));
    }
}
