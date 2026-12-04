//! The hub: turns the app's own window events into the feed, numbers them, keeps a replay buffer and fans them
//! out to every transport.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::cards::{CARDS_KEPT, CARDS_PER_MINUTE, Card, NewCard};
use crate::event::{LiveEvent, SCHEMA_VERSION, kinds};
use crate::{Error, Result};

/// Durable events kept for replay (a three-hour meeting is a few thousand).
pub const RING_CAPACITY: usize = 20_000;
/// Events a slow reader may fall behind before it is resynchronised from the replay buffer.
const BROADCAST_CAPACITY: usize = 2048;
/// Most events one page returns.
pub const PAGE_MAX: usize = 1000;
/// The app's event names this hub understands. `feed://segment` is emitted for the hub only and carries the
/// whole transcript line (with the speaker's name); `transcript://segment` is the fallback when it is absent.
pub mod app_events {
    pub const CALL_DETECTED: &str = "call://detected";
    pub const RECORDING_STARTED: &str = "recording://started";
    pub const RECORDING_GRACE: &str = "recording://grace";
    pub const RECORDING_GRACE_CANCELLED: &str = "recording://grace_cancelled";
    pub const RECORDING_RESUMED: &str = "recording://resumed";
    pub const RECORDING_FINISHED: &str = "recording://finished";
    pub const TRANSCRIPT_PARTIAL: &str = "transcript://partial";
    pub const TRANSCRIPT_SEGMENT: &str = "transcript://segment";
    pub const FEED_SEGMENT: &str = "feed://segment";
    pub const FRAMES_KEPT: &str = "frames://kept";
    pub const SPEAKER_ACTIVE: &str = "speaker://active";
    pub const MEETING_SPEAKERS_UPDATED: &str = "meeting://speakers_updated";
    pub const MEETING_READY: &str = "meeting://ready";
    pub const MEETING_UPDATED: &str = "meeting://updated";
}

/// The onboarding sound check records under this id; it never reaches the feed.
const TEST_MEETING_ID: &str = "test";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Recording,
    Ending,
    Ended,
}

struct Meeting {
    id: String,
    started_at: Option<DateTime<Utc>>,
    app: Option<String>,
    title: Option<String>,
    phase: Phase,
    /// key → name, for speakers that have one.
    names: HashMap<String, String>,
    seen: HashSet<String>,
    /// Speaker keys that have already spoken (a name for one of these is news; a name on a first line is not).
    spoke: HashSet<String>,
    segments: u64,
}

impl Meeting {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            started_at: None,
            app: None,
            title: None,
            phase: Phase::Recording,
            names: HashMap::new(),
            seen: HashSet::new(),
            spoke: HashSet::new(),
            segments: 0,
        }
    }

    fn label(&self, key: &str) -> String {
        label_for(key, self.names.get(key).map(String::as_str))
    }

    fn info(&self) -> Value {
        let mut speakers: Vec<_> = self
            .names
            .iter()
            .map(|(k, n)| json!({"key": k, "name": n, "label": n}))
            .collect();
        speakers.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        json!({
            "id": self.id,
            "title": self.title,
            "app": self.app,
            "started_at": self.started_at,
            "state": self.phase,
            "segments": self.segments,
            "speakers": speakers,
        })
    }
}

/// What to call a speaker: their name, else "Me" for the microphone, else "Speaker N".
pub fn label_for(key: &str, name: Option<&str>) -> String {
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        return n.to_owned();
    }
    if key == "me" {
        return "Me".to_owned();
    }
    match key.strip_prefix('s').and_then(|n| n.parse::<u32>().ok()) {
        Some(n) => format!("Speaker {n}"),
        None => "Speaker".to_owned(),
    }
}

struct Inner {
    enabled: bool,
    include_partials: bool,
    cards_enabled: bool,
    next_seq: u64,
    ring: VecDeque<Arc<LiveEvent>>,
    meeting: Option<Meeting>,
    /// call id → title, from the detector (small: one or two calls at a time).
    calls: VecDeque<(String, Option<String>)>,
    cards: VecDeque<Card>,
    card_times: VecDeque<Instant>,
    next_card: u64,
}

/// One page of durable events after a cursor.
#[derive(Clone, Debug, Serialize)]
pub struct Page {
    pub epoch: String,
    /// Pass this as `since` next time.
    pub cursor: u64,
    /// Newest durable event the hub holds.
    pub latest: u64,
    /// The cursor was from another run of the app (or ahead of it): start over from this page.
    pub reset: bool,
    /// Events between the cursor and this page were dropped from the replay buffer.
    pub missed: bool,
    /// More events are waiting; ask again with `cursor`.
    pub more: bool,
    pub events: Vec<Arc<LiveEvent>>,
}

pub struct Hub {
    epoch: String,
    inner: Mutex<Inner>,
    tx: broadcast::Sender<Arc<LiveEvent>>,
    clients: AtomicUsize,
}

impl Hub {
    pub fn new() -> Arc<Self> {
        let (tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        let mut epoch = crate::config::new_token();
        epoch.truncate(3 + 12);
        Arc::new(Self {
            epoch: epoch.replacen("mt_", "e_", 1),
            inner: Mutex::new(Inner {
                enabled: false,
                include_partials: true,
                cards_enabled: true,
                next_seq: 1,
                ring: VecDeque::new(),
                meeting: None,
                calls: VecDeque::new(),
                cards: VecDeque::new(),
                card_times: VecDeque::new(),
                next_card: 1,
            }),
            tx,
            clients: AtomicUsize::new(0),
        })
    }

    /// Identifies this run of the app; cursors do not carry over to another epoch.
    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.lock().enabled
    }

    /// Switches the feed. Turning it off forgets everything buffered; turning it on during a recording announces
    /// that meeting so late listeners know where they are.
    pub fn set_options(&self, enabled: bool, include_partials: bool, cards_enabled: bool) {
        let mut g = self.inner.lock();
        let was = g.enabled;
        g.enabled = enabled;
        g.include_partials = include_partials;
        g.cards_enabled = cards_enabled;
        if was && !enabled {
            g.ring.clear();
            g.cards.clear();
        }
        if !was
            && enabled
            && let Some(m) = g.meeting.as_ref().filter(|m| m.phase != Phase::Ended)
        {
            let (id, mut data) = (m.id.clone(), m.info());
            data["resumed"] = json!(true);
            self.publish(&mut g, kinds::MEETING_STARTED, Some(id), data, true);
        }
    }

    fn publish(
        &self,
        g: &mut Inner,
        kind: &str,
        meeting_id: Option<String>,
        data: Value,
        durable: bool,
    ) {
        if !g.enabled {
            return;
        }
        let seq = durable.then(|| {
            let s = g.next_seq;
            g.next_seq += 1;
            s
        });
        let ev = Arc::new(LiveEvent {
            v: SCHEMA_VERSION,
            seq,
            ts: Utc::now(),
            kind: kind.to_owned(),
            meeting_id,
            data,
        });
        if durable {
            if g.ring.len() == RING_CAPACITY {
                g.ring.pop_front();
            }
            g.ring.push_back(ev.clone());
        }
        // No receivers is not an error.
        let _ = self.tx.send(ev);
    }

    /// Feeds one of the app's window events (name and JSON payload) into the hub. Unknown events are ignored.
    pub fn ingest(&self, event: &str, p: &Value) {
        use app_events::*;
        let id = p["meeting_id"].as_str().or_else(|| p["id"].as_str());
        if id == Some(TEST_MEETING_ID) {
            return;
        }
        let mut g = self.inner.lock();
        match event {
            CALL_DETECTED => {
                if let Some(call) = p["call_id"].as_str() {
                    g.calls.retain(|(c, _)| c != call);
                    if g.calls.len() == 8 {
                        g.calls.pop_front();
                    }
                    g.calls
                        .push_back((call.to_owned(), p["title"].as_str().map(str::to_owned)));
                }
            }
            RECORDING_STARTED => {
                let Some(id) = id else { return };
                let mut m = Meeting::new(id);
                m.started_at = p["started_at"].as_str().and_then(|s| s.parse().ok());
                m.app = p["app"].as_str().map(str::to_owned);
                m.title = p["call_id"].as_str().and_then(|call| {
                    g.calls
                        .iter()
                        .find(|(c, _)| c == call)
                        .and_then(|(_, t)| t.clone())
                });
                let data = m.info();
                g.meeting = Some(m);
                self.publish(
                    &mut g,
                    kinds::MEETING_STARTED,
                    Some(id.to_owned()),
                    data,
                    true,
                );
            }
            MEETING_UPDATED => {
                let Some(m) = g.meeting.as_mut().filter(|m| Some(m.id.as_str()) == id) else {
                    return;
                };
                let title = p["title"].as_str().map(str::to_owned);
                if title == m.title {
                    return;
                }
                m.title = title;
                let (id, data) = (m.id.clone(), m.info());
                self.publish(&mut g, kinds::MEETING_UPDATED, Some(id), data, true);
            }
            RECORDING_GRACE => {
                let Some(m) = g.meeting.as_mut().filter(|m| Some(m.id.as_str()) == id) else {
                    return;
                };
                m.phase = Phase::Ending;
                let id = m.id.clone();
                let data = json!({"ends_at": p["ends_at"]});
                self.publish(&mut g, kinds::MEETING_ENDING, Some(id), data, true);
            }
            RECORDING_GRACE_CANCELLED | RECORDING_RESUMED => {
                let Some(m) = g.meeting.as_mut().filter(|m| Some(m.id.as_str()) == id) else {
                    return;
                };
                if m.phase == Phase::Recording {
                    return;
                }
                m.phase = Phase::Recording;
                let id = m.id.clone();
                self.publish(&mut g, kinds::MEETING_RESUMED, Some(id), json!({}), true);
            }
            RECORDING_FINISHED => {
                let Some(id) = id else { return };
                if let Some(m) = g.meeting.as_mut().filter(|m| m.id == id) {
                    m.phase = Phase::Ended;
                }
                let data = json!({"ended_at": p["ended_at"], "duration_ms": p["duration_ms"]});
                self.publish(
                    &mut g,
                    kinds::MEETING_ENDED,
                    Some(id.to_owned()),
                    data,
                    true,
                );
            }
            MEETING_READY => {
                let Some(id) = id else { return };
                let data = json!({
                    "title": p["title"],
                    "duration_ms": p["duration_ms"],
                    "participants": p["participants"],
                });
                self.publish(
                    &mut g,
                    kinds::MEETING_READY,
                    Some(id.to_owned()),
                    data,
                    true,
                );
            }
            FEED_SEGMENT | TRANSCRIPT_SEGMENT => self.on_segment(&mut g, id, p),
            TRANSCRIPT_PARTIAL => {
                if !g.include_partials {
                    return;
                }
                let Some(m) = g.meeting.as_ref().filter(|m| Some(m.id.as_str()) == id) else {
                    return;
                };
                let key = p["speaker_key"].as_str().unwrap_or("");
                let known = !key.is_empty() && key != "s?";
                let data = json!({
                    "source": p["source"],
                    "speaker_key": known.then_some(key),
                    "speaker_label": if known { m.label(key) } else { "Speaker".to_owned() },
                    "is_me": key == "me",
                    "text": p["text"],
                });
                let id = m.id.clone();
                self.publish(&mut g, kinds::PARTIAL, Some(id), data, false);
            }
            SPEAKER_ACTIVE => {
                let Some(id) = id else { return };
                let data = json!({"name": p["name"], "available": p["available"]});
                self.publish(
                    &mut g,
                    kinds::SPEAKER_ACTIVE,
                    Some(id.to_owned()),
                    data,
                    false,
                );
            }
            MEETING_SPEAKERS_UPDATED => self.on_speakers(&mut g, id, p),
            FRAMES_KEPT => {
                let Some(id) = id else { return };
                let data = json!({
                    "index": p["index"],
                    "offset_ms": p["offset_ms"],
                    "path": p["path"],
                    "thumb_path": p["thumb_path"],
                    "window_title": p["window_title"],
                    "width": p["width"],
                    "height": p["height"],
                    // Present once snapshots carry recognised text.
                    "text": p.get("ocr_text").or_else(|| p.get("text")).cloned().unwrap_or(Value::Null),
                });
                self.publish(&mut g, kinds::SNAPSHOT, Some(id.to_owned()), data, true);
            }
            _ => {}
        }
    }

    fn on_segment(&self, g: &mut Inner, id: Option<&str>, p: &Value) {
        let (Some(id), Some(seg_id)) = (id, p["id"].as_str()) else {
            return;
        };
        let text = p["text"].as_str().unwrap_or("").trim();
        if text.is_empty() {
            return;
        }
        // A segment for a meeting we did not see start (the hub was created late): adopt it.
        if g.meeting.as_ref().is_none_or(|m| m.id != id) {
            if g.meeting.as_ref().is_some_and(|m| m.phase != Phase::Ended) {
                return;
            }
            g.meeting = Some(Meeting::new(id));
        }
        let m = g.meeting.as_mut().expect("set above");
        if !m.seen.insert(seg_id.to_owned()) {
            return;
        }
        m.segments += 1;
        let key = p["speaker_key"].as_str().unwrap_or("").to_owned();
        let offset_ms = p["offset_ms"].as_u64().unwrap_or(0);
        // The full line carries the name as written; learn it, and tell listeners when a key gets (or changes) one.
        let mut renamed = None;
        if let Some(name) = p["speaker"]
            .as_str()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            && m.names.get(&key).map(String::as_str) != Some(name)
        {
            let before = m.label(&key);
            m.names.insert(key.clone(), name.to_owned());
            if m.spoke.contains(&key) && before != name {
                renamed = Some(json!({
                    "speakers": [{"key": key, "name": name, "label": name}],
                    "relabels": [],
                    "renamed": [{"key": key, "from": before, "to": name}],
                }));
            }
        }
        let data = json!({
            "id": seg_id,
            "offset_ms": offset_ms,
            "duration_ms": p["duration_ms"].as_u64().unwrap_or(0),
            "started_at": m.started_at.map(|t| t + chrono::Duration::milliseconds(offset_ms as i64)),
            "source": p["source"],
            "speaker_key": key,
            "speaker": m.names.get(&key),
            "speaker_label": m.label(&key),
            "speaker_source": p.get("speaker_source").cloned().unwrap_or(Value::Null),
            "is_me": key == "me",
            "text": text,
            "truncated": p["truncated"].as_bool().unwrap_or(false),
        });
        m.spoke.insert(key);
        let id = m.id.clone();
        if let Some(r) = renamed {
            self.publish(g, kinds::SPEAKERS, Some(id.clone()), r, true);
        }
        self.publish(g, kinds::SEGMENT, Some(id), data, true);
    }

    fn on_speakers(&self, g: &mut Inner, id: Option<&str>, p: &Value) {
        let Some(id) = id else { return };
        let mut scratch = Meeting::new(id);
        let current = g.meeting.as_mut().filter(|m| m.id == id);
        let m = match current {
            Some(m) => m,
            // Clean-up of an earlier meeting while another records: report it without touching the live one.
            None => &mut scratch,
        };
        let mut speakers = Vec::new();
        let mut renamed = Vec::new();
        for s in p["speakers"].as_array().into_iter().flatten() {
            let Some(key) = s["key"].as_str() else {
                continue;
            };
            let name = s["name"].as_str().map(str::trim).filter(|n| !n.is_empty());
            let before = m.label(key);
            match name {
                Some(n) => m.names.insert(key.to_owned(), n.to_owned()),
                None => m.names.remove(key),
            };
            let label = m.label(key);
            if label != before {
                renamed.push(json!({"key": key, "from": before, "to": label}));
            }
            speakers.push(json!({"key": key, "name": name, "label": label}));
        }
        let relabels: Vec<_> = p["relabels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                let key = r["speaker_key"].as_str()?;
                Some(json!({
                    "segment_id": r["segment_id"],
                    "speaker_key": key,
                    "speaker_label": m.label(key),
                }))
            })
            .collect();
        if renamed.is_empty() && relabels.is_empty() {
            return;
        }
        let data = json!({"speakers": speakers, "relabels": relabels, "renamed": renamed});
        self.publish(g, kinds::SPEAKERS, Some(id.to_owned()), data, true);
    }

    // ───────────────────────── reading ─────────────────────────

    /// Newest durable sequence number (0 before the first event).
    pub fn latest(&self) -> u64 {
        self.inner.lock().next_seq - 1
    }

    /// Durable events after `cursor`, oldest first. `types` keeps only those event types (the cursor still moves
    /// past the others).
    pub fn since(&self, cursor: u64, limit: usize, types: Option<&[String]>) -> Page {
        let g = self.inner.lock();
        let latest = g.next_seq - 1;
        let reset = cursor > latest;
        let from = if reset { 0 } else { cursor };
        let oldest = g.ring.front().and_then(|e| e.seq).unwrap_or(latest + 1);
        let missed = !reset && from + 1 < oldest && latest >= oldest && from < latest;
        let limit = limit.clamp(1, PAGE_MAX);
        let start = g.ring.partition_point(|e| e.seq.unwrap_or(0) <= from);
        let mut events = Vec::new();
        let mut last = from.max(oldest.saturating_sub(1)).min(latest);
        let mut more = false;
        for e in g.ring.iter().skip(start) {
            if events.len() == limit {
                more = true;
                break;
            }
            last = e.seq.unwrap_or(last);
            if types.is_none_or(|t| t.iter().any(|k| *k == e.kind)) {
                events.push(e.clone());
            }
        }
        Page {
            epoch: self.epoch.clone(),
            cursor: last,
            latest,
            reset,
            missed,
            more,
            events,
        }
    }

    /// The cursor to read from so that the first segment returned is the live (or last) meeting's first one at or
    /// after `offset_ms`. With nothing that late yet, the newest cursor.
    pub fn cursor_for_offset(&self, offset_ms: u64) -> u64 {
        let g = self.inner.lock();
        let latest = g.next_seq - 1;
        let Some(id) = g.meeting.as_ref().map(|m| m.id.as_str()) else {
            return latest;
        };
        g.ring
            .iter()
            .find(|e| {
                e.kind == kinds::SEGMENT
                    && e.meeting_id.as_deref() == Some(id)
                    && e.data["offset_ms"].as_u64().unwrap_or(0) >= offset_ms
            })
            .and_then(|e| e.seq)
            .map_or(latest, |s| s - 1)
    }

    /// Like [`Hub::since`], but when nothing is waiting it holds on for up to `wait` for the next event.
    pub async fn wait_since(
        &self,
        cursor: u64,
        limit: usize,
        types: Option<&[String]>,
        wait: Duration,
    ) -> Page {
        let mut rx = self.tx.subscribe();
        let deadline = tokio::time::Instant::now() + wait;
        let mut cursor = cursor;
        loop {
            let page = self.since(cursor, limit, types);
            if !page.events.is_empty() || page.reset || page.missed {
                return page;
            }
            // Filtered-out events still move the cursor, so the next look starts after them.
            cursor = page.cursor;
            loop {
                match tokio::time::timeout_at(deadline, rx.recv()).await {
                    Err(_) | Ok(Err(broadcast::error::RecvError::Closed)) => return page,
                    Ok(Err(broadcast::error::RecvError::Lagged(_))) => break,
                    Ok(Ok(e)) if e.is_durable() => break,
                    Ok(Ok(_)) => {}
                }
            }
        }
    }

    /// The live meeting and the buffer's bounds.
    pub fn status(&self) -> Value {
        let g = self.inner.lock();
        json!({
            "epoch": self.epoch,
            "enabled": g.enabled,
            "cursor": g.next_seq - 1,
            "oldest": g.ring.front().and_then(|e| e.seq),
            "clients": self.clients.load(Ordering::Relaxed),
            "partials": g.include_partials,
            "cards": g.cards_enabled,
            "meeting": g.meeting.as_ref().map(Meeting::info),
        })
    }

    /// True while a meeting is being recorded (including the stop countdown).
    pub fn meeting_live(&self) -> bool {
        self.inner
            .lock()
            .meeting
            .as_ref()
            .is_some_and(|m| m.phase != Phase::Ended)
    }

    pub fn clients(&self) -> usize {
        self.clients.load(Ordering::Relaxed)
    }

    pub(crate) fn client_guard(self: &Arc<Self>) -> ClientGuard {
        self.clients.fetch_add(1, Ordering::Relaxed);
        ClientGuard(self.clone())
    }

    // ───────────────────────── cards ─────────────────────────

    /// Adds a card (or replaces the one with the same `dedupe_key`) and announces it.
    pub fn post_card(&self, new: NewCard) -> Result<Card> {
        let new = new.validated()?;
        let mut g = self.inner.lock();
        if !g.enabled {
            return Err(Error::Unavailable);
        }
        if !g.cards_enabled {
            return Err(Error::Invalid(
                "cards are turned off in Meetings Tracker's settings".into(),
            ));
        }
        let now = Instant::now();
        while g
            .card_times
            .front()
            .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60))
        {
            g.card_times.pop_front();
        }
        if g.card_times.len() >= CARDS_PER_MINUTE {
            return Err(Error::RateLimited);
        }
        g.card_times.push_back(now);

        let at = Utc::now();
        let meeting_id = g
            .meeting
            .as_ref()
            .filter(|m| m.phase != Phase::Ended)
            .map(|m| m.id.clone());
        let expires_at = new
            .ttl_s
            .map(|s| at + chrono::Duration::seconds(i64::from(s)));
        let existing = new.dedupe_key.as_ref().and_then(|k| {
            g.cards
                .iter()
                .position(|c| !c.dismissed && c.dedupe_key.as_ref() == Some(k))
        });
        let card = match existing {
            Some(i) => {
                let c = &mut g.cards[i];
                c.updated_at = at;
                c.kind = new.kind;
                c.title = new.title;
                c.body = new.body;
                c.url = new.url;
                c.actions = new.actions;
                c.source = new.source.or(c.source.take());
                c.expires_at = expires_at;
                c.segment_id = new.segment_id.or(c.segment_id.take());
                c.clone()
            }
            None => {
                let id = format!("card_{}", g.next_card);
                g.next_card += 1;
                let c = Card {
                    id,
                    created_at: at,
                    updated_at: at,
                    meeting_id: meeting_id.clone(),
                    kind: new.kind,
                    title: new.title,
                    body: new.body,
                    url: new.url,
                    actions: new.actions,
                    source: new.source,
                    expires_at,
                    dedupe_key: new.dedupe_key,
                    segment_id: new.segment_id,
                    dismissed: false,
                };
                if g.cards.len() == CARDS_KEPT {
                    g.cards.pop_front();
                }
                g.cards.push_back(c.clone());
                c
            }
        };
        let data = serde_json::to_value(&card).unwrap_or(Value::Null);
        self.publish(&mut g, kinds::CARD, card.meeting_id.clone(), data, true);
        Ok(card)
    }

    /// Takes a card down. `by` is `user`, `agent` or `expired`.
    pub fn dismiss_card(&self, id: &str, by: &str) -> Result<()> {
        let mut g = self.inner.lock();
        let c = g
            .cards
            .iter_mut()
            .find(|c| c.id == id && !c.dismissed)
            .ok_or(Error::NotFound)?;
        c.dismissed = true;
        let (meeting, data) = (
            c.meeting_id.clone(),
            json!({"id": c.id, "by": by, "dedupe_key": c.dedupe_key}),
        );
        self.publish(&mut g, kinds::CARD_DISMISSED, meeting, data, true);
        Ok(())
    }

    /// Records that the user pressed an action; returns the link to open, if the action has one.
    pub fn card_action(&self, id: &str, action_id: &str) -> Result<Option<String>> {
        let mut g = self.inner.lock();
        let c = g.cards.iter().find(|c| c.id == id).ok_or(Error::NotFound)?;
        let a = c
            .actions
            .iter()
            .find(|a| a.id == action_id)
            .ok_or(Error::NotFound)?;
        let (url, meeting) = (a.url.clone(), c.meeting_id.clone());
        let data = json!({
            "id": c.id,
            "action_id": a.id,
            "label": a.label,
            "dedupe_key": c.dedupe_key,
        });
        self.publish(&mut g, kinds::CARD_ACTION, meeting, data, true);
        Ok(url)
    }

    /// Cards that are up now, oldest first.
    pub fn cards(&self) -> Vec<Card> {
        let now = Utc::now();
        self.inner
            .lock()
            .cards
            .iter()
            .filter(|c| !c.dismissed && c.expires_at.is_none_or(|t| t > now))
            .cloned()
            .collect()
    }

    /// Dismisses cards whose lifetime has run out. Called on a timer.
    pub fn expire_cards(&self) {
        let now = Utc::now();
        let due: Vec<String> = self
            .inner
            .lock()
            .cards
            .iter()
            .filter(|c| !c.dismissed && c.expires_at.is_some_and(|t| t <= now))
            .map(|c| c.id.clone())
            .collect();
        for id in due {
            let _ = self.dismiss_card(&id, "expired");
        }
    }

    /// A `hello` event for a new stream.
    pub fn hello(&self) -> LiveEvent {
        LiveEvent {
            v: SCHEMA_VERSION,
            seq: None,
            ts: Utc::now(),
            kind: kinds::HELLO.to_owned(),
            meeting_id: None,
            data: json!({
                "server": "meetings-tracker",
                "version": env!("CARGO_PKG_VERSION"),
                "status": self.status(),
                "cards": self.cards(),
            }),
        }
    }
}

/// Counts a connected stream for as long as it lives.
pub(crate) struct ClientGuard(Arc<Hub>);

impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::Relaxed);
    }
}

/// An ordered, gap-free view of the feed for one reader. A reader that falls too far behind is caught up from
/// the replay buffer (ephemeral events it missed are gone).
pub struct Subscriber {
    hub: Arc<Hub>,
    rx: broadcast::Receiver<Arc<LiveEvent>>,
    last_seq: u64,
    backlog: VecDeque<Arc<LiveEvent>>,
    ephemeral: bool,
}

impl Subscriber {
    /// `since`: replay durable events after that cursor first (`None`: only what happens from now on).
    /// `ephemeral`: also deliver partials and other unnumbered events.
    pub fn new(hub: &Arc<Hub>, since: Option<u64>, ephemeral: bool) -> Self {
        // Subscribe before reading the buffer so nothing falls between the two; duplicates are dropped by number.
        let rx = hub.tx.subscribe();
        let mut s = Self {
            hub: hub.clone(),
            rx,
            last_seq: hub.latest(),
            backlog: VecDeque::new(),
            ephemeral,
        };
        if let Some(c) = since {
            s.last_seq = if c > hub.latest() { 0 } else { c };
            s.refill();
        }
        s
    }

    fn refill(&mut self) {
        loop {
            let from = self
                .backlog
                .back()
                .and_then(|e| e.seq)
                .unwrap_or(self.last_seq);
            let page = self.hub.since(from, PAGE_MAX, None);
            let more = page.more;
            self.backlog.extend(page.events);
            if !more {
                break;
            }
        }
    }

    /// Cursor of the last durable event handed out.
    pub fn cursor(&self) -> u64 {
        self.last_seq
    }

    /// The next event. Never returns if the hub goes away; callers race it against their own shutdown.
    pub async fn next(&mut self) -> Arc<LiveEvent> {
        loop {
            if let Some(e) = self.backlog.pop_front() {
                if let Some(s) = e.seq {
                    if s <= self.last_seq {
                        continue;
                    }
                    self.last_seq = s;
                }
                return e;
            }
            match self.rx.recv().await {
                Ok(e) => match e.seq {
                    Some(s) if s <= self.last_seq => {}
                    Some(s) => {
                        self.last_seq = s;
                        return e;
                    }
                    None if self.ephemeral => return e,
                    None => {}
                },
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::debug!(
                        skipped = n,
                        "live feed: reader fell behind, catching up from the buffer"
                    );
                    self.refill();
                }
                Err(broadcast::error::RecvError::Closed) => std::future::pending::<()>().await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::CardAction;

    fn hub() -> Arc<Hub> {
        let h = Hub::new();
        h.set_options(true, true, true);
        h
    }

    fn start(h: &Hub, id: &str) {
        h.ingest(
            app_events::CALL_DETECTED,
            &json!({"call_id": "c1", "title": "Weekly sync", "app": "teams"}),
        );
        h.ingest(
            app_events::RECORDING_STARTED,
            &json!({"meeting_id": id, "started_at": "2026-12-03T10:00:00Z", "app": "teams", "call_id": "c1"}),
        );
    }

    fn line(id: &str, seg: &str, key: &str, name: Option<&str>, offset: u64, text: &str) -> Value {
        json!({
            "meeting_id": id, "id": seg, "offset_ms": offset, "duration_ms": 1500, "source": "system",
            "speaker_key": key, "speaker": name, "speaker_source": "ax", "text": text, "truncated": false,
        })
    }

    fn kinds_of(p: &Page) -> Vec<&str> {
        p.events.iter().map(|e| e.kind.as_str()).collect()
    }

    #[test]
    fn nothing_is_kept_while_off() {
        let h = Hub::new();
        start(&h, "m1");
        h.ingest(
            app_events::FEED_SEGMENT,
            &line("m1", "s-1", "s1", Some("Priya"), 0, "hello"),
        );
        assert_eq!(h.latest(), 0);
        assert!(h.since(0, 10, None).events.is_empty());
        assert!(matches!(
            h.post_card(NewCard {
                title: "x".into(),
                ..Default::default()
            }),
            Err(Error::Unavailable)
        ));
    }

    #[test]
    fn turning_on_mid_meeting_announces_it() {
        let h = Hub::new();
        start(&h, "m1");
        h.set_options(true, true, true);
        let p = h.since(0, 10, None);
        assert_eq!(kinds_of(&p), [kinds::MEETING_STARTED]);
        assert_eq!(p.events[0].data["resumed"], true);
        assert_eq!(p.events[0].data["title"], "Weekly sync");
    }

    #[test]
    fn turning_off_forgets_the_buffer() {
        let h = hub();
        start(&h, "m1");
        h.ingest(
            app_events::FEED_SEGMENT,
            &line("m1", "s-1", "s1", None, 0, "secret"),
        );
        h.set_options(false, true, true);
        assert!(h.since(0, 10, None).events.is_empty());
    }

    #[test]
    fn segments_carry_names_and_absolute_time() {
        let h = hub();
        start(&h, "m1");
        h.ingest(
            app_events::FEED_SEGMENT,
            &line("m1", "s-1", "s1", Some("Priya"), 61_000, " hello there "),
        );
        h.ingest(
            app_events::FEED_SEGMENT,
            &line("m1", "s-2", "me", None, 63_000, "hi"),
        );
        h.ingest(
            app_events::FEED_SEGMENT,
            &line("m1", "s-3", "s2", None, 65_000, "who"),
        );
        let p = h.since(0, 10, Some(&[kinds::SEGMENT.to_owned()]));
        assert_eq!(p.events.len(), 3);
        let d = &p.events[0].data;
        assert_eq!(d["speaker"], "Priya");
        assert_eq!(d["speaker_label"], "Priya");
        assert_eq!(d["text"], "hello there");
        assert_eq!(d["started_at"], "2026-12-03T10:01:01Z");
        assert_eq!(d["is_me"], false);
        assert_eq!(p.events[1].data["speaker_label"], "Me");
        assert_eq!(p.events[1].data["is_me"], true);
        assert_eq!(p.events[2].data["speaker_label"], "Speaker 2");
        assert_eq!(p.cursor, 4);
        assert_eq!(
            crate::event::render_text(p.events.iter().map(Arc::as_ref)),
            "[01:01] Priya: hello there\n[01:03] Me: hi\n[01:05] Speaker 2: who\n"
        );
    }

    #[test]
    fn the_window_event_is_a_fallback_not_a_duplicate() {
        let h = hub();
        start(&h, "m1");
        h.ingest(
            app_events::FEED_SEGMENT,
            &line("m1", "s-1", "s1", Some("Priya"), 0, "one"),
        );
        // The same segment as the app sends it to its windows (no name).
        h.ingest(
            app_events::TRANSCRIPT_SEGMENT,
            &line("m1", "s-1", "s1", None, 0, "one"),
        );
        // Only the window event (an app build without the feed hook): still published, name from memory.
        h.ingest(
            app_events::TRANSCRIPT_SEGMENT,
            &line("m1", "s-2", "s1", None, 2000, "two"),
        );
        let p = h.since(0, 10, Some(&[kinds::SEGMENT.to_owned()]));
        assert_eq!(p.events.len(), 2);
        assert_eq!(p.events[1].data["speaker_label"], "Priya");
    }

    #[test]
    fn a_name_learned_later_is_announced_once() {
        let h = hub();
        start(&h, "m1");
        h.ingest(
            app_events::FEED_SEGMENT,
            &line("m1", "s-1", "s1", None, 0, "one"),
        );
        h.ingest(
            app_events::FEED_SEGMENT,
            &line("m1", "s-2", "s1", Some("Priya"), 2000, "two"),
        );
        h.ingest(
            app_events::FEED_SEGMENT,
            &line("m1", "s-3", "s1", Some("Priya"), 4000, "three"),
        );
        let p = h.since(0, 10, None);
        assert_eq!(
            kinds_of(&p),
            [
                kinds::MEETING_STARTED,
                kinds::SEGMENT,
                kinds::SPEAKERS,
                kinds::SEGMENT,
                kinds::SEGMENT
            ]
        );
        assert_eq!(
            p.events[2].data["renamed"][0],
            json!({"key": "s1", "from": "Speaker 1", "to": "Priya"})
        );
    }

    #[test]
    fn speaker_updates_relabel() {
        let h = hub();
        start(&h, "m1");
        h.ingest(
            app_events::FEED_SEGMENT,
            &line("m1", "s-1", "s1", None, 0, "one"),
        );
        h.ingest(
            app_events::MEETING_SPEAKERS_UPDATED,
            &json!({
                "meeting_id": "m1",
                "speakers": [{"key": "s1", "name": "Dana"}, {"key": "s2", "name": null}],
                "relabels": [{"segment_id": "s-1", "speaker_key": "s1"}],
            }),
        );
        let p = h.since(0, 10, Some(&[kinds::SPEAKERS.to_owned()]));
        assert_eq!(p.events.len(), 1);
        let d = &p.events[0].data;
        assert_eq!(
            d["renamed"],
            json!([{"key": "s1", "from": "Speaker 1", "to": "Dana"}])
        );
        assert_eq!(d["relabels"][0]["speaker_label"], "Dana");
        // Nothing changed: no event.
        h.ingest(
            app_events::MEETING_SPEAKERS_UPDATED,
            &json!({"meeting_id": "m1", "speakers": [{"key": "s1", "name": "Dana"}], "relabels": []}),
        );
        assert_eq!(
            h.since(0, 10, Some(&[kinds::SPEAKERS.to_owned()]))
                .events
                .len(),
            1
        );
    }

    #[test]
    fn lifecycle_and_the_sound_check() {
        let h = hub();
        h.ingest(
            app_events::RECORDING_STARTED,
            &json!({"meeting_id": "test", "started_at": "2026-12-03T10:00:00Z"}),
        );
        assert_eq!(
            h.latest(),
            0,
            "the onboarding sound check stays out of the feed"
        );
        start(&h, "m1");
        assert!(h.meeting_live());
        h.ingest(
            app_events::RECORDING_GRACE,
            &json!({"meeting_id": "m1", "ends_at": "2026-12-03T10:30:00Z"}),
        );
        h.ingest(
            app_events::RECORDING_GRACE_CANCELLED,
            &json!({"meeting_id": "m1"}),
        );
        h.ingest(
            app_events::MEETING_UPDATED,
            &json!({"id": "m1", "title": "Renamed"}),
        );
        h.ingest(app_events::RECORDING_FINISHED, &json!({"meeting_id": "m1", "ended_at": "2026-12-03T10:31:00Z", "duration_ms": 1_860_000}));
        h.ingest(app_events::MEETING_READY, &json!({"meeting_id": "m1", "title": "Renamed", "duration_ms": 1_860_000, "participants": ["Priya"]}));
        assert!(!h.meeting_live());
        assert_eq!(
            kinds_of(&h.since(0, 20, None)),
            [
                kinds::MEETING_STARTED,
                kinds::MEETING_ENDING,
                kinds::MEETING_RESUMED,
                kinds::MEETING_UPDATED,
                kinds::MEETING_ENDED,
                kinds::MEETING_READY
            ]
        );
    }

    #[test]
    fn paging_cursors_and_resets() {
        let h = hub();
        start(&h, "m1");
        for i in 0..5 {
            h.ingest(
                app_events::FEED_SEGMENT,
                &line("m1", &format!("s-{i}"), "s1", None, i * 1000, "x"),
            );
        }
        let p = h.since(0, 2, None);
        assert_eq!(
            (p.events.len(), p.cursor, p.more, p.latest),
            (2, 2, true, 6)
        );
        let p = h.since(p.cursor, 100, None);
        assert_eq!((p.events.len(), p.cursor, p.more), (4, 6, false));
        let p = h.since(6, 100, None);
        assert!(p.events.is_empty() && !p.reset && !p.missed);
        // A cursor from another run of the app.
        let p = h.since(999, 100, None);
        assert!(p.reset);
        assert_eq!(p.events.len(), 6);
        // A filter still moves the cursor past what it hides.
        let p = h.since(0, 100, Some(&["snapshot".to_owned()]));
        assert_eq!((p.events.len(), p.cursor), (0, 6));
        // since_ms lands just before the first segment at or after the offset.
        let c = h.cursor_for_offset(3000);
        let p = h.since(c, 100, None);
        assert_eq!(p.events[0].data["offset_ms"], 3000);
        assert_eq!(h.cursor_for_offset(60_000), h.latest());
    }

    #[test]
    fn partials_are_live_only_and_optional() {
        let h = hub();
        start(&h, "m1");
        let mut sub = Subscriber::new(&h, None, true);
        h.ingest(
            app_events::TRANSCRIPT_PARTIAL,
            &json!({"meeting_id": "m1", "source": "system", "speaker_key": "s?", "text": "hel"}),
        );
        assert_eq!(h.latest(), 1, "partials take no sequence number");
        let e = futures::executor::block_on(sub.next());
        assert_eq!(e.kind, kinds::PARTIAL);
        assert_eq!(e.seq, None);
        assert_eq!(e.data["speaker_key"], Value::Null);
        h.set_options(true, false, true);
        let before = h.tx.len();
        h.ingest(
            app_events::TRANSCRIPT_PARTIAL,
            &json!({"meeting_id": "m1", "source": "system", "speaker_key": "s1", "text": "hel"}),
        );
        assert_eq!(h.tx.len(), before);
    }

    #[tokio::test]
    async fn a_reader_that_falls_behind_is_caught_up_in_order() {
        let h = hub();
        start(&h, "m1");
        let mut sub = Subscriber::new(&h, Some(0), false);
        let n = BROADCAST_CAPACITY as u64 + 500;
        for i in 0..n {
            h.ingest(
                app_events::FEED_SEGMENT,
                &line("m1", &format!("s-{i}"), "s1", None, i, "x"),
            );
        }
        let mut expect = 1;
        while expect <= n + 1 {
            let e = sub.next().await;
            assert_eq!(e.seq, Some(expect));
            expect += 1;
        }
    }

    #[tokio::test]
    async fn long_poll_returns_on_the_next_event_or_times_out() {
        let h = hub();
        start(&h, "m1");
        let t = std::time::Instant::now();
        let p = h.wait_since(1, 10, None, Duration::from_millis(80)).await;
        assert!(p.events.is_empty());
        assert!(t.elapsed() >= Duration::from_millis(70));
        let h2 = h.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            h2.ingest(
                app_events::FEED_SEGMENT,
                &line("m1", "s-1", "s1", None, 0, "now"),
            );
        });
        let p = h.wait_since(1, 10, None, Duration::from_secs(5)).await;
        assert_eq!(p.events.len(), 1);
        assert_eq!(p.cursor, 2);
    }

    #[test]
    fn cards_post_replace_act_and_dismiss() {
        let h = hub();
        start(&h, "m1");
        let c = h
            .post_card(NewCard {
                title: "Q3 revenue was $4.2M".into(),
                dedupe_key: Some("q3".into()),
                actions: vec![CardAction {
                    id: "open".into(),
                    label: "Open".into(),
                    url: Some("https://example.com/q3".into()),
                }],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(c.meeting_id.as_deref(), Some("m1"));
        let c2 = h
            .post_card(NewCard {
                title: "Q3 revenue was $4.3M".into(),
                dedupe_key: Some("q3".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(c2.id, c.id, "same key replaces in place");
        assert_eq!(h.cards().len(), 1);
        assert!(
            matches!(h.card_action(&c.id, "open"), Err(Error::NotFound)),
            "the replacement had no actions"
        );
        let c3 = h
            .post_card(NewCard {
                title: "Doc".into(),
                actions: vec![CardAction {
                    id: "open".into(),
                    label: "Open".into(),
                    url: Some("https://example.com/d".into()),
                }],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            h.card_action(&c3.id, "open").unwrap().as_deref(),
            Some("https://example.com/d")
        );
        h.dismiss_card(&c.id, "user").unwrap();
        assert!(matches!(
            h.dismiss_card(&c.id, "user"),
            Err(Error::NotFound)
        ));
        assert_eq!(h.cards().len(), 1);
        let p = h.since(1, 20, None);
        assert_eq!(
            kinds_of(&p),
            [
                kinds::CARD,
                kinds::CARD,
                kinds::CARD,
                kinds::CARD_ACTION,
                kinds::CARD_DISMISSED
            ]
        );
        assert_eq!(p.events[4].data["by"], "user");
    }

    #[test]
    fn cards_are_rate_limited_and_can_be_switched_off() {
        let h = hub();
        for i in 0..CARDS_PER_MINUTE {
            h.post_card(NewCard {
                title: format!("c{i}"),
                ..Default::default()
            })
            .unwrap();
        }
        assert!(matches!(
            h.post_card(NewCard {
                title: "one more".into(),
                ..Default::default()
            }),
            Err(Error::RateLimited)
        ));
        let h = hub();
        h.set_options(true, true, false);
        assert!(matches!(
            h.post_card(NewCard {
                title: "x".into(),
                ..Default::default()
            }),
            Err(Error::Invalid(_))
        ));
    }

    #[test]
    fn cards_expire() {
        let h = hub();
        let c = h
            .post_card(NewCard {
                title: "brief".into(),
                ttl_s: Some(1),
                ..Default::default()
            })
            .unwrap();
        h.inner.lock().cards[0].expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
        assert!(h.cards().is_empty());
        h.expire_cards();
        let p = h.since(0, 10, Some(&[kinds::CARD_DISMISSED.to_owned()]));
        assert_eq!(
            p.events[0].data,
            json!({"id": c.id, "by": "expired", "dedupe_key": null})
        );
    }

    #[test]
    fn labels() {
        assert_eq!(label_for("me", None), "Me");
        assert_eq!(label_for("me", Some("Mihir")), "Mihir");
        assert_eq!(label_for("s12", Some("  ")), "Speaker 12");
        assert_eq!(label_for("weird", None), "Speaker");
    }
}
