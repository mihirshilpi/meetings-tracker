//! Notices that the list of meetings changed (a recording started or finished, a meeting was deleted).
//!
//! Nothing in the storage root says "something changed", and this server never writes there, so a background task
//! compares a fingerprint of the meeting list every few seconds while at least one client is listening.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::catalog::{Catalog, ListFilter};

/// How often the meeting list is compared while someone listens.
pub const POLL_INTERVAL: Duration = Duration::from_secs(5);

/// A hash of every meeting's id and whether it has ended. `None` when the list cannot be read.
pub(crate) fn fingerprint(catalog: &Catalog) -> Option<u64> {
    let meetings = catalog
        .list(&ListFilter {
            limit: usize::MAX,
            ..Default::default()
        })
        .ok()?;
    let mut h = DefaultHasher::new();
    for m in &meetings {
        m.id.as_str().hash(&mut h);
        m.ended_at.is_some().hash(&mut h);
        m.title.hash(&mut h);
    }
    Some(h.finish())
}

/// Shared change counter with a poll task that runs only while there are subscribers.
pub(crate) struct Watcher {
    catalog: Arc<Catalog>,
    tx: watch::Sender<u64>,
    task: Mutex<Option<JoinHandle<()>>>,
    interval: Duration,
}

impl Watcher {
    pub(crate) fn new(catalog: Arc<Catalog>) -> Self {
        Self::with_interval(catalog, POLL_INTERVAL)
    }

    pub(crate) fn with_interval(catalog: Arc<Catalog>, interval: Duration) -> Self {
        Self {
            catalog,
            tx: watch::channel(0).0,
            task: Mutex::new(None),
            interval,
        }
    }

    /// A receiver whose value changes each time the meeting list changes. Starts the poll task when needed; must be
    /// called inside a tokio runtime.
    pub(crate) fn subscribe(&self) -> watch::Receiver<u64> {
        let rx = self.tx.subscribe();
        let mut task = self.task.lock().unwrap_or_else(|e| e.into_inner());
        if task.as_ref().is_none_or(JoinHandle::is_finished) {
            let (catalog, tx, interval) =
                (Arc::clone(&self.catalog), self.tx.clone(), self.interval);
            *task = Some(tokio::spawn(async move {
                let read = |catalog: Arc<Catalog>| async move {
                    tokio::task::spawn_blocking(move || fingerprint(&catalog))
                        .await
                        .ok()
                        .flatten()
                };
                let mut last = read(Arc::clone(&catalog)).await;
                loop {
                    tokio::time::sleep(interval).await;
                    if tx.receiver_count() == 0 {
                        tracing::debug!("no listeners left; meeting watcher stops");
                        return;
                    }
                    let now = read(Arc::clone(&catalog)).await;
                    if now.is_some() && now != last {
                        last = now;
                        tx.send_modify(|n| *n = n.wrapping_add(1));
                        tracing::debug!("meeting list changed");
                    }
                }
            }));
        }
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::tests::add_folder_meeting;

    #[tokio::test]
    async fn a_new_meeting_wakes_subscribers_and_the_task_stops_without_them() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = camino::Utf8Path::from_path(dir.path())
            .expect("utf8")
            .to_owned();
        mt_core::fixture_builder::build_fixture_root(&root).expect("fixture");
        let catalog = Arc::new(Catalog::open(root.clone()));
        let before = fingerprint(&catalog).expect("fingerprint");
        let watcher = Watcher::with_interval(Arc::clone(&catalog), Duration::from_millis(40));
        let mut rx = watcher.subscribe();
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(!rx.has_changed().expect("open"), "nothing changed yet");

        add_folder_meeting(
            &root,
            "2026-11-02T09-00-00Z-aaaaaa",
            "Engine review",
            "2026-11-02T09:00:00Z",
        );
        tokio::time::timeout(Duration::from_secs(5), rx.changed())
            .await
            .expect("notified in time")
            .expect("sender alive");
        assert_ne!(fingerprint(&catalog).expect("fingerprint"), before);

        drop(rx);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let finished = watcher
            .task
            .lock()
            .expect("lock")
            .as_ref()
            .is_some_and(JoinHandle::is_finished);
        assert!(finished, "poll task ends when nobody listens");
        // A later subscriber starts it again.
        let _rx = watcher.subscribe();
        let running = watcher
            .task
            .lock()
            .expect("lock")
            .as_ref()
            .is_some_and(|t| !t.is_finished());
        assert!(running);
    }
}
