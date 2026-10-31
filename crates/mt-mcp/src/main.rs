//! `meetings-mcp`: read-only MCP server over stdio for Meetings Tracker (BACKEND-SPEC 1.4).
//!
//! Startup: `root = --root | $MT_STORAGE_ROOT | Settings::load_or_default(AppPaths::discover()).storage_location`.
//! Logging goes to stderr (stdout is the wire) and to `meetings-mcp.<date>.log`.
// Stub phase: bodies are `todo!()` until WP4 lands. Remove this allow with the implementation.
#![allow(dead_code, unused)]

mod check;
mod resources;
mod server;
mod tools;

use camino::Utf8PathBuf;

/// `[--root <dir>] [--check] [--version]`
#[derive(Debug, Default, Clone)]
pub struct Args {
    pub root: Option<Utf8PathBuf>,
    pub check: bool,
    pub version: bool,
}

impl Args {
    pub fn parse(argv: impl Iterator<Item = String>) -> anyhow::Result<Args> {
        todo!()
    }
}

pub const ENV_STORAGE_ROOT: &str = "MT_STORAGE_ROOT";

/// Resolves the storage root per BACKEND-SPEC 1.4.
pub fn resolve_root(args: &Args) -> anyhow::Result<Utf8PathBuf> {
    todo!()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse(std::env::args().skip(1))?;
    if args.version {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let root = resolve_root(&args)?;
    if args.check {
        let out = check::run_check(&root);
        println!("{}", serde_json::to_string(&out)?);
        return Ok(());
    }
    server::serve_stdio(root).await
}
