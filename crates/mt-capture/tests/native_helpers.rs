//! Runs the real Swift helpers (macOS only; skipped when `scripts/build-native.sh` has not been run).
//!
//! Both tests reproduce a failure seen in real Teams meetings on 2026-11-17 that the Linux fakes could not show:
//! - `macos-screen-keyframes` aborted in every meeting with
//!   `Assertion failed: (did_initialize), function CGS_REQUIRE_INIT` (36 crash reports): ScreenCaptureKit's window
//!   filter needs a window-server connection that a command-line process does not have until it asks for one.
//! - while the user shared their screen, the observer took Teams' "Sharing Indicator" window for the meeting and
//!   the meeting title became "Sharing Indicator".
#![cfg(target_os = "macos")]

use std::path::PathBuf;
use std::process::Command;

fn helper(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/desktop/binaries")
        .join(format!("{name}-aarch64-apple-darwin"));
    if p.is_file() {
        Some(p)
    } else {
        eprintln!(
            "skipped: {} is not built (run scripts/build-native.sh)",
            p.display()
        );
        None
    }
}

#[test]
fn keyframes_helper_has_a_window_server_connection() {
    let Some(bin) = helper("macos-screen-keyframes") else {
        return;
    };
    let out = Command::new(bin).arg("--selftest").output().expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "selftest died ({:?}): {stderr}",
        out.status
    );
    assert!(!stderr.contains("CGS_REQUIRE_INIT"), "{stderr}");
    assert!(stderr.contains(r#""type":"selftest""#), "{stderr}");
}

/// Vision reads back a line of text the helper drew itself. Needs no permission.
#[test]
fn frame_ocr_helper_reads_text() {
    let Some(bin) = helper("macos-frame-ocr") else {
        return;
    };
    let out = Command::new(bin).arg("--selftest").output().expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "selftest failed ({:?}): {stderr}",
        out.status
    );
    assert!(stderr.contains(r#""ok":true"#), "{stderr}");
}

#[test]
fn sharing_indicator_is_never_the_call_window() {
    let Some(bin) = helper("macos-meeting-observer") else {
        return;
    };
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/teams-windows-sharing.json");
    let out = Command::new(bin)
        .arg("--classify-windows")
        .arg(fixture)
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let line = String::from_utf8_lossy(&out.stdout);
    let ev = mt_capture::observer::parse_observer_line(&line).expect("windows event");
    let mt_capture::observer::ObserverEvent::Windows(w) = ev else {
        panic!("{line}")
    };
    assert_eq!(w.meeting_title().as_deref(), Some("Weekly sync"));
    assert!(w.is_presenting(), "the indicator means the user is sharing");
    let indicator = w.all.iter().find(|x| x.id == 2).expect("indicator");
    assert_eq!(indicator.class.as_deref(), Some("sharing_indicator"));
}

/// The speaker rules on a real tree: Teams 26289 call window saved by the observer during a one-to-one call on
/// 2026-11-17 (names replaced). The remote tile is an `AXMenuItem` labelled "Name, …, Context menu is available"
/// with the speaking mark on a child group; the own tile is "Myself video, Name, …".
#[test]
fn speaking_class_resolves_the_name_in_a_real_teams_tree() {
    let Some(bin) = helper("macos-meeting-observer") else {
        return;
    };
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ax-dump-teams-26-call-window.ndjson");
    let out = Command::new(bin)
        .arg("--replay-ax")
        .arg(fixture)
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("one JSON line");
    assert_eq!(v["speakers"], serde_json::json!(["Priya Natarajan"]));
    assert_eq!(v["self_speaking"], false);
    assert_eq!(v["unnamed_markers"], 0);
}

/// With the other person's camera on, their tile reads "Name, video is on, Has control of …, Context menu is
/// available". Until 2026-12-04 that whole label was rejected as chrome (it contains "video" and is over 80
/// characters), the search went on to the stage landmark and the speaker became "Shared content view": 596 lines
/// in one real meeting. The fixture is the tree saved during a real call on 2026-12-03 (names replaced).
#[test]
fn a_tile_with_the_camera_on_names_the_person_not_the_stage() {
    let Some(bin) = helper("macos-meeting-observer") else {
        return;
    };
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ax-dump-teams-26-camera-on.ndjson");
    let out = Command::new(bin)
        .arg("--replay-ax")
        .arg(fixture)
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("one JSON line");
    assert_eq!(v["speakers"], serde_json::json!(["Jon Doe"]));
    assert_eq!(v["self_speaking"], false);
    assert_eq!(v["markers"], 1);
    assert_eq!(v["unnamed_markers"], 0);
}

/// The speaker rules, run by the real helper on a recorded tree. Teams marks the talking participant's tile with
/// a CSS class (exposed as `AXDOMClassList`), not with label text, which is why the label-only rules found nobody
/// in any real meeting. The fixture is synthetic (see its header line) until a real dump replaces it.
#[test]
fn speaking_class_resolves_names_from_a_recorded_tree() {
    let Some(bin) = helper("macos-meeting-observer") else {
        return;
    };
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ax-dump-teams-synthetic.ndjson");
    let out = Command::new(bin)
        .arg("--replay-ax")
        .arg(fixture)
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("one JSON line on stdout");
    assert_eq!(v["type"], "replay");
    // Labelled tile and text-only tile both resolve; the silent tile and the window title never do.
    assert_eq!(
        v["speakers"],
        serde_json::json!(["Priya Natarajan", "Jon Doe"])
    );
    assert_eq!(v["self_speaking"], true, "own tile is not a remote speaker");
    assert_eq!(v["markers"], 4);
    assert_eq!(v["unnamed_markers"], 1);
}
