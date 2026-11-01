//! Small PCM16 helpers used by the tap client, the activity monitor and the levels meter.
//!
//! Kept local (rather than calling `mt_core::audio`) so the hot audio path has no cross-crate dependency on
//! unrelated store code; the formulas match `mt_core::audio::rms_i16` (0..1 full-scale RMS).

/// Full-scale RMS of PCM16 samples in `0.0..=1.0` (`sqrt(mean(x^2)) / 32768`). Empty input is 0.
pub(crate) fn rms_i16(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    ((sum / samples.len() as f64).sqrt() / 32768.0) as f32
}

/// Sum of squares (in full-scale units) and count, for windowed RMS.
pub(crate) fn sum_squares(samples: &[i16]) -> f64 {
    samples
        .iter()
        .map(|&s| {
            let x = f64::from(s) / 32768.0;
            x * x
        })
        .sum()
}

/// Turns an arbitrary little-endian byte stream into i16 samples, carrying an odd byte across reads.
#[derive(Debug, Default)]
pub(crate) struct PcmAssembler {
    carry: Option<u8>,
}

impl PcmAssembler {
    pub(crate) fn reset(&mut self) {
        self.carry = None;
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<i16> {
        let mut out = Vec::with_capacity(bytes.len().div_ceil(2));
        let mut rest = bytes;
        if let Some(lo) = self.carry.take() {
            match rest.split_first() {
                Some((&hi, tail)) => {
                    out.push(i16::from_le_bytes([lo, hi]));
                    rest = tail;
                }
                None => {
                    self.carry = Some(lo);
                    return out;
                }
            }
        }
        let mut pairs = rest.chunks_exact(2);
        for p in &mut pairs {
            out.push(i16::from_le_bytes([p[0], p[1]]));
        }
        if let [last] = pairs.remainder() {
            self.carry = Some(*last);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_of_full_scale_square_is_one() {
        let s = [i16::MIN, i16::MIN];
        assert!((rms_i16(&s) - 1.0).abs() < 1e-6);
        assert_eq!(rms_i16(&[]), 0.0);
        assert_eq!(rms_i16(&[0, 0, 0]), 0.0);
    }

    #[test]
    fn assembler_handles_every_split() {
        let samples: Vec<i16> = (0..100).map(|i| (i * 331 - 7000) as i16).collect();
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        for step in 1..=7 {
            let mut a = PcmAssembler::default();
            let mut out = Vec::new();
            for c in bytes.chunks(step) {
                out.extend(a.push(c));
            }
            assert_eq!(out, samples, "step {step}");
        }
    }
}
