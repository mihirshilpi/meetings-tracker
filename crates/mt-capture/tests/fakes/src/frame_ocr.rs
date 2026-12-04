//! Fake `macos-frame-ocr`: one image path per stdin line, one NDJSON answer per image on stderr.
//!
//! The "recognised" text of `<image>` is the content of `<image>.txt` when that file exists (tests write it), else
//! `MT_FAKE_OCR_TEXT`, else nothing. Each text line becomes one OCR line, stacked top to bottom. A path that does
//! not exist answers `error{unreadable}`. `MT_FAKE_OCR_EXIT_AFTER=<n>` exits with code 3 instead of answering the
//! n-th image (1-based), once per `MT_FAKE_OCR_COUNTER` file, to exercise the restart path.

#[path = "common.rs"]
mod common;

fn answer(path: &str) {
    if !std::path::Path::new(path).is_file() {
        common::err_line(
            &serde_json::json!({"type": "error", "path": path, "code": "unreadable", "message": "no such file"})
                .to_string(),
        );
        return;
    }
    let text = std::fs::read_to_string(format!("{path}.txt"))
        .ok()
        .or_else(|| std::env::var("MT_FAKE_OCR_TEXT").ok())
        .unwrap_or_default();
    let rows: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let n = rows.len().max(1) as f64;
    let lines: Vec<serde_json::Value> = rows
        .iter()
        .enumerate()
        .map(|(i, l)| {
            serde_json::json!({
                "text": l.trim(), "confidence": 1.0,
                "x": 0.1, "y": (i as f64) / n * 0.8 + 0.1, "w": 0.8, "h": 0.8 / n * 0.8,
            })
        })
        .collect();
    common::err_line(
        &serde_json::json!({"type": "result", "path": path, "width": 1920, "height": 1080, "lines": lines})
            .to_string(),
    );
}

fn main() -> anyhow::Result<()> {
    common::install_signal_handlers(false)?;
    if std::env::args().any(|a| a == "--selftest") {
        common::err_line(r#"{"type":"selftest","ok":true,"text":"Quarterly roadmap review 2026"}"#);
        return Ok(());
    }
    let exit_after: Option<u64> = std::env::var("MT_FAKE_OCR_EXIT_AFTER")
        .ok()
        .and_then(|v| v.parse().ok());
    let counter = std::env::var("MT_FAKE_OCR_COUNTER").ok();
    common::err_line(r#"{"type":"ready"}"#);
    let stdin = std::io::stdin();
    let mut seen = 0u64;
    let mut line = String::new();
    loop {
        line.clear();
        if stdin.read_line(&mut line)? == 0 || common::terminated() {
            return Ok(());
        }
        let path = line.trim();
        if path.is_empty() {
            continue;
        }
        seen += 1;
        if exit_after == Some(seen)
            && let Some(c) = &counter
            && !std::path::Path::new(c).exists()
        {
            std::fs::write(c, b"1")?;
            std::process::exit(3);
        }
        answer(path);
    }
}
