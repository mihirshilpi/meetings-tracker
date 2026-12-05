//! The search query language (docs/SEARCH.md): words, `"exact phrases"`, `-excluded`, `OR`, and `key:value` filters.
//!
//! Parsing never fails: anything that is not understood is searched as plain text, and a filter whose value makes
//! no sense is reported in [`ParsedQuery::notes`] and otherwise ignored.

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, TimeZone, Utc};

use crate::ipc::{SearchChip, SearchFilters, SearchHitKind};

/// One positive or negative text clause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clause {
    /// The text as typed, without quotes or the leading `-`.
    pub text: String,
    /// `"quoted"`: matched as an exact run of words, no prefix or word-form matching.
    pub phrase: bool,
    /// A phrase whose closing quote has not been typed yet: its last word matches as a prefix.
    pub open: bool,
    pub negated: bool,
}

/// A parsed query: text clauses in OR-groups plus the merged filters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedQuery {
    /// Positive clauses; the outer list is OR, the inner AND.
    pub any_of: Vec<Vec<Clause>>,
    pub excluded: Vec<Clause>,
    pub speakers: Vec<String>,
    pub apps: Vec<String>,
    pub groups: Vec<String>,
    /// Inclusive lower bound on the meeting start (unix seconds).
    pub after_unix: Option<i64>,
    /// Exclusive upper bound on the meeting start (unix seconds).
    pub before_unix: Option<i64>,
    pub kinds: Vec<SearchHitKind>,
    pub chips: Vec<SearchChip>,
    pub notes: Vec<String>,
}

impl ParsedQuery {
    /// True when there is text to match (as opposed to filters only).
    pub fn has_text(&self) -> bool {
        self.any_of.iter().any(|g| !g.is_empty())
    }

    /// True when at least one filter narrows the meetings or hits.
    pub fn has_filters(&self) -> bool {
        !(self.speakers.is_empty()
            && self.apps.is_empty()
            && self.groups.is_empty()
            && self.kinds.is_empty()
            && self.after_unix.is_none()
            && self.before_unix.is_none())
    }

    /// True when hits of `kind` are wanted.
    pub fn wants(&self, kind: SearchHitKind) -> bool {
        self.kinds.is_empty() || self.kinds.contains(&kind)
    }

    /// The positive text as one plain string (what search by meaning embeds).
    pub fn free_text(&self) -> String {
        self.any_of
            .iter()
            .flatten()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Lowercased words to highlight: every word of every positive clause, as typed, plus its stem.
    pub fn highlight_terms(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for clause in self.any_of.iter().flatten() {
            for word in words(&clause.text) {
                let stem = if clause.phrase {
                    word.clone()
                } else {
                    stem(&word)
                };
                for t in [stem, word] {
                    if !out.contains(&t) {
                        out.push(t);
                    }
                }
            }
        }
        out
    }

    /// The FTS5 MATCH expression, or `None` when there is no positive text.
    ///
    /// Words become `"stem"*` (prefix match on the word's stem, so `decided` also finds `deciding`); phrases are
    /// matched exactly. Excluded clauses are appended with `NOT`.
    pub fn fts_expression(&self) -> Option<String> {
        let groups: Vec<String> = self
            .any_of
            .iter()
            .map(|g| {
                g.iter()
                    .filter_map(clause_fts)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|g| !g.is_empty())
            .collect();
        if groups.is_empty() {
            return None;
        }
        let mut expr = if groups.len() == 1 {
            groups[0].clone()
        } else {
            groups
                .iter()
                .map(|g| format!("({g})"))
                .collect::<Vec<_>>()
                .join(" OR ")
        };
        let neg: Vec<String> = self.excluded.iter().filter_map(clause_fts).collect();
        if !neg.is_empty() {
            expr = format!("({expr}) NOT ({})", neg.join(" OR "));
        }
        Some(expr)
    }
}

/// Lowercased alphanumeric runs of `text`.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// A deliberately light English stemmer, used as a prefix: `decided`, `decides`, `deciding` and `decide` all give
/// `decid`. Short words and anything non-ASCII are returned unchanged, so names and codes match as typed.
pub fn stem(word: &str) -> String {
    let w = word.to_lowercase();
    if !w.is_ascii() || w.chars().any(|c| c.is_ascii_digit()) {
        return w;
    }
    let strip = |w: &str, suffix: &str, min_stem: usize| -> Option<String> {
        w.strip_suffix(suffix)
            .filter(|s| s.len() >= min_stem)
            .map(str::to_owned)
    };
    if let Some(s) = strip(&w, "ing", 4) {
        return s;
    }
    if let Some(s) = strip(&w, "ed", 4) {
        return s;
    }
    if w.ends_with("ss") || w.ends_with("us") || w.ends_with("is") {
        return w;
    }
    if let Some(s) = strip(&w, "es", 4) {
        return s;
    }
    if let Some(s) = strip(&w, "s", 4) {
        return s;
    }
    if let Some(s) = strip(&w, "e", 4) {
        return s;
    }
    w
}

fn fts_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn clause_fts(c: &Clause) -> Option<String> {
    let ws = words(&c.text);
    if ws.is_empty() {
        return None;
    }
    if c.phrase {
        let star = if c.open { "*" } else { "" };
        return Some(format!("{}{star}", fts_quote(&ws.join(" "))));
    }
    // A typed token such as `Q3-plan` is several FTS tokens: all must match, the last as a prefix.
    Some(
        ws.iter()
            .map(|w| format!("{}*", fts_quote(&stem(w))))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// One raw token of the query: `key:value`, a quoted phrase or a bare word, with its source text.
struct Token {
    raw: String,
    key: Option<String>,
    value: String,
    quoted: bool,
    /// Quoted, and the closing quote is missing.
    open: bool,
    negated: bool,
}

fn tokenize(query: &str) -> Vec<Token> {
    let chars: Vec<char> = query.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        let mut negated = false;
        if chars[i] == '-' && i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
            negated = true;
            i += 1;
        }
        let mut key = None;
        let mut value = String::new();
        let mut quoted = false;
        let mut open = false;
        // Optional `key:` prefix: ASCII letters followed by a colon and a non-space.
        let mut j = i;
        while j < chars.len() && chars[j].is_ascii_alphabetic() {
            j += 1;
        }
        if j > i && j + 1 < chars.len() && chars[j] == ':' && !chars[j + 1].is_whitespace() {
            key = Some(chars[i..j].iter().collect::<String>().to_lowercase());
            i = j + 1;
        }
        if i < chars.len() && (chars[i] == '"' || chars[i] == '\u{201C}') {
            quoted = true;
            i += 1;
            while i < chars.len() && chars[i] != '"' && chars[i] != '\u{201D}' {
                value.push(chars[i]);
                i += 1;
            }
            open = i >= chars.len();
            i = (i + 1).min(chars.len());
        } else {
            while i < chars.len() && !chars[i].is_whitespace() {
                value.push(chars[i]);
                i += 1;
            }
        }
        out.push(Token {
            raw: chars[start..i].iter().collect(),
            key,
            value,
            quoted,
            open,
            negated,
        });
    }
    out
}

fn kind_of(value: &str) -> Option<SearchHitKind> {
    match value.to_lowercase().as_str() {
        "transcript" | "speech" | "said" | "spoken" | "segment" => Some(SearchHitKind::Segment),
        "screen" | "screens" | "slides" | "slide" | "snapshot" | "snapshots" | "frame"
        | "shared" => Some(SearchHitKind::Frame),
        "title" | "titles" | "name" => Some(SearchHitKind::Title),
        _ => None,
    }
}

/// A half-open span of local time: `[start, end)`.
type Span = (i64, i64);

fn local_midnight<Tz: TimeZone>(tz: &Tz, date: NaiveDate) -> Option<i64> {
    let naive = date.and_hms_opt(0, 0, 0)?;
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(t) => Some(t.timestamp()),
        LocalResult::Ambiguous(a, _) => Some(a.timestamp()),
        // Midnight skipped by a DST jump: the day starts an hour later.
        LocalResult::None => tz
            .from_local_datetime(&date.and_hms_opt(1, 0, 0)?)
            .earliest()
            .map(|t| t.timestamp()),
    }
}

/// Understands `2026-11-03`, `2026-11`, `2026`, `today`, `yesterday`, `week`, `month`, `year`, `7d`/`2w`/`3m` and
/// RFC 3339 instants. The span is the period the value names (a day, a month, "the last 7 days", ...).
pub fn parse_when<Tz: TimeZone>(value: &str, now: DateTime<Utc>, tz: &Tz) -> Option<Span> {
    let v = value.trim().to_lowercase();
    let today = now.with_timezone(tz).date_naive();
    let day = |d: NaiveDate| -> Option<Span> {
        Some((local_midnight(tz, d)?, local_midnight(tz, d.succ_opt()?)?))
    };
    let back = |days: i64| -> Option<Span> {
        let from = today.checked_sub_signed(Duration::days(days))?;
        Some((
            local_midnight(tz, from)?,
            local_midnight(tz, today.succ_opt()?)?,
        ))
    };
    match v.as_str() {
        "today" | "now" => return day(today),
        "yesterday" => return day(today.pred_opt()?),
        "week" | "thisweek" | "lastweek" => return back(7),
        "month" | "thismonth" | "lastmonth" => return back(30),
        "year" | "thisyear" => return back(365),
        _ => {}
    }
    if let Some((n, unit)) = v
        .char_indices()
        .last()
        .and_then(|(i, c)| Some((v[..i].parse::<i64>().ok()?, c)))
    {
        let days = match unit {
            'd' => Some(n),
            'w' => Some(n * 7),
            'm' => Some(n * 30),
            'y' => Some(n * 365),
            _ => None,
        };
        if let Some(days) = days.filter(|d| (0..=36_500).contains(d)) {
            return back(days);
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(&v, "%Y-%m-%d") {
        return day(d);
    }
    let parts: Vec<&str> = v.split('-').collect();
    if let [y, m] = parts.as_slice()
        && let (Ok(y), Ok(m)) = (y.parse::<i32>(), m.parse::<u32>())
    {
        let first = NaiveDate::from_ymd_opt(y, m, 1)?;
        let next = if m == 12 {
            NaiveDate::from_ymd_opt(y + 1, 1, 1)?
        } else {
            NaiveDate::from_ymd_opt(y, m + 1, 1)?
        };
        return Some((local_midnight(tz, first)?, local_midnight(tz, next)?));
    }
    if v.len() == 4
        && let Ok(y) = v.parse::<i32>()
    {
        let first = NaiveDate::from_ymd_opt(y, 1, 1)?;
        let next = NaiveDate::from_ymd_opt(y + 1, 1, 1)?;
        return Some((local_midnight(tz, first)?, local_midnight(tz, next)?));
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(value.trim()) {
        let s = t.timestamp();
        return Some((s, s + 1));
    }
    // Month names: "nov", "november".
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    if v.len() >= 3
        && let Some(idx) = MONTHS.iter().position(|m| m.starts_with(v.as_str()))
    {
        let m = idx as u32 + 1;
        // The most recent such month that has started.
        let y = if m > today.month() {
            today.year() - 1
        } else {
            today.year()
        };
        return parse_when(&format!("{y}-{m:02}"), now, tz);
    }
    None
}

/// Parses `query` and merges the structured `extra` filters into it.
pub fn parse<Tz: TimeZone>(
    query: &str,
    extra: &SearchFilters,
    now: DateTime<Utc>,
    tz: &Tz,
) -> ParsedQuery {
    let mut p = ParsedQuery::default();
    let mut group: Vec<Clause> = Vec::new();
    let chip = |p: &mut ParsedQuery, key: &str, value: &str, raw: &str| {
        p.chips.push(SearchChip {
            key: key.to_owned(),
            value: value.to_owned(),
            raw: raw.to_owned(),
        });
    };

    for t in tokenize(query) {
        if t.value.trim().is_empty() {
            continue;
        }
        if let Some(key) = t.key.as_deref() {
            let v = t.value.trim();
            // `from:` reads as a person ("from:priya") unless the value is a date ("from:2026-11-01").
            let key = match key {
                "from" if parse_when(v, now, tz).is_some() => "after",
                "from" => "speaker",
                "to" if parse_when(v, now, tz).is_some() => "before",
                k => k,
            };
            let handled = match key {
                "speaker" | "by" | "who" if !t.negated => {
                    p.speakers.push(v.to_owned());
                    chip(&mut p, "speaker", v, &t.raw);
                    true
                }
                "app" | "via" if !t.negated => {
                    p.apps.push(v.to_lowercase());
                    chip(&mut p, "app", v, &t.raw);
                    true
                }
                "group" | "type" | "folder" if !t.negated => {
                    p.groups.push(v.to_owned());
                    chip(&mut p, "group", v, &t.raw);
                    true
                }
                "in" | "kind" if !t.negated => match kind_of(v) {
                    Some(k) => {
                        if !p.kinds.contains(&k) {
                            p.kinds.push(k);
                        }
                        chip(&mut p, "in", v, &t.raw);
                        true
                    }
                    None => false,
                },
                "after" | "since" | "before" | "until" | "on" | "date" | "when" | "during"
                    if !t.negated =>
                {
                    match parse_when(v, now, tz) {
                        Some((start, end)) => {
                            match key {
                                "after" | "since" => {
                                    p.after_unix =
                                        Some(p.after_unix.map_or(start, |a| a.max(start)));
                                    chip(&mut p, "after", v, &t.raw);
                                }
                                "before" | "until" => {
                                    p.before_unix =
                                        Some(p.before_unix.map_or(start, |b| b.min(start)));
                                    chip(&mut p, "before", v, &t.raw);
                                }
                                _ => {
                                    p.after_unix =
                                        Some(p.after_unix.map_or(start, |a| a.max(start)));
                                    p.before_unix = Some(p.before_unix.map_or(end, |b| b.min(end)));
                                    chip(&mut p, "on", v, &t.raw);
                                }
                            }
                            true
                        }
                        None => {
                            p.notes.push(format!(
                                "Could not read “{v}” as a date; try 2026-11-03, today or 7d."
                            ));
                            true
                        }
                    }
                }
                _ => false,
            };
            if handled {
                continue;
            }
        }
        // Not a filter: plain text. An unknown `key:value` is searched as typed ("http://x", "re:invent").
        let text = match &t.key {
            Some(k) => format!("{k}:{}", t.value),
            None => t.value.clone(),
        };
        if !t.quoted && !t.negated && t.key.is_none() && (text == "OR" || text == "|") {
            if !group.is_empty() {
                p.any_of.push(std::mem::take(&mut group));
            }
            continue;
        }
        if words(&text).is_empty() {
            continue;
        }
        let clause = Clause {
            text,
            phrase: t.quoted,
            open: t.open,
            negated: t.negated,
        };
        if clause.negated {
            p.excluded.push(clause);
        } else {
            group.push(clause);
        }
    }
    if !group.is_empty() {
        p.any_of.push(group);
    }

    // Structured filters (filter chips in the UI, MCP parameters).
    for s in extra.speakers.iter().filter(|s| !s.trim().is_empty()) {
        p.speakers.push(s.trim().to_owned());
        chip(&mut p, "speaker", s.trim(), "");
    }
    for a in extra.apps.iter().filter(|s| !s.trim().is_empty()) {
        p.apps.push(a.trim().to_lowercase());
        chip(&mut p, "app", a.trim(), "");
    }
    for g in extra.groups.iter().filter(|s| !s.trim().is_empty()) {
        p.groups.push(g.trim().to_owned());
        chip(&mut p, "group", g.trim(), "");
    }
    for k in &extra.kinds {
        if !p.kinds.contains(k) {
            p.kinds.push(*k);
        }
    }
    if let Some(v) = extra.after.as_deref().filter(|v| !v.trim().is_empty()) {
        match parse_when(v, now, tz) {
            Some((start, _)) => {
                p.after_unix = Some(p.after_unix.map_or(start, |a| a.max(start)));
                chip(&mut p, "after", v, "");
            }
            None => p.notes.push(format!("Could not read “{v}” as a date.")),
        }
    }
    if let Some(v) = extra.before.as_deref().filter(|v| !v.trim().is_empty()) {
        match parse_when(v, now, tz) {
            Some((start, _)) => {
                p.before_unix = Some(p.before_unix.map_or(start, |b| b.min(start)));
                chip(&mut p, "before", v, "");
            }
            None => p.notes.push(format!("Could not read “{v}” as a date.")),
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 4, 15, 0, 0)
            .single()
            .expect("date")
    }

    fn p(q: &str) -> ParsedQuery {
        parse(q, &SearchFilters::default(), now(), &Utc)
    }

    #[test]
    fn plain_words_are_stemmed_prefixes() {
        assert_eq!(
            p("decided pricing").fts_expression().as_deref(),
            Some("\"decid\"* \"pric\"*")
        );
        assert_eq!(
            p("Q3 api").fts_expression().as_deref(),
            Some("\"q3\"* \"api\"*")
        );
        assert_eq!(
            p("status business").fts_expression().as_deref(),
            Some("\"status\"* \"business\"*")
        );
        assert_eq!(p("  ").fts_expression(), None);
        assert_eq!(p("!!! ---").fts_expression(), None);
    }

    #[test]
    fn stems_cover_word_forms() {
        for w in ["decide", "decided", "decides", "deciding"] {
            assert_eq!(stem(w), "decid", "{w}");
        }
        assert_eq!(stem("string"), "string");
        assert_eq!(stem("news"), "news");
        assert_eq!(stem("Zoë"), "zoë");
        assert_eq!(stem("v2s"), "v2s");
    }

    #[test]
    fn phrases_negation_and_or() {
        let q = p("\"migration date\" -draft roadmap OR timeline");
        assert_eq!(
            q.fts_expression().as_deref(),
            Some("((\"migration date\" \"roadmap\"*) OR (\"timelin\"*)) NOT (\"draft\"*)")
        );
        assert_eq!(q.free_text(), "migration date roadmap timeline");
        assert!(q.highlight_terms().contains(&"migration".to_owned()));
        assert!(!q.highlight_terms().contains(&"draft".to_owned()));
        // A phrase still being typed matches its last word as a prefix.
        assert_eq!(
            p("\"migration da").fts_expression().as_deref(),
            Some("\"migration da\"*")
        );
        // Only negatives: nothing to match.
        assert_eq!(p("-draft").fts_expression(), None);
        // Quotes inside values cannot break out of the FTS string.
        assert_eq!(p("a\"b").fts_expression().as_deref(), Some("\"a\"* \"b\"*"));
    }

    #[test]
    fn filters_are_extracted_and_echoed() {
        let q =
            p("budget speaker:priya by:\"Dana K\" app:Teams group:\"Customer calls\" in:slides");
        assert_eq!(q.fts_expression().as_deref(), Some("\"budget\"*"));
        assert_eq!(q.speakers, vec!["priya", "Dana K"]);
        assert_eq!(q.apps, vec!["teams"]);
        assert_eq!(q.groups, vec!["Customer calls"]);
        assert_eq!(q.kinds, vec![SearchHitKind::Frame]);
        assert_eq!(q.chips.len(), 5);
        assert_eq!(q.chips[1].raw, "by:\"Dana K\"");
        assert!(q.has_filters() && q.has_text());
        assert!(!q.wants(SearchHitKind::Segment));
    }

    #[test]
    fn unknown_keys_stay_text() {
        let q = p("re:invent http://x.test");
        assert!(q.chips.is_empty());
        assert_eq!(
            q.fts_expression().as_deref(),
            Some("\"re\"* \"invent\"* \"http\"* \"x\"* \"test\"*")
        );
    }

    #[test]
    fn dates_resolve_in_the_local_zone() {
        let tz = FixedOffset::east_opt(5 * 3600 + 1800).expect("tz");
        let day = |y, m, d| {
            tz.with_ymd_and_hms(y, m, d, 0, 0, 0)
                .single()
                .expect("d")
                .timestamp()
        };
        let q = parse("on:2026-11-03", &SearchFilters::default(), now(), &tz);
        assert_eq!(
            (q.after_unix, q.before_unix),
            (Some(day(2026, 11, 3)), Some(day(2026, 11, 4)))
        );
        let q = parse(
            "after:2026-11 before:2026-12-01",
            &SearchFilters::default(),
            now(),
            &tz,
        );
        assert_eq!(
            (q.after_unix, q.before_unix),
            (Some(day(2026, 11, 1)), Some(day(2026, 12, 1)))
        );
        let q = parse("date:today", &SearchFilters::default(), now(), &tz);
        assert_eq!(
            (q.after_unix, q.before_unix),
            (Some(day(2026, 12, 4)), Some(day(2026, 12, 5)))
        );
        let q = parse("since:7d", &SearchFilters::default(), now(), &tz);
        assert_eq!(q.after_unix, Some(day(2026, 11, 27)));
        let q = parse("on:nov", &SearchFilters::default(), now(), &tz);
        assert_eq!(
            (q.after_unix, q.before_unix),
            (Some(day(2026, 11, 1)), Some(day(2026, 12, 1)))
        );
        let q = parse("on:someday x", &SearchFilters::default(), now(), &tz);
        assert_eq!(q.notes.len(), 1);
        assert_eq!(q.fts_expression().as_deref(), Some("\"x\"*"));
    }

    #[test]
    fn structured_filters_merge() {
        let extra = SearchFilters {
            speakers: vec!["Priya".into()],
            after: Some("2026-11-01".into()),
            kinds: vec![SearchHitKind::Segment],
            ..Default::default()
        };
        let q = parse("speaker:dana hello", &extra, now(), &Utc);
        assert_eq!(q.speakers, vec!["dana", "Priya"]);
        assert!(q.after_unix.is_some());
        assert_eq!(q.kinds, vec![SearchHitKind::Segment]);
    }
}
