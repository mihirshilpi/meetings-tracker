//! Offset helpers (BACKEND-SPEC 1.1 module list). Offsets are milliseconds relative to `meeting.started_at`.

/// Milliseconds since the meeting's `started_at`.
pub type OffsetMs = u64;

/// "mm:ss" (floor to seconds, zero-padded); "h:mm:ss" from one hour on. Same rule as `store::markdown::format_offset`.
pub fn format_mm_ss(ms: OffsetMs) -> String {
    let total_s = ms / 1000;
    let (h, m, s) = (total_s / 3600, (total_s / 60) % 60, total_s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Parses "mm:ss", "h:mm:ss" or a bare number of seconds into milliseconds. `None` when malformed.
///
/// Minutes and seconds after the first field must be `< 60`; the first field is unbounded ("90:00" is 90 minutes).
pub fn parse_offset(s: &str) -> Option<OffsetMs> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let fields: Vec<&str> = s.split(':').collect();
    if fields.len() > 3 {
        return None;
    }
    let mut parsed = Vec::with_capacity(fields.len());
    for (i, f) in fields.iter().enumerate() {
        if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let v: u64 = f.parse().ok()?;
        if i > 0 && v >= 60 {
            return None;
        }
        parsed.push(v);
    }
    let seconds = parsed
        .iter()
        .try_fold(0u64, |acc, v| acc.checked_mul(60)?.checked_add(*v))?;
    seconds.checked_mul(1000)
}

/// `offset_ms` of `at` relative to `started_at`, clamped at 0.
pub fn offset_between(
    started_at: chrono::DateTime<chrono::Utc>,
    at: chrono::DateTime<chrono::Utc>,
) -> OffsetMs {
    u64::try_from((at - started_at).num_milliseconds()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(format_mm_ss(0), "00:00");
        assert_eq!(format_mm_ss(61_999), "01:01");
        assert_eq!(format_mm_ss(3_599_999), "59:59");
        assert_eq!(format_mm_ss(3_600_000), "1:00:00");
        assert_eq!(format_mm_ss(37_230_000), "10:20:30");
    }

    #[test]
    fn parses() {
        assert_eq!(parse_offset("01:01"), Some(61_000));
        assert_eq!(parse_offset("1:02:03"), Some(3_723_000));
        assert_eq!(parse_offset("42"), Some(42_000));
        assert_eq!(parse_offset(" 90:00 "), Some(5_400_000));
        for bad in ["", "1:60", "a:00", "1::2", "1:2:3:4", "-1", "1.5"] {
            assert_eq!(parse_offset(bad), None, "{bad}");
        }
        assert_eq!(parse_offset(&format_mm_ss(3_723_000)), Some(3_723_000));
    }

    #[test]
    fn offsets_clamp() {
        let t0 = chrono::DateTime::from_timestamp_millis(1_000_000).expect("ts");
        let t1 = chrono::DateTime::from_timestamp_millis(1_002_500).expect("ts");
        assert_eq!(offset_between(t0, t1), 2_500);
        assert_eq!(offset_between(t1, t0), 0);
    }
}
