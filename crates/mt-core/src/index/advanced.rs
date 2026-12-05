//! The search engine behind the app's search field, the command palette and `meetings-mcp` (docs/SEARCH.md).
//!
//! One query runs three keyword searches (spoken text, on-screen text, titles and participants), optionally a
//! search by meaning over embedded passages, and fuses the ranked lists with reciprocal rank fusion. Filters from
//! the query language and from structured arguments narrow all of them alike.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, TimeZone, Utc};
use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};

use super::Index;
use super::queries::{
    DEFAULT_SEARCH_LIMIT, ELLIPSIS, HL_CLOSE, HL_OPEN, MAX_SEARCH_GROUPS, MAX_SEARCH_LIMIT,
    SNIPPET_TOKENS, SUMMARY_COLS, highlight, scope_cutoff_in, sentinel_to_html, summary_from_row,
    u32_col, u64_col,
};
use super::query_lang::{self, Clause, ParsedQuery};
use super::semantic::{Embedder, column_exists, dot_blob, normalise, table_exists};
use crate::Result;
use crate::ids::MeetingId;
use crate::ipc::{self, SearchHitKind, SearchMatch, SidebarScope};

/// Reciprocal rank fusion constant (the customary 60).
const RRF_K: f32 = 60.0;
/// Passages less similar to the query than this are never shown.
pub const MIN_SEMANTIC_SIM: f32 = 0.30;
/// ...nor those far below the best passage (fraction of the top similarity).
pub const SEMANTIC_REL_FLOOR: f32 = 0.70;
/// Most passages search by meaning contributes to one query.
pub const SEMANTIC_TOP_K: usize = 30;
/// Hits shown per meeting when the results span several meetings (the rest are counted in `total`).
pub const HITS_PER_MEETING: usize = 8;
/// Characters of a passage shown for a hit found by meaning only.
const SEMANTIC_SNIPPET_CHARS: usize = 220;
/// Most clauses for which title/participant words may be combined with words spoken in the meeting.
const CROSS_FIELD_MAX_CLAUSES: usize = 6;
/// How much a meeting held today outranks an equally good match from long ago.
const RECENCY_BOOST: f32 = 0.25;
const RECENCY_HALF_LIFE_DAYS: f32 = 45.0;

/// Order of the meetings in a result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchOrder {
    /// Best match first, with a mild preference for recent meetings.
    #[default]
    Relevance,
    /// Newest meeting first.
    Newest,
}

/// One search call.
#[derive(Clone, Default)]
pub struct SearchRequest<'a> {
    pub query: &'a str,
    pub scope: Option<SidebarScope>,
    pub filters: ipc::SearchFilters,
    /// Most hits returned in total; 0 means the default of 50, capped at 500.
    pub limit: u32,
    pub order: SearchOrder,
    /// When present (and the index holds passages for this model), search by meaning joins the ranking.
    pub embedder: Option<&'a dyn Embedder>,
}

/// SQL text with positional parameters, built up piecewise.
#[derive(Clone, Default)]
struct Sql {
    text: String,
    params: Vec<Value>,
}

impl Sql {
    fn push(&mut self, s: &str) -> &mut Self {
        self.text.push_str(s);
        self
    }
    fn bind(&mut self, v: impl Into<Value>) -> &mut Self {
        self.text.push('?');
        self.params.push(v.into());
        self
    }
    fn append(&mut self, other: &Sql) -> &mut Self {
        self.text.push_str(&other.text);
        self.params.extend(other.params.iter().cloned());
        self
    }
}

/// `%value%` with LIKE wildcards escaped (`ESCAPE '\'`).
fn like_contains(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('%');
    for c in value.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// A hit before grouping, with its fused score.
struct Scored {
    hit: ipc::SearchHit,
    score: f32,
    /// End of the passage (segment end for keyword hits), to merge passages found both ways.
    end_ms: u64,
}

impl Index {
    /// Runs `req` (see the module docs). `now` and `tz` resolve relative dates and the sidebar scope.
    pub fn search_query<Tz: TimeZone>(
        &self,
        req: &SearchRequest<'_>,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> Result<ipc::SearchResult> {
        let conn = self.connection();
        let mut parsed = query_lang::parse(req.query, &req.filters, now, tz);
        let mut info = ipc::SearchInfo {
            terms: parsed.highlight_terms(),
            chips: parsed.chips.clone(),
            semantic: false,
            notes: std::mem::take(&mut parsed.notes),
        };
        let limit = match req.limit {
            0 => DEFAULT_SEARCH_LIMIT,
            n => n.min(MAX_SEARCH_LIMIT),
        } as usize;
        let one_meeting = req.filters.meeting_id.is_some();
        let done =
            |groups: Vec<ipc::SearchGroup>, hits: u32, info: ipc::SearchInfo| ipc::SearchResult {
                meetings: u32::try_from(groups.len()).unwrap_or(u32::MAX),
                groups,
                hits,
                info: Some(info),
            };
        if !parsed.has_text() && !parsed.has_filters() && !one_meeting {
            return Ok(done(vec![], 0, info));
        }

        let cutoff = req.scope.and_then(|s| scope_cutoff_in(s, now, tz));
        let mf = meeting_filter(
            conn,
            &parsed,
            req.filters.meeting_id.as_ref(),
            cutoff,
            &mut info.notes,
        );
        let seg_speaker = speaker_filter(&parsed.speakers, "s.speaker_name");

        if !parsed.has_text() {
            let groups = self.filter_only(&parsed, &mf, limit)?;
            let hits = groups.iter().map(|g| g.total).sum();
            return Ok(done(groups, hits, info));
        }
        let Some(expr) = parsed.fts_expression() else {
            return Ok(done(vec![], 0, info));
        };
        let pool = (limit * 4).clamp(200, 2_000);
        let newest = req.order == SearchOrder::Newest;

        // ── keyword: spoken text ──
        let mut seg_counts: HashMap<String, u32> = HashMap::new();
        let mut seg_hits: Vec<Scored> = Vec::new();
        if parsed.wants(SearchHitKind::Segment) {
            let mut passes: Vec<(String, Sql)> = vec![(expr.clone(), Sql::default())];
            passes.extend(cross_field_passes(conn, &parsed, &mf)?);
            let mut seen: HashSet<(String, u64)> = HashSet::new();
            for (pass_expr, restrict) in passes {
                for (id, n) in segment_counts(conn, &pass_expr, &mf, &seg_speaker, &restrict)? {
                    *seg_counts.entry(id).or_default() += n;
                }
                for s in segment_hits(conn, &pass_expr, &mf, &seg_speaker, &restrict, newest, pool)?
                {
                    if seen.insert((s.hit.meeting_id.as_str().to_owned(), s.hit.offset_ms)) {
                        seg_hits.push(s);
                    }
                }
            }
        }
        // ── keyword: on-screen text and window titles ──
        let mut frame_hits = if parsed.wants(SearchHitKind::Frame) {
            frame_hits(conn, &expr, &mf, pool)?
        } else {
            Vec::new()
        };
        // ── keyword: titles and participants ──
        let title_hits: Vec<String> = if parsed.wants(SearchHitKind::Title) {
            let mut sql = Sql::default();
            sql.push(
                "SELECT m.id FROM meetings_fts JOIN meetings m ON m.rowid = meetings_fts.rowid
                 WHERE meetings_fts MATCH ",
            )
            .bind(expr.clone())
            .append(&mf)
            .push(" ORDER BY bm25(meetings_fts), m.started_at_unix DESC");
            let mut stmt = conn.prepare(&sql.text)?;
            let rows = stmt.query_map(params_from_iter(sql.params.iter()), |r| {
                r.get::<_, String>(0)
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        } else {
            Vec::new()
        };

        for (rank, s) in seg_hits.iter_mut().enumerate() {
            s.score = 1.0 / (RRF_K + rank as f32 + 1.0);
        }
        for (rank, s) in frame_hits.iter_mut().enumerate() {
            s.score = 1.0 / (RRF_K + rank as f32 + 1.0);
        }

        // ── meaning ──
        let mut semantic_only: Vec<Scored> = Vec::new();
        if let Some(embedder) = req.embedder
            && self.has_semantic_tables()
        {
            let passages = self.semantic_hits(embedder, &parsed, &mf, &info.terms)?;
            info.semantic = !passages.is_empty();
            for (rank, mut p) in passages.into_iter().enumerate() {
                let score = 1.0 / (RRF_K + rank as f32 + 1.0);
                let same = |k: &Scored| {
                    k.hit.meeting_id == p.hit.meeting_id
                        && k.hit.matched == SearchMatch::Keyword
                        && match p.hit.kind {
                            SearchHitKind::Frame => k.hit.frame_file == p.hit.frame_file,
                            _ => k.hit.offset_ms >= p.hit.offset_ms && k.hit.offset_ms <= p.end_ms,
                        }
                };
                let list = if p.hit.kind == SearchHitKind::Frame {
                    &mut frame_hits
                } else {
                    &mut seg_hits
                };
                if let Some(k) = list.iter_mut().find(|k| same(k)) {
                    k.score += score;
                    k.hit.matched = SearchMatch::Both;
                } else {
                    p.score = score;
                    semantic_only.push(p);
                }
            }
        }

        // ── group by meeting ──
        let mut by_meeting: BTreeMap<String, Vec<Scored>> = BTreeMap::new();
        let mut frame_counts: HashMap<String, u32> = HashMap::new();
        let mut extra_counts: HashMap<String, u32> = HashMap::new();
        for s in frame_hits {
            *frame_counts
                .entry(s.hit.meeting_id.as_str().to_owned())
                .or_default() += 1;
            by_meeting
                .entry(s.hit.meeting_id.as_str().to_owned())
                .or_default()
                .push(s);
        }
        for s in semantic_only {
            *extra_counts
                .entry(s.hit.meeting_id.as_str().to_owned())
                .or_default() += 1;
            by_meeting
                .entry(s.hit.meeting_id.as_str().to_owned())
                .or_default()
                .push(s);
        }
        for s in seg_hits {
            by_meeting
                .entry(s.hit.meeting_id.as_str().to_owned())
                .or_default()
                .push(s);
        }
        let title_rank: HashMap<&str, usize> = title_hits
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();
        let mut ids: HashSet<&str> = by_meeting.keys().map(String::as_str).collect();
        ids.extend(title_hits.iter().map(String::as_str));
        ids.extend(seg_counts.keys().map(String::as_str));

        let mut metas: Vec<(ipc::MeetingSummary, i64, f32)> = Vec::new();
        {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT {SUMMARY_COLS} FROM meetings WHERE id = ?1"
            ))?;
            for id in ids {
                let Some((summary, started)) =
                    rusqlite::OptionalExtension::optional(stmt.query_row([id], summary_from_row))?
                else {
                    continue;
                };
                let best = by_meeting
                    .get(id)
                    .and_then(|h| h.iter().map(|s| s.score).max_by(f32::total_cmp))
                    .unwrap_or(0.0);
                // A title or participant match says the whole meeting is about the query.
                let title = title_rank
                    .get(id)
                    .map_or(0.0, |r| 1.5 / (RRF_K + *r as f32 + 1.0));
                let age_days = ((now.timestamp() - started).max(0) as f32) / 86_400.0;
                let recency =
                    1.0 + RECENCY_BOOST * (0.5f32).powf(age_days / RECENCY_HALF_LIFE_DAYS);
                metas.push((summary, started, (best + title) * recency));
            }
        }
        if newest {
            metas.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.id.cmp(&a.0.id)));
        } else {
            metas.sort_by(|a, b| {
                b.2.total_cmp(&a.2)
                    .then_with(|| b.1.cmp(&a.1))
                    .then_with(|| b.0.id.cmp(&a.0.id))
            });
        }
        metas.truncate(MAX_SEARCH_GROUPS);

        let per_meeting = if one_meeting || metas.len() == 1 {
            limit
        } else {
            HITS_PER_MEETING
        };
        let mut remaining = limit;
        let mut total_hits = 0u32;
        let mut groups = Vec::with_capacity(metas.len());
        for (summary, _, _) in metas {
            let id = summary.id.as_str().to_owned();
            let title_hit = title_rank.contains_key(id.as_str());
            let total = seg_counts.get(&id).copied().unwrap_or(0)
                + frame_counts.get(&id).copied().unwrap_or(0)
                + extra_counts.get(&id).copied().unwrap_or(0)
                + u32::from(title_hit);
            total_hits = total_hits.saturating_add(total);
            let mut hits = Vec::new();
            if remaining > 0 {
                if title_hit {
                    hits.push(ipc::SearchHit {
                        meeting_id: summary.id.clone(),
                        offset_ms: 0,
                        speaker: String::new(),
                        snippet_html: title_snippet(&summary, &info.terms),
                        kind: SearchHitKind::Title,
                        matched: SearchMatch::Keyword,
                        frame_file: None,
                    });
                }
                let mut scored = by_meeting.remove(&id).unwrap_or_default();
                scored.sort_by(|a, b| {
                    b.score
                        .total_cmp(&a.score)
                        .then_with(|| a.hit.offset_ms.cmp(&b.hit.offset_ms))
                });
                let budget = remaining.min(per_meeting).saturating_sub(hits.len());
                hits.extend(scored.into_iter().take(budget).map(|s| s.hit));
                remaining -= hits.len().min(remaining);
            }
            groups.push(ipc::SearchGroup {
                meeting: summary,
                hits,
                total,
            });
        }
        Ok(done(groups, total_hits, info))
    }

    /// Filters without text: the matching meetings, newest first; with a speaker filter, each meeting's first
    /// few things that speaker said.
    fn filter_only(
        &self,
        parsed: &ParsedQuery,
        mf: &Sql,
        limit: usize,
    ) -> Result<Vec<ipc::SearchGroup>> {
        let conn = self.connection();
        let mut sql = Sql::default();
        sql.push(&format!("SELECT {SUMMARY_COLS} FROM meetings m WHERE 1"))
            .append(mf)
            .push(&format!(
                " ORDER BY m.started_at_unix DESC, m.id DESC LIMIT {MAX_SEARCH_GROUPS}"
            ));
        let mut stmt = conn.prepare(&sql.text)?;
        let metas: Vec<ipc::MeetingSummary> = stmt
            .query_map(params_from_iter(sql.params.iter()), |r| {
                summary_from_row(r).map(|(s, _)| s)
            })?
            .collect::<rusqlite::Result<_>>()?;

        let by_speaker = !parsed.speakers.is_empty() && parsed.wants(SearchHitKind::Segment);
        let speaker = speaker_filter(&parsed.speakers, "s.speaker_name");
        let mut remaining = limit;
        let mut groups = Vec::with_capacity(metas.len());
        for meeting in metas {
            let mut hits = Vec::new();
            let mut total = 0;
            if by_speaker {
                let mut count = Sql::default();
                count
                    .push("SELECT COUNT(*) FROM segments s WHERE s.meeting_id = ")
                    .bind(meeting.id.as_str().to_owned())
                    .append(&speaker);
                total =
                    conn.query_row(&count.text, params_from_iter(count.params.iter()), |r| {
                        u32_col(r, 0)
                    })?;
                if remaining > 0 && groups.len() < 30 {
                    let mut q = Sql::default();
                    q.push("SELECT s.offset_ms, s.speaker_name, s.text FROM segments s WHERE s.meeting_id = ")
                        .bind(meeting.id.as_str().to_owned())
                        .append(&speaker)
                        .push(" ORDER BY s.offset_ms LIMIT 3");
                    let mut stmt = conn.prepare(&q.text)?;
                    let rows = stmt.query_map(params_from_iter(q.params.iter()), |r| {
                        Ok(ipc::SearchHit {
                            meeting_id: meeting.id.clone(),
                            offset_ms: u64_col(r, 0)?,
                            speaker: r.get(1)?,
                            snippet_html: highlight(
                                &truncate(&r.get::<_, String>(2)?, SEMANTIC_SNIPPET_CHARS),
                                &[],
                            ),
                            kind: SearchHitKind::Segment,
                            matched: SearchMatch::Keyword,
                            frame_file: None,
                        })
                    })?;
                    for h in rows {
                        if remaining == 0 {
                            break;
                        }
                        hits.push(h?);
                        remaining -= 1;
                    }
                }
            }
            groups.push(ipc::SearchGroup {
                meeting,
                hits,
                total,
            });
        }
        Ok(groups)
    }

    /// Passages closest in meaning to the query, best first.
    fn semantic_hits(
        &self,
        embedder: &dyn Embedder,
        parsed: &ParsedQuery,
        mf: &Sql,
        terms: &[String],
    ) -> Result<Vec<Scored>> {
        let conn = self.connection();
        let text = parsed.free_text();
        if query_lang::words(&text).is_empty() {
            return Ok(vec![]);
        }
        let Some(mut q) = embedder.embed(&[text]).into_iter().next() else {
            return Ok(vec![]);
        };
        normalise(&mut q);
        if q.iter().all(|x| *x == 0.0) {
            return Ok(vec![]);
        }
        let mut kinds: Vec<&str> = Vec::new();
        if parsed.wants(SearchHitKind::Segment) {
            kinds.push("'speech'");
        }
        if parsed.wants(SearchHitKind::Frame) {
            kinds.push("'screen'");
        }
        if kinds.is_empty() {
            return Ok(vec![]);
        }
        let mut sql = Sql::default();
        sql.push(
            "SELECT c.id, c.vec FROM search_chunks c JOIN meetings m ON m.id = c.meeting_id
             JOIN search_embed_state e ON e.meeting_id = c.meeting_id AND e.model = ",
        )
        .bind(embedder.id().to_owned())
        .push(&format!(" WHERE c.kind IN ({})", kinds.join(", ")))
        .append(mf);
        if !parsed.speakers.is_empty() {
            // A speaker filter applies to what was said; on-screen text has no speaker.
            let spoken = speaker_filter(&parsed.speakers, "c.speaker_name");
            sql.push(" AND (c.kind = 'screen' OR (1")
                .append(&spoken)
                .push("))");
        }
        let mut scored: Vec<(i64, f32)> = Vec::new();
        {
            let mut stmt = conn.prepare(&sql.text)?;
            let mut rows = stmt.query(params_from_iter(sql.params.iter()))?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                let blob = r.get_ref(1)?.as_blob().unwrap_or(&[]);
                if let Some(sim) = dot_blob(&q, blob)
                    && sim >= MIN_SEMANTIC_SIM
                {
                    scored.push((id, sim));
                }
            }
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let Some(top) = scored.first().map(|s| s.1) else {
            return Ok(vec![]);
        };
        scored.retain(|s| s.1 >= top * SEMANTIC_REL_FLOOR);
        scored.truncate(SEMANTIC_TOP_K);

        let excluded: Vec<String> = parsed
            .excluded
            .iter()
            .flat_map(|c: &Clause| query_lang::words(&c.text))
            .map(|w| query_lang::stem(&w))
            .collect();
        let mut stmt = conn.prepare_cached(
            "SELECT meeting_id, kind, offset_ms, end_ms, speaker_name, text, frame_file FROM search_chunks
             WHERE id = ?1",
        )?;
        let mut out = Vec::with_capacity(scored.len());
        for (id, _) in scored {
            let row = stmt.query_row([id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    u64_col(r, 2)?,
                    u64_col(r, 3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })?;
            let (meeting, kind, offset_ms, end_ms, speaker, text, frame_file) = row;
            let Ok(meeting_id) = MeetingId::parse(&meeting) else {
                continue;
            };
            if !excluded.is_empty()
                && query_lang::words(&text)
                    .iter()
                    .any(|w| excluded.iter().any(|x| w.starts_with(x.as_str())))
            {
                continue;
            }
            let screen = kind == "screen";
            out.push(Scored {
                hit: ipc::SearchHit {
                    meeting_id,
                    offset_ms,
                    speaker: if screen { String::new() } else { speaker },
                    snippet_html: highlight(&truncate(&text, SEMANTIC_SNIPPET_CHARS), terms),
                    kind: if screen {
                        SearchHitKind::Frame
                    } else {
                        SearchHitKind::Segment
                    },
                    matched: SearchMatch::Semantic,
                    frame_file: if screen { frame_file } else { None },
                },
                score: 0.0,
                end_ms,
            });
        }
        Ok(out)
    }

    /// Values the filters can take, for autocomplete: named speakers, apps and (when present) groups.
    pub fn search_facets(&self) -> Result<ipc::SearchFacets> {
        let conn = self.connection();
        let collect = |sql: &str| -> Result<Vec<ipc::SearchFacet>> {
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map([], |r| {
                Ok(ipc::SearchFacet {
                    value: r.get(0)?,
                    meetings: u32_col(r, 1)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        let speakers = collect(
            "SELECT speaker_name, COUNT(DISTINCT meeting_id) AS n FROM segments
             WHERE speaker_name <> '' AND speaker_name NOT LIKE 'Speaker %' AND speaker_name <> 'Unknown'
             GROUP BY speaker_name COLLATE NOCASE ORDER BY n DESC, speaker_name LIMIT 200",
        )?;
        let apps = collect("SELECT app, COUNT(*) AS n FROM meetings GROUP BY app ORDER BY n DESC")?;
        let groups = if table_exists(conn, "groups") && column_exists(conn, "meetings", "group_id")
        {
            collect(
                "SELECT g.name, (SELECT COUNT(*) FROM meetings m WHERE m.group_id = g.id) FROM groups g
                 ORDER BY g.rowid",
            )
            .unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(ipc::SearchFacets {
            speakers,
            apps,
            groups,
            semantic_ready: false,
            semantic_pending: 0,
        })
    }
}

/// ` AND ...` conditions on `meetings m` for the scope, date, app, group, meeting and speaker filters.
fn meeting_filter(
    conn: &Connection,
    parsed: &ParsedQuery,
    meeting_id: Option<&MeetingId>,
    cutoff: Option<i64>,
    notes: &mut Vec<String>,
) -> Sql {
    let mut sql = Sql::default();
    if let Some(c) = cutoff {
        sql.push(" AND (m.started_at_unix >= ")
            .bind(c)
            .push(" OR m.processing IS NOT NULL)");
    }
    if let Some(a) = parsed.after_unix {
        sql.push(" AND m.started_at_unix >= ").bind(a);
    }
    if let Some(b) = parsed.before_unix {
        sql.push(" AND m.started_at_unix < ").bind(b);
    }
    if let Some(id) = meeting_id {
        sql.push(" AND m.id = ").bind(id.as_str().to_owned());
    }
    if !parsed.apps.is_empty() {
        sql.push(" AND (0");
        for a in &parsed.apps {
            let mut pattern = like_contains(a);
            pattern.remove(0); // prefix match: "team" finds "teams"
            sql.push(" OR m.app LIKE ")
                .bind(pattern)
                .push(" ESCAPE '\\'");
        }
        sql.push(")");
    }
    if !parsed.groups.is_empty() {
        if column_exists(conn, "meetings", "group_id") {
            let named = table_exists(conn, "groups");
            sql.push(" AND (0");
            for g in &parsed.groups {
                if matches!(g.to_lowercase().as_str(), "none" | "ungrouped" | "no") {
                    sql.push(" OR m.group_id IS NULL");
                    continue;
                }
                sql.push(" OR m.group_id = ").bind(g.clone());
                if named {
                    sql.push(" OR m.group_id IN (SELECT id FROM groups WHERE name LIKE ")
                        .bind(like_contains(g))
                        .push(" ESCAPE '\\')");
                }
            }
            sql.push(")");
        } else {
            notes.push(
                "This library has no meeting groups yet, so the group filter matches nothing."
                    .into(),
            );
            sql.push(" AND 0");
        }
    }
    if !parsed.speakers.is_empty() {
        sql.push(" AND (0");
        for s in &parsed.speakers {
            let pattern = like_contains(s);
            sql.push(" OR EXISTS (SELECT 1 FROM segments x WHERE x.meeting_id = m.id AND x.speaker_name LIKE ")
                .bind(pattern.clone())
                .push(" ESCAPE '\\') OR m.participants LIKE ")
                .bind(pattern)
                .push(" ESCAPE '\\'");
        }
        sql.push(")");
    }
    sql
}

/// ` AND (col LIKE ? OR ...)` for the speaker filter; empty when there is none.
fn speaker_filter(speakers: &[String], column: &str) -> Sql {
    let mut sql = Sql::default();
    if speakers.is_empty() {
        return sql;
    }
    sql.push(" AND (0");
    for s in speakers {
        sql.push(&format!(" OR {column} LIKE "))
            .bind(like_contains(s))
            .push(" ESCAPE '\\'");
    }
    sql.push(")");
    sql
}

const SEGMENT_FROM: &str = "FROM segments_fts JOIN segments s ON s.rowid = segments_fts.rowid
                            JOIN meetings m ON m.id = s.meeting_id WHERE segments_fts MATCH ";

fn segment_counts(
    conn: &Connection,
    expr: &str,
    mf: &Sql,
    speaker: &Sql,
    restrict: &Sql,
) -> Result<Vec<(String, u32)>> {
    let mut sql = Sql::default();
    sql.push("SELECT s.meeting_id, COUNT(*) ")
        .push(SEGMENT_FROM)
        .bind(expr.to_owned())
        .append(mf)
        .append(speaker)
        .append(restrict)
        .push(" GROUP BY s.meeting_id");
    let mut stmt = conn.prepare(&sql.text)?;
    let rows = stmt.query_map(params_from_iter(sql.params.iter()), |r| {
        Ok((r.get(0)?, u32_col(r, 1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn segment_hits(
    conn: &Connection,
    expr: &str,
    mf: &Sql,
    speaker: &Sql,
    restrict: &Sql,
    newest: bool,
    pool: usize,
) -> Result<Vec<Scored>> {
    let mut sql = Sql::default();
    sql.push("SELECT s.meeting_id, s.offset_ms, s.duration_ms, s.speaker_name, snippet(segments_fts, 0, ")
        .bind(HL_OPEN.to_owned())
        .push(", ")
        .bind(HL_CLOSE.to_owned())
        .push(", ")
        .bind(ELLIPSIS.to_owned())
        .push(", ")
        .bind(SNIPPET_TOKENS)
        .push(") ")
        .push(SEGMENT_FROM)
        .bind(expr.to_owned())
        .append(mf)
        .append(speaker)
        .append(restrict)
        .push(if newest {
            " ORDER BY m.started_at_unix DESC, bm25(segments_fts), s.offset_ms"
        } else {
            " ORDER BY bm25(segments_fts), m.started_at_unix DESC, s.offset_ms"
        })
        .push(" LIMIT ")
        .bind(i64::try_from(pool).unwrap_or(i64::MAX));
    let mut stmt = conn.prepare(&sql.text)?;
    let rows = stmt.query_map(params_from_iter(sql.params.iter()), |r| {
        let id: String = r.get(0)?;
        let offset_ms = u64_col(r, 1)?;
        Ok((
            id,
            offset_ms,
            u64_col(r, 2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, offset_ms, duration_ms, speaker, snippet) = row?;
        let Ok(meeting_id) = MeetingId::parse(&id) else {
            continue;
        };
        out.push(Scored {
            hit: ipc::SearchHit {
                meeting_id,
                offset_ms,
                speaker,
                snippet_html: sentinel_to_html(&snippet),
                kind: SearchHitKind::Segment,
                matched: SearchMatch::Keyword,
                frame_file: None,
            },
            score: 0.0,
            end_ms: offset_ms.saturating_add(duration_ms),
        });
    }
    Ok(out)
}

/// Snapshot hits, best first, one per distinct text within a meeting (a slide shown for ten minutes is one hit).
fn frame_hits(conn: &Connection, expr: &str, mf: &Sql, pool: usize) -> Result<Vec<Scored>> {
    let mut sql = Sql::default();
    // Column -1 lets FTS5 pick the matching column, so this works whether the table indexes only window titles
    // or on-screen text as well.
    sql.push("SELECT f.meeting_id, f.offset_ms, f.file, snippet(frames_fts, -1, ")
        .bind(HL_OPEN.to_owned())
        .push(", ")
        .bind(HL_CLOSE.to_owned())
        .push(", ")
        .bind(ELLIPSIS.to_owned())
        .push(", ")
        .bind(SNIPPET_TOKENS)
        .push(
            ") FROM frames_fts JOIN frames f ON f.rowid = frames_fts.rowid
             JOIN meetings m ON m.id = f.meeting_id WHERE frames_fts MATCH ",
        )
        .bind(expr.to_owned())
        .append(mf)
        .push(" ORDER BY bm25(frames_fts), m.started_at_unix DESC, f.offset_ms LIMIT ")
        .bind(i64::try_from(pool).unwrap_or(i64::MAX));
    let mut stmt = conn.prepare(&sql.text)?;
    let rows = stmt.query_map(params_from_iter(sql.params.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            u64_col(r, 1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let (id, offset_ms, file, snippet) = row?;
        if !seen.insert((id.clone(), snippet.clone())) {
            continue;
        }
        let Ok(meeting_id) = MeetingId::parse(&id) else {
            continue;
        };
        out.push(Scored {
            hit: ipc::SearchHit {
                meeting_id,
                offset_ms,
                speaker: String::new(),
                snippet_html: sentinel_to_html(&snippet),
                kind: SearchHitKind::Frame,
                matched: SearchMatch::Keyword,
                frame_file: Some(file),
            },
            score: 0.0,
            end_ms: offset_ms,
        });
    }
    Ok(out)
}

/// Extra segment searches that let some words match the meeting's title or participants and the rest what was
/// said ("priya budget": a meeting with Priya in which someone says "budget").
///
/// Returns `(expression over the remaining words, " AND s.meeting_id IN (...)")` per distinct split. Only for a
/// single AND-group of a few clauses; OR queries and long queries are matched field by field as usual.
fn cross_field_passes(
    conn: &Connection,
    parsed: &ParsedQuery,
    mf: &Sql,
) -> Result<Vec<(String, Sql)>> {
    let [clauses] = parsed.any_of.as_slice() else {
        return Ok(vec![]);
    };
    if clauses.len() < 2 || clauses.len() > CROSS_FIELD_MAX_CLAUSES {
        return Ok(vec![]);
    }
    // Bitmask per meeting of the clauses its title/participants satisfy.
    let mut masks: HashMap<String, u32> = HashMap::new();
    for (i, clause) in clauses.iter().enumerate() {
        let single = ParsedQuery {
            any_of: vec![vec![clause.clone()]],
            ..Default::default()
        };
        let Some(expr) = single.fts_expression() else {
            continue;
        };
        let mut sql = Sql::default();
        sql.push(
            "SELECT m.id FROM meetings_fts JOIN meetings m ON m.rowid = meetings_fts.rowid
             WHERE meetings_fts MATCH ",
        )
        .bind(expr)
        .append(mf);
        let mut stmt = conn.prepare(&sql.text)?;
        let rows = stmt.query_map(params_from_iter(sql.params.iter()), |r| {
            r.get::<_, String>(0)
        })?;
        for id in rows {
            *masks.entry(id?).or_default() |= 1 << i;
        }
    }
    let all = (1u32 << clauses.len()) - 1;
    let mut by_mask: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for (id, mask) in masks {
        // All words in the title is an ordinary title hit; none is an ordinary segment search.
        if mask != 0 && mask != all {
            by_mask.entry(mask).or_default().push(id);
        }
    }
    let mut out = Vec::new();
    for (mask, mut ids) in by_mask {
        ids.sort();
        ids.truncate(500);
        let rest: Vec<Clause> = clauses
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) == 0)
            .map(|(_, c)| c.clone())
            .collect();
        let remaining = ParsedQuery {
            any_of: vec![rest],
            excluded: parsed.excluded.clone(),
            ..Default::default()
        };
        let Some(expr) = remaining.fts_expression() else {
            continue;
        };
        let mut restrict = Sql::default();
        restrict.push(" AND s.meeting_id IN (");
        for (i, id) in ids.into_iter().enumerate() {
            if i > 0 {
                restrict.push(", ");
            }
            restrict.bind(id);
        }
        restrict.push(")");
        out.push((expr, restrict));
    }
    Ok(out)
}

/// `text` cut to about `max` characters at a word boundary, with an ellipsis when cut.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{cut}{ELLIPSIS}")
}

/// Snippet for a title hit: the highlighted title when it contains a match, else the highlighted participants.
fn title_snippet(summary: &ipc::MeetingSummary, terms: &[String]) -> String {
    let title = summary.title.as_deref().unwrap_or("");
    let t = highlight(title, terms);
    if t.contains("<b>") || summary.participants.is_empty() {
        return t;
    }
    highlight(&summary.participants.join(", "), terms)
}

#[cfg(test)]
mod tests;
