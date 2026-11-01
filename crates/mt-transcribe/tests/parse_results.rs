//! `ws_online::parse_result` row of BACKEND-SPEC 7.2: every frame of a recorded result stream parses (unknown fields
//! ignored) and the accumulator turns it into the expected lines.
//!
//! `sherpa-results-synthetic.jsonl` reproduces the upstream `OnlineRecognizerResult::AsJsonString()` shape (with
//! `ys_probs`, `lm_probs`, `words`, `num_trailing_blanks`, `is_eof` and repeated ticks). The real capture
//! `sherpa-results-10min.jsonl` must be recorded once on a Mac (checklist M-1); its test is ignored until then.

use camino::Utf8PathBuf;
use mt_core::ipc::Source;
use mt_transcribe::accumulator::{AccOutput, SegmentAccumulator};
use mt_transcribe::sherpa::protocol::SherpaResult;

fn fixture(name: &str) -> Utf8PathBuf {
    Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn parse_all(name: &str) -> Vec<SherpaResult> {
    let text = std::fs::read_to_string(fixture(name)).expect("fixture");
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(i, l)| {
            SherpaResult::parse(l, 0).unwrap_or_else(|| panic!("frame {i} did not parse: {l}"))
        })
        .collect()
}

#[test]
fn every_synthetic_frame_parses_and_accumulates() {
    let frames = parse_all("sherpa-results-synthetic.jsonl");
    assert_eq!(frames.len(), 97);
    let mut acc = SegmentAccumulator::new(Source::System, 0, 0, "orukeet/online_ws");
    acc.note_sent(0, 16_000 * 30);
    let mut finals = Vec::new();
    let mut partials = 0;
    for f in frames {
        for o in acc.push(f) {
            match o {
                AccOutput::Final(l) => finals.push(l),
                AccOutput::Partial(_) => partials += 1,
            }
        }
    }
    assert_eq!(finals.len(), 6, "one line per segment, repeats ignored");
    assert_eq!(partials, 6 * 7, "partials only on text change");
    assert_eq!(finals[0].text, "so the next item on the agenda is");
    assert_eq!(finals[0].words.len(), 8);
    assert_eq!(finals[1].offset_ms, 3_100);
    assert_eq!(finals[0].duration_ms, 2_240 + 300);
    assert!(finals.iter().all(|l| !l.truncated));
    assert!(acc.flush_truncated().is_none());
}

#[test]
#[ignore = "needs sherpa-results-10min.jsonl captured from the real server on a Mac (MAC-CHECKLIST M-1)"]
fn every_frame_of_the_mac_capture_parses() {
    let frames = parse_all("sherpa-results-10min.jsonl");
    assert!(!frames.is_empty());
}
