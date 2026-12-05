//! Search by meaning (docs/SEARCH.md): passages of each meeting, their embedding vectors, and the tables that hold
//! them.
//!
//! The tables here are *not* part of the versioned schema in [`super::schema`]: they are a cache derived from the
//! `segments` and `frames` tables, created on demand with `IF NOT EXISTS`, and safe to drop at any time. That keeps
//! them out of the migration sequence, which other features extend.

use std::sync::Arc;

use camino::{Utf8Path, Utf8PathBuf};
use rusqlite::{Connection, OptionalExtension, params};

use super::Index;
use crate::Result;
use crate::ids::MeetingId;

/// Cache tables for search by meaning. Idempotent.
pub const SEMANTIC_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS search_chunks (
  id           INTEGER PRIMARY KEY,
  meeting_id   TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  kind         TEXT NOT NULL,           -- 'speech' | 'screen'
  offset_ms    INTEGER NOT NULL,
  end_ms       INTEGER NOT NULL,
  speaker_name TEXT NOT NULL DEFAULT '',
  text         TEXT NOT NULL,
  frame_file   TEXT,
  vec          BLOB NOT NULL            -- little-endian f32, L2-normalised
);
CREATE INDEX IF NOT EXISTS search_chunks_meeting ON search_chunks(meeting_id, offset_ms);
CREATE TABLE IF NOT EXISTS search_embed_state (
  meeting_id TEXT PRIMARY KEY REFERENCES meetings(id) ON DELETE CASCADE,
  stamp      TEXT NOT NULL,
  model      TEXT NOT NULL
);
"#;

/// A speech passage is closed once it has this many words...
pub const CHUNK_MAX_WORDS: usize = 70;
/// ...or spans this long...
pub const CHUNK_MAX_MS: u64 = 60_000;
/// ...or the next segment starts after a pause this long, or the speaker changes.
pub const CHUNK_GAP_MS: u64 = 15_000;
/// Passages shorter than this many words say too little to be found by meaning.
pub const CHUNK_MIN_WORDS: usize = 4;
/// Screen text longer than this is cut before embedding (a slide's first lines carry its topic).
pub const SCREEN_TEXT_MAX_CHARS: usize = 800;
/// Directory under the models directory that holds embedding models, one folder per model.
pub const SEARCH_MODELS_SUBDIR: &str = "search";
/// The model `scripts/fetch-search-model.sh` installs.
pub const DEFAULT_SEARCH_MODEL: &str = "potion-base-8M";

/// Turns text into vectors. Implementations must be deterministic for a given [`Embedder::id`].
pub trait Embedder: Send + Sync {
    /// Identifies the model; stored with the vectors so a model change re-embeds everything.
    fn id(&self) -> &str;
    /// One vector per text. Vectors need not be normalised.
    fn embed(&self, texts: &[String]) -> Vec<Vec<f32>>;
}

/// Shared handle to an embedder.
pub type SharedEmbedder = Arc<dyn Embedder>;

/// A model-free embedder: hashed bag of word stems. It only relates texts that share words, so it is no substitute
/// for a real model; it exists for tests and for exercising the pipeline without model files.
#[derive(Clone, Debug)]
pub struct HashEmbedder {
    dim: usize,
}

impl HashEmbedder {
    pub fn new(dim: usize) -> Self {
        Self { dim: dim.max(8) }
    }
}

impl Default for HashEmbedder {
    fn default() -> Self {
        Self::new(256)
    }
}

impl Embedder for HashEmbedder {
    fn id(&self) -> &str {
        "hash-bow-v1"
    }

    fn embed(&self, texts: &[String]) -> Vec<Vec<f32>> {
        texts
            .iter()
            .map(|t| {
                let mut v = vec![0f32; self.dim];
                for w in super::query_lang::words(t) {
                    let stem = super::query_lang::stem(&w);
                    // FNV-1a
                    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                    for b in stem.bytes() {
                        h ^= u64::from(b);
                        h = h.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                    v[(h % self.dim as u64) as usize] += 1.0;
                }
                v
            })
            .collect()
    }
}

/// Model2Vec static embeddings loaded from a local folder (`model.safetensors`, `tokenizer.json`, `config.json`).
#[cfg(feature = "semantic")]
pub struct Model2VecEmbedder {
    id: String,
    model: model2vec_rs::model::StaticModel,
}

#[cfg(feature = "semantic")]
impl Model2VecEmbedder {
    /// Loads the model in `dir`. Never touches the network.
    pub fn load(dir: &Utf8Path) -> std::result::Result<Self, String> {
        let model = model2vec_rs::model::StaticModel::from_pretrained(
            dir.as_std_path(),
            None,
            Some(true),
            None,
        )
        .map_err(|e| format!("search model {dir}: {e:#}"))?;
        let name = dir.file_name().unwrap_or("model");
        Ok(Self {
            id: format!("model2vec/{name}"),
            model,
        })
    }
}

#[cfg(feature = "semantic")]
impl Embedder for Model2VecEmbedder {
    fn id(&self) -> &str {
        &self.id
    }

    fn embed(&self, texts: &[String]) -> Vec<Vec<f32>> {
        self.model.encode(texts)
    }
}

/// The installed embedding model folder, if any: `<models_dir>/search/potion-base-8M` first, else the first folder
/// under `<models_dir>/search` that has a `model.safetensors`.
pub fn find_search_model(models_dir: &Utf8Path) -> Option<Utf8PathBuf> {
    let base = models_dir.join(SEARCH_MODELS_SUBDIR);
    let complete = |d: &Utf8Path| {
        ["model.safetensors", "tokenizer.json", "config.json"]
            .iter()
            .all(|f| d.join(f).is_file())
    };
    let preferred = base.join(DEFAULT_SEARCH_MODEL);
    if complete(&preferred) {
        return Some(preferred);
    }
    let mut dirs: Vec<Utf8PathBuf> = base
        .read_dir_utf8()
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path().to_owned())
        .filter(|p| complete(p))
        .collect();
    dirs.sort();
    dirs.into_iter().next()
}

/// Loads the installed embedding model. `None` when no model is installed, the build has no model support, or the
/// files cannot be read (logged); search then works by keywords only.
pub fn load_search_model(models_dir: &Utf8Path) -> Option<SharedEmbedder> {
    let dir = find_search_model(models_dir)?;
    #[cfg(feature = "semantic")]
    {
        match Model2VecEmbedder::load(&dir) {
            Ok(m) => {
                tracing::info!(model = %dir, "search model loaded");
                Some(Arc::new(m))
            }
            Err(e) => {
                tracing::warn!(error = %e, "search model unusable; keyword search only");
                None
            }
        }
    }
    #[cfg(not(feature = "semantic"))]
    {
        tracing::debug!(model = %dir, "search model present but this build has no `semantic` feature");
        None
    }
}

/// L2-normalises `v` in place; a zero vector stays zero.
pub fn normalise(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > f32::EPSILON {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

/// Vector to little-endian bytes.
pub fn vec_to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// Dot product of `query` with the vector stored in `blob`; `None` when the sizes differ.
pub fn dot_blob(query: &[f32], blob: &[u8]) -> Option<f32> {
    if blob.len() != query.len() * 4 {
        return None;
    }
    Some(
        blob.chunks_exact(4)
            .zip(query)
            .map(|(b, q)| f32::from_le_bytes([b[0], b[1], b[2], b[3]]) * q)
            .sum(),
    )
}

/// One passage to embed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub kind: ChunkKind,
    pub offset_ms: u64,
    pub end_ms: u64,
    pub speaker_name: String,
    pub text: String,
    pub frame_file: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkKind {
    Speech,
    Screen,
}

impl ChunkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Speech => "speech",
            Self::Screen => "screen",
        }
    }
}

/// A transcript row as far as chunking is concerned.
#[derive(Clone, Debug)]
pub struct SpeechRow {
    pub offset_ms: u64,
    pub duration_ms: u64,
    pub speaker_name: String,
    pub text: String,
}

/// Groups consecutive segments of one speaker into passages (see the `CHUNK_*` constants).
pub fn chunk_speech(rows: &[SpeechRow]) -> Vec<Chunk> {
    let mut out: Vec<Chunk> = Vec::new();
    let mut cur: Option<(Chunk, usize)> = None;
    let close = |cur: &mut Option<(Chunk, usize)>, out: &mut Vec<Chunk>| {
        if let Some((chunk, words)) = cur.take()
            && words >= CHUNK_MIN_WORDS
        {
            out.push(chunk);
        }
    };
    for r in rows {
        let text = r.text.trim();
        if text.is_empty() {
            continue;
        }
        let n = text.split_whitespace().count();
        let end = r.offset_ms.saturating_add(r.duration_ms);
        let fits = cur.as_ref().is_some_and(|(c, words)| {
            c.speaker_name == r.speaker_name
                && r.offset_ms.saturating_sub(c.end_ms) <= CHUNK_GAP_MS
                && end.saturating_sub(c.offset_ms) <= CHUNK_MAX_MS
                && words + n <= CHUNK_MAX_WORDS
        });
        if !fits {
            close(&mut cur, &mut out);
        }
        match cur.as_mut() {
            Some((c, words)) => {
                c.text.push(' ');
                c.text.push_str(text);
                c.end_ms = c.end_ms.max(end);
                *words += n;
            }
            None => {
                cur = Some((
                    Chunk {
                        kind: ChunkKind::Speech,
                        offset_ms: r.offset_ms,
                        end_ms: end,
                        speaker_name: r.speaker_name.clone(),
                        text: text.to_owned(),
                        frame_file: None,
                    },
                    n,
                ));
            }
        }
    }
    close(&mut cur, &mut out);
    out
}

/// What [`Index::embed_pending`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EmbedStats {
    /// Meetings embedded in this call.
    pub meetings: u32,
    /// Passages written in this call.
    pub chunks: u32,
    /// Meetings still waiting.
    pub remaining: u32,
}

/// True when `table` exists.
pub(super) fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type IN ('table', 'view') AND name = ?1",
        [table],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

/// True when `table` has a column named `column`.
pub(super) fn column_exists(conn: &Connection, table: &str, column: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2",
        [table, column],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

/// The column of `frames` that holds on-screen text, when the index has one (added by the snapshot OCR work).
pub(super) fn frames_text_column(conn: &Connection) -> Option<&'static str> {
    ["ocr_text", "text"]
        .into_iter()
        .find(|c| column_exists(conn, "frames", c))
}

/// `(meeting id, stamp)` of meetings whose passages are missing or stale for `model`. Meetings that are still
/// being recorded or processed are left for later.
fn pending(conn: &Connection, model: &str, limit: u32) -> Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT m.id, m.segment_count || ':' || m.frame_count || ':' || m.indexed_mtime
         FROM meetings m LEFT JOIN search_embed_state e ON e.meeting_id = m.id
         WHERE m.processing IS NULL AND m.unreadable = 0
           AND (e.meeting_id IS NULL OR e.model <> ?1
                OR e.stamp <> m.segment_count || ':' || m.frame_count || ':' || m.indexed_mtime)
         ORDER BY m.started_at_unix DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![model, limit], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn meeting_chunks(conn: &Connection, id: &str) -> Result<Vec<Chunk>> {
    let mut stmt = conn.prepare_cached(
        "SELECT offset_ms, duration_ms, speaker_name, text FROM segments WHERE meeting_id = ?1
         ORDER BY offset_ms, seg_id",
    )?;
    let rows: Vec<SpeechRow> = stmt
        .query_map([id], |r| {
            Ok(SpeechRow {
                offset_ms: u64::try_from(r.get::<_, i64>(0)?).unwrap_or(0),
                duration_ms: u64::try_from(r.get::<_, i64>(1)?).unwrap_or(0),
                speaker_name: r.get(2)?,
                text: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut chunks = chunk_speech(&rows);

    if let Some(col) = frames_text_column(conn) {
        let mut stmt = conn.prepare(&format!(
            "SELECT offset_ms, file, COALESCE({col}, '') FROM frames WHERE meeting_id = ?1 ORDER BY offset_ms"
        ))?;
        let frames = stmt.query_map([id], |r| {
            Ok((
                u64::try_from(r.get::<_, i64>(0)?).unwrap_or(0),
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut last = String::new();
        for f in frames {
            let (offset_ms, file, text) = f?;
            let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let text: String = text.chars().take(SCREEN_TEXT_MAX_CHARS).collect();
            // Consecutive snapshots of the same slide carry the same text: keep the first.
            if text.split_whitespace().count() < CHUNK_MIN_WORDS || text == last {
                continue;
            }
            last.clone_from(&text);
            chunks.push(Chunk {
                kind: ChunkKind::Screen,
                offset_ms,
                end_ms: offset_ms,
                speaker_name: String::new(),
                text,
                frame_file: Some(file),
            });
        }
    }
    Ok(chunks)
}

impl Index {
    /// Creates the cache tables for search by meaning (read-write connections only).
    pub fn ensure_semantic_schema(&mut self) -> Result<()> {
        if !self.is_read_only() {
            self.connection().execute_batch(SEMANTIC_SCHEMA)?;
        }
        Ok(())
    }

    /// True when the cache tables exist (a read-only connection cannot create them).
    pub fn has_semantic_tables(&self) -> bool {
        table_exists(self.connection(), "search_chunks")
            && table_exists(self.connection(), "search_embed_state")
    }

    /// Number of meetings whose passages are missing or stale for `model`.
    pub fn embed_pending_count(&self, model: &str) -> Result<u32> {
        if !self.has_semantic_tables() {
            return Ok(0);
        }
        Ok(u32::try_from(pending(self.connection(), model, u32::MAX)?.len()).unwrap_or(u32::MAX))
    }

    /// Embeds up to `max_meetings` meetings that need it, newest first. Each meeting is written in its own
    /// transaction, so the call can be repeated (or interrupted) freely.
    pub fn embed_pending(
        &mut self,
        embedder: &dyn Embedder,
        max_meetings: u32,
    ) -> Result<EmbedStats> {
        self.ensure_semantic_schema()?;
        let model = embedder.id().to_owned();
        let todo = pending(self.connection(), &model, max_meetings)?;
        let mut stats = EmbedStats::default();
        for (id, stamp) in todo {
            let chunks = meeting_chunks(self.connection(), &id)?;
            let texts: Vec<String> = chunks.iter().map(|c| c.text.clone()).collect();
            let mut vectors = if texts.is_empty() {
                Vec::new()
            } else {
                embedder.embed(&texts)
            };
            if vectors.len() != chunks.len() {
                tracing::warn!(meeting = %id, "embedder returned {} vectors for {} passages", vectors.len(), chunks.len());
                continue;
            }
            let tx = self.conn.transaction()?;
            tx.execute("DELETE FROM search_chunks WHERE meeting_id = ?1", [&id])?;
            {
                let mut insert = tx.prepare_cached(
                    "INSERT INTO search_chunks (meeting_id, kind, offset_ms, end_ms, speaker_name, text, frame_file, vec)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )?;
                for (c, v) in chunks.iter().zip(vectors.iter_mut()) {
                    normalise(v);
                    insert.execute(params![
                        id,
                        c.kind.as_str(),
                        i64::try_from(c.offset_ms).unwrap_or(i64::MAX),
                        i64::try_from(c.end_ms).unwrap_or(i64::MAX),
                        c.speaker_name,
                        c.text,
                        c.frame_file,
                        vec_to_blob(v),
                    ])?;
                }
            }
            tx.execute(
                "INSERT INTO search_embed_state (meeting_id, stamp, model) VALUES (?1, ?2, ?3)
                 ON CONFLICT(meeting_id) DO UPDATE SET stamp = excluded.stamp, model = excluded.model",
                params![id, stamp, model],
            )?;
            tx.commit()?;
            stats.meetings += 1;
            stats.chunks += u32::try_from(chunks.len()).unwrap_or(u32::MAX);
        }
        stats.remaining = self.embed_pending_count(&model)?;
        Ok(stats)
    }

    /// Drops every stored passage (e.g. before switching models by hand). They are rebuilt by `embed_pending`.
    pub fn clear_embeddings(&mut self) -> Result<()> {
        if self.has_semantic_tables() && !self.is_read_only() {
            self.connection()
                .execute_batch("DELETE FROM search_chunks; DELETE FROM search_embed_state;")?;
        }
        Ok(())
    }

    /// Passages stored for `id` (tests and diagnostics).
    pub fn chunk_count(&self, id: &MeetingId) -> Result<u32> {
        if !self.has_semantic_tables() {
            return Ok(0);
        }
        Ok(self.connection().query_row(
            "SELECT COUNT(*) FROM search_chunks WHERE meeting_id = ?1",
            [id.as_str()],
            |r| r.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(offset_s: u64, speaker: &str, text: &str) -> SpeechRow {
        SpeechRow {
            offset_ms: offset_s * 1000,
            duration_ms: 4_000,
            speaker_name: speaker.into(),
            text: text.into(),
        }
    }

    #[test]
    fn chunks_break_on_speaker_gap_and_size() {
        let rows = vec![
            row(0, "Priya", "we should move the migration date"),
            row(5, "Priya", "to the second week of January"),
            row(10, "Dana", "that works for the platform team as well"),
            row(
                60,
                "Dana",
                "one more thing about the budget review next week",
            ),
            row(64, "Dana", "ok"),
            row(200, "Dana", "yes"),
        ];
        let chunks = chunk_speech(&rows);
        assert_eq!(chunks.len(), 3);
        assert_eq!(
            chunks[0].text,
            "we should move the migration date to the second week of January"
        );
        assert_eq!((chunks[0].offset_ms, chunks[0].end_ms), (0, 9_000));
        assert_eq!(chunks[1].speaker_name, "Dana");
        assert!(chunks[2].text.ends_with("next week ok"));
        // A lone "yes" is too short to keep.
        assert!(chunks.iter().all(|c| c.text != "yes"));

        let long: Vec<SpeechRow> = (0..30)
            .map(|i| row(i * 4, "Priya", "one two three four five six"))
            .collect();
        let chunks = chunk_speech(&long);
        assert!(chunks.len() >= 3);
        assert!(
            chunks
                .iter()
                .all(|c| c.text.split_whitespace().count() <= CHUNK_MAX_WORDS)
        );
        assert!(
            chunks
                .iter()
                .all(|c| c.end_ms - c.offset_ms <= CHUNK_MAX_MS)
        );
    }

    #[test]
    fn blobs_round_trip_and_reject_wrong_sizes() {
        let mut v = vec![3.0f32, 4.0, 0.0];
        normalise(&mut v);
        let blob = vec_to_blob(&v);
        let d = dot_blob(&v, &blob).expect("dot");
        assert!((d - 1.0).abs() < 1e-6);
        assert_eq!(dot_blob(&[1.0, 0.0], &blob), None);
        let mut zero = vec![0f32; 4];
        normalise(&mut zero);
        assert_eq!(zero, vec![0f32; 4]);
    }

    #[test]
    fn hash_embedder_relates_shared_words() {
        let e = HashEmbedder::new(8192);
        let mut v = e.embed(&[
            "the pricing decision was delayed".into(),
            "we decided on prices".into(),
            "lunch order for friday".into(),
        ]);
        v.iter_mut().for_each(|x| normalise(x));
        let sim = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        assert!(
            sim(&v[0], &v[1]) > sim(&v[0], &v[2]),
            "{} {}",
            sim(&v[0], &v[1]),
            sim(&v[0], &v[2])
        );
    }

    #[test]
    fn model_lookup_prefers_the_default() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = Utf8Path::from_path(tmp.path()).expect("utf8");
        assert_eq!(find_search_model(root), None);
        for name in ["aaa", DEFAULT_SEARCH_MODEL] {
            let d = root.join(SEARCH_MODELS_SUBDIR).join(name);
            std::fs::create_dir_all(&d).expect("mkdir");
            for f in ["model.safetensors", "tokenizer.json", "config.json"] {
                std::fs::write(d.join(f), b"x").expect("write");
            }
        }
        assert!(
            find_search_model(root)
                .expect("found")
                .ends_with(DEFAULT_SEARCH_MODEL)
        );
    }
}
