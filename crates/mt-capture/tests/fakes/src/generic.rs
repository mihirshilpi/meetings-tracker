//! `mt-fake-sidecar` for the supervisor contract tests (BACKEND-SPEC 7.3).
//!
//! Text protocol on stderr: `ready <pid>`, `fatal <pid>`, `child <pid>`, `tick <pid>`. Stdout carries either one
//! long line (`--stdout-line-bytes`) or raw chunks (`--stdout-chunks`). All delays honour `MT_FAKE_TIME_SCALE`.
use std::io::Write;
use std::time::Instant;

use clap::Parser;

#[path = "common.rs"]
mod common;

#[derive(Parser, Debug)]
#[command(name = "mt-fake-sidecar")]
struct Cli {
    /// Print `ready` after this many ms (default 0).
    #[arg(long)]
    ready_after_ms: Option<u64>,
    /// Exit with `--exit-code` this many ms after start.
    #[arg(long)]
    exit_after_ms: Option<u64>,
    #[arg(long, default_value_t = 0)]
    exit_code: i32,
    #[arg(long, default_value_t = false)]
    ignore_sigterm: bool,
    #[arg(long, default_value_t = false)]
    never_ready: bool,
    /// Spawn a grandchild to prove process-group kill.
    #[arg(long, default_value_t = false)]
    spawn_child: bool,
    /// Emit a fatal readiness line instead of ready.
    #[arg(long, default_value_t = false)]
    fatal_ready: bool,
    /// Exit 0 when stdin reaches EOF (cooperative CloseStdin).
    #[arg(long, default_value_t = false)]
    exit_on_stdin_eof: bool,
    /// After ready, write one stdout line of this many bytes, then the line `end`.
    #[arg(long)]
    stdout_line_bytes: Option<usize>,
    /// After ready, write this many raw stdout chunks.
    #[arg(long)]
    stdout_chunks: Option<u32>,
    #[arg(long, default_value_t = 3200)]
    chunk_bytes: usize,
    #[arg(long, default_value_t = 20)]
    chunk_interval_ms: u64,
    /// Emit `tick <pid>` on stderr every N ms after ready.
    #[arg(long)]
    tick_ms: Option<u64>,
    /// Internal: run as the grandchild (sleep until killed).
    #[arg(long, default_value_t = false, hide = true)]
    grandchild: bool,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if cli.grandchild {
        // Deliberately ignores SIGTERM: only a process-group SIGKILL ends it.
        common::install_signal_handlers(true)?;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    common::install_signal_handlers(cli.ignore_sigterm)?;
    let pid = std::process::id();
    let start = Instant::now();

    if cli.exit_on_stdin_eof {
        common::stdin_lines(|line| {
            if line.is_none() {
                std::process::exit(0);
            }
        });
    }

    if cli.spawn_child {
        let exe = std::env::current_exe()?;
        let child = std::process::Command::new(exe)
            .arg("--grandchild")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        common::err_line(&format!("child {}", child.id()));
        // The handle is intentionally leaked: the grandchild must outlive us unless the group is killed.
        std::mem::forget(child);
    }

    if cli.fatal_ready {
        common::err_line(&format!("fatal {pid}"));
    } else if !cli.never_ready {
        if !common::sleep_until_scaled(start, cli.ready_after_ms.unwrap_or(0)) {
            return Ok(());
        }
        common::err_line(&format!("ready {pid}"));
    }

    if let Some(n) = cli.stdout_line_bytes {
        let line = "x".repeat(n);
        common::out_line(&line);
        common::out_line("end");
    }

    if let Some(chunks) = cli.stdout_chunks {
        let mut out = std::io::stdout().lock();
        for i in 0..chunks {
            let chunk: Vec<u8> = (0..cli.chunk_bytes)
                .map(|j| ((i as usize * cli.chunk_bytes + j) % 251) as u8)
                .collect();
            if out.write_all(&chunk).and_then(|_| out.flush()).is_err() {
                return Ok(());
            }
            if !common::sleep_interruptible(common::scaled(cli.chunk_interval_ms)) {
                return Ok(());
            }
        }
    }

    let mut next_tick = cli.tick_ms.map(|t| (t, Instant::now() + common::scaled(t)));
    loop {
        if common::terminated() {
            return Ok(());
        }
        if let Some(ms) = cli.exit_after_ms
            && start.elapsed() >= common::scaled(ms)
        {
            std::process::exit(cli.exit_code);
        }
        if let Some((t, at)) = next_tick
            && Instant::now() >= at
        {
            common::err_line(&format!("tick {pid}"));
            next_tick = Some((t, at + common::scaled(t)));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
