//! `--check` (BACKEND-SPEC 1.4): one JSON line on stdout, exit 0 either way.

use camino::Utf8Path;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckOutput {
    pub ok: bool,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meetings: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Opens the index read-only, counts meetings, verifies `meetings_dir` is readable.
pub fn run_check(root: &Utf8Path) -> CheckOutput {
    todo!()
}
