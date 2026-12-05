//! Search by meaning in the app (docs/SEARCH.md): the on-device embedding model and the background worker that
//! keeps every meeting's passages embedded.
//!
//! The model is optional. Without it (not installed, or unreadable) search works by keywords only, and the worker
//! idles until the model appears.

use std::sync::Arc;
use std::time::{Duration, Instant};

use camino::Utf8Path;
use mt_core::index::Index;
use mt_core::index::semantic::{SharedEmbedder, load_search_model};
use parking_lot::Mutex;

/// How often an absent model is looked for again (it can be installed while the app runs).
const MODEL_RETRY: Duration = Duration::from_secs(60);
/// Pause between worker passes when everything is embedded.
const IDLE_PAUSE: Duration = Duration::from_secs(45);
/// Pause between batches while there is a backlog, so the index lock is never held for long.
const BUSY_PAUSE: Duration = Duration::from_millis(200);
/// Meetings embedded per hold of the index lock.
const BATCH_MEETINGS: u32 = 2;

struct Slot {
    embedder: Option<SharedEmbedder>,
    last_attempt: Option<Instant>,
}

static SLOT: Mutex<Slot> = Mutex::new(Slot {
    embedder: None,
    last_attempt: None,
});

/// The loaded embedding model, loading it on first use. `None` while no usable model is installed.
pub fn embedder(models_dir: &Utf8Path) -> Option<SharedEmbedder> {
    let mut slot = SLOT.lock();
    if slot.embedder.is_none() && slot.last_attempt.is_none_or(|t| t.elapsed() >= MODEL_RETRY) {
        slot.last_attempt = Some(Instant::now());
        slot.embedder = load_search_model(models_dir);
    }
    slot.embedder.clone()
}

/// Starts the worker thread that embeds new and changed meetings. Call once at startup.
pub fn spawn_indexer(index: Arc<Mutex<Index>>, models_dir: camino::Utf8PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("search-embed".into())
        .spawn(move || {
            loop {
                let Some(embedder) = embedder(&models_dir) else {
                    std::thread::sleep(MODEL_RETRY);
                    continue;
                };
                let stats = index
                    .lock()
                    .embed_pending(embedder.as_ref(), BATCH_MEETINGS);
                match stats {
                    Ok(s) if s.remaining > 0 => {
                        tracing::debug!(
                            done = s.meetings,
                            remaining = s.remaining,
                            "search: embedded meetings"
                        );
                        std::thread::sleep(BUSY_PAUSE);
                    }
                    Ok(_) => std::thread::sleep(IDLE_PAUSE),
                    Err(e) => {
                        tracing::warn!(error = %e, "search: embedding pass failed");
                        std::thread::sleep(IDLE_PAUSE);
                    }
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "search: could not start the embedding worker");
    }
}
