//! Custom vocabulary: names and jargon the recogniser gets wrong, and the pass that corrects them.
//!
//! `vocabulary.json` in the support dir is a list of terms, each with optional "sounds like" spellings. The
//! [`Corrector`] built from it rewrites recognised text in three steps, strongest evidence first:
//!
//! 1. a listed sounds-like spelling becomes its term;
//! 2. a term written with other capitalisation or spacing ("riskspan", "risk span" for "RiskSpan") is fixed;
//! 3. a near miss (one letter off, two for long terms) becomes the term, but only when the misheard word is not
//!    itself an ordinary word, which needs a word list ([`load_system_dictionary`]). Without one, step 3 is off.
//!
//! [`Corrections`] counts the word-level corrections the user types by hand and offers a repeated one as a term.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use camino::Utf8Path;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::store::atomic::{atomic_write_json, read_json_opt};

/// Where a term came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TermSource {
    /// Typed in Settings (or accepted from a suggestion).
    #[default]
    User,
    /// A person's name, added automatically.
    Person,
}

/// One vocabulary entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Term {
    /// The spelling to end up with.
    pub term: String,
    /// Misspellings the recogniser produces for it.
    #[serde(default)]
    pub sounds_like: Vec<String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(default)]
    pub source: TermSource,
}

fn enabled_default() -> bool {
    true
}

impl Term {
    /// An enabled user term.
    pub fn new(term: &str, sounds_like: &[&str]) -> Self {
        Self {
            term: term.to_owned(),
            sounds_like: sounds_like.iter().map(|s| (*s).to_owned()).collect(),
            enabled: true,
            source: TermSource::User,
        }
    }
}

/// `vocabulary.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Vocabulary {
    #[serde(default = "schema_version_default")]
    pub schema_version: u32,
    #[serde(default)]
    pub terms: Vec<Term>,
}

fn schema_version_default() -> u32 {
    1
}

/// Most terms kept; more are dropped from the end on save.
pub const MAX_TERMS: usize = 2_000;
/// Longest term or sounds-like spelling, in characters.
pub const MAX_TERM_CHARS: usize = 80;

fn clean(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_TERM_CHARS)
        .collect()
}

impl Vocabulary {
    /// Reads the file; a missing file is an empty vocabulary.
    pub fn load(path: &Utf8Path) -> Result<Self> {
        Ok(read_json_opt::<Self>(path)?
            .unwrap_or_default()
            .normalised())
    }

    /// Writes the file (normalised first).
    pub fn save(&self, path: &Utf8Path) -> Result<()> {
        atomic_write_json(path, &self.clone().normalised())
    }

    /// Trims every spelling, drops empty terms and sounds-like spellings that add nothing, and merges terms that
    /// differ only in case or spacing (the first spelling wins; a user term beats a person term).
    pub fn normalised(mut self) -> Self {
        let mut out: Vec<Term> = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        for mut t in self.terms.drain(..) {
            t.term = clean(&t.term);
            let key = joined(&t.term);
            if key.is_empty() {
                continue;
            }
            let mut sl = Vec::new();
            for s in t.sounds_like.iter().map(|s| clean(s)) {
                let k = joined(&s);
                if !k.is_empty() && k != key && !sl.iter().any(|x: &String| joined(x) == k) {
                    sl.push(s);
                }
            }
            t.sounds_like = sl;
            match seen.get(&key) {
                Some(&i) => {
                    let have = &mut out[i];
                    for s in t.sounds_like {
                        if !have.sounds_like.iter().any(|x| joined(x) == joined(&s)) {
                            have.sounds_like.push(s);
                        }
                    }
                    if t.source == TermSource::User && have.source == TermSource::Person {
                        have.source = TermSource::User;
                        have.term = t.term;
                        have.enabled = t.enabled;
                    }
                }
                None => {
                    seen.insert(key, out.len());
                    out.push(t);
                }
            }
        }
        out.truncate(MAX_TERMS);
        self.terms = out;
        self.schema_version = schema_version_default();
        self
    }

    /// Adds `names` as person terms where no term with that spelling exists yet, and drops person terms whose name
    /// is no longer in `names` (a user's own terms and switched-off person terms are left alone). Returns whether
    /// anything changed.
    pub fn sync_people<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) -> bool {
        let wanted: HashMap<String, &str> = names
            .into_iter()
            .map(|n| (joined(n), n))
            .filter(|(k, _)| !k.is_empty())
            .collect();
        let before = self.terms.clone();
        self.terms.retain(|t| {
            t.source != TermSource::Person || !t.enabled || wanted.contains_key(&joined(&t.term))
        });
        let have: HashSet<String> = self.terms.iter().map(|t| joined(&t.term)).collect();
        let mut add: Vec<&str> = wanted
            .iter()
            .filter(|(k, _)| !have.contains(*k))
            .map(|(_, n)| *n)
            .collect();
        add.sort_unstable();
        for n in add {
            self.terms.push(Term {
                term: clean(n),
                sounds_like: Vec::new(),
                enabled: true,
                source: TermSource::Person,
            });
        }
        self.terms != before
    }

    /// Whether a term with this spelling (ignoring case and spacing) exists.
    pub fn contains(&self, term: &str) -> bool {
        let k = joined(term);
        self.terms.iter().any(|t| joined(&t.term) == k)
    }
}

/// The letters and digits of `s`, lower-cased, everything else removed ("Fannie-Mae" → "fanniemae").
fn joined(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Byte ranges of the words (runs of letters and digits) in `s`.
fn word_spans(s: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(st)) => {
                spans.push((st, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(st) = start {
        spans.push((st, s.len()));
    }
    spans
}

/// Optimal string alignment distance (insert, delete, substitute, swap neighbours), stopping early above `max`.
fn edit_distance(a: &[char], b: &[char], max: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    let mut prev2: Vec<usize> = vec![0; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        let mut row_min = cur[0];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut d = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(prev2[j - 2] + 1);
            }
            cur[j] = d;
            row_min = row_min.min(d);
        }
        if row_min > max {
            return None;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    Some(prev[b.len()]).filter(|d| *d <= max)
}

/// A set of ordinary lower-case words; a word in it is never treated as a misheard term.
pub type Dictionary = Arc<HashSet<String>>;

/// The system word list (`/usr/share/dict/words`, present on macOS), lower-cased. `None` when there is none.
pub fn load_system_dictionary() -> Option<Dictionary> {
    let text = std::fs::read_to_string("/usr/share/dict/words").ok()?;
    let set: HashSet<String> = text
        .lines()
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    (set.len() > 1_000).then(|| Arc::new(set))
}

/// Shortest term (letters and digits) that near-miss matching is tried for.
pub const FUZZY_MIN_LEN: usize = 6;
/// Terms at least this long tolerate two letters off instead of one.
pub const FUZZY_TWO_LEN: usize = 9;
/// Most words of text one match may span.
const MAX_SPAN_WORDS: usize = 4;

struct FuzzyTerm {
    key: Vec<char>,
    words: usize,
    term: String,
}

/// The correction pass for one vocabulary.
pub struct Corrector {
    /// joined spelling → term, for sounds-like spellings and for the terms themselves.
    exact: HashMap<String, String>,
    fuzzy: Vec<FuzzyTerm>,
    dictionary: Option<Dictionary>,
    max_words: usize,
}

impl Corrector {
    /// Builds the pass from the enabled terms. `dictionary` switches near-miss matching on.
    pub fn new(vocabulary: &Vocabulary, dictionary: Option<Dictionary>) -> Self {
        let mut exact = HashMap::new();
        let mut fuzzy = Vec::new();
        let mut max_words = 1;
        let terms: Vec<&Term> = vocabulary.terms.iter().filter(|t| t.enabled).collect();
        // Terms first, so a sounds-like spelling can never capture another term's own spelling.
        for t in &terms {
            let key = joined(&t.term);
            if key.is_empty() {
                continue;
            }
            let words = word_spans(&t.term).len();
            max_words = max_words.max(words + 1);
            exact.entry(key.clone()).or_insert_with(|| t.term.clone());
            if key.chars().count() >= FUZZY_MIN_LEN && !key.chars().any(|c| c.is_numeric()) {
                fuzzy.push(FuzzyTerm {
                    key: key.chars().collect(),
                    words,
                    term: t.term.clone(),
                });
            }
        }
        for t in &terms {
            for s in &t.sounds_like {
                let key = joined(s);
                if key.is_empty() {
                    continue;
                }
                max_words = max_words.max(word_spans(s).len());
                exact.entry(key).or_insert_with(|| t.term.clone());
            }
        }
        Self {
            exact,
            fuzzy,
            dictionary,
            max_words: max_words.min(MAX_SPAN_WORDS),
        }
    }

    /// No enabled term: [`Corrector::correct`] returns its input.
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty()
    }

    fn is_ordinary(&self, word: &str) -> bool {
        let Some(dict) = &self.dictionary else {
            return true;
        };
        if dict.contains(word) {
            return true;
        }
        ["'s", "s", "es", "ed", "ing", "d", "ly"]
            .iter()
            .filter_map(|suf| word.strip_suffix(suf))
            .any(|stem| stem.len() >= 3 && dict.contains(stem))
    }

    fn fuzzy_match(&self, key: &str, words: &[String]) -> Option<&str> {
        if self.dictionary.is_none() || key.chars().any(|c| c.is_numeric()) {
            return None;
        }
        // An ordinary word (or a run of ordinary words) is what was said, however close it is to a term.
        if words.iter().all(|w| self.is_ordinary(w)) {
            return None;
        }
        let chars: Vec<char> = key.chars().collect();
        let mut best: Option<(usize, &FuzzyTerm)> = None;
        let mut tie = false;
        for t in &self.fuzzy {
            if t.key[0] != chars[0] || words.len().abs_diff(t.words) > 1 {
                continue;
            }
            let max = if t.key.len() >= FUZZY_TWO_LEN { 2 } else { 1 };
            let Some(d) = edit_distance(&chars, &t.key, max) else {
                continue;
            };
            match best {
                Some((bd, _)) if d > bd => {}
                Some((bd, bt)) if d == bd => tie |= bt.term != t.term,
                _ => {
                    best = Some((d, t));
                    tie = false;
                }
            }
        }
        // Two terms equally close: guessing would be wrong half the time.
        best.filter(|_| !tie).map(|(_, t)| t.term.as_str())
    }

    /// `text` with every recognised misspelling replaced by its term. Punctuation and everything else is kept.
    pub fn correct(&self, text: &str) -> String {
        if self.is_empty() {
            return text.to_owned();
        }
        let spans = word_spans(text);
        let lower: Vec<String> = spans
            .iter()
            .map(|(s, e)| text[*s..*e].to_lowercase())
            .collect();
        let mut out = String::with_capacity(text.len() + 16);
        let mut copied = 0;
        let mut i = 0;
        while i < spans.len() {
            let limit = self.max_words.min(spans.len() - i);
            // Only spaces, hyphens and apostrophes may sit inside a match: never across a sentence or clause.
            let joinable = |n: usize| {
                (1..n).all(|k| {
                    text[spans[i + k - 1].1..spans[i + k].0]
                        .chars()
                        .all(|c| c == ' ' || c == '-' || c == '\u{2019}' || c == '\'')
                })
            };
            let key_of = |n: usize| lower[i..i + n].concat();
            let hit = (1..=limit)
                .rev()
                .filter(|n| joinable(*n))
                .find_map(|n| self.exact.get(&key_of(n)).map(|t| (n, t.as_str())))
                .or_else(|| {
                    (1..=limit).rev().filter(|n| joinable(*n)).find_map(|n| {
                        self.fuzzy_match(&key_of(n), &lower[i..i + n])
                            .map(|t| (n, t))
                    })
                });
            match hit {
                Some((n, term)) => {
                    let (start, end) = (spans[i].0, spans[i + n - 1].1);
                    out.push_str(&text[copied..start]);
                    out.push_str(term);
                    copied = end;
                    i += n;
                }
                None => i += 1,
            }
        }
        out.push_str(&text[copied..]);
        out
    }
}

/// A vocabulary entry the app offers after the user made the same correction more than once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TermSuggestion {
    /// The spelling the user keeps typing.
    pub term: String,
    /// What the recogniser wrote instead (empty for a pure capitalisation or spacing fix).
    pub sounds_like: Vec<String>,
    /// How many times the user made this correction.
    pub count: u32,
}

/// `state/corrections.json`: how often each hand-made word correction happened, and which offers were declined.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Corrections {
    /// `"<from>\t<to>"` → times seen.
    #[serde(default)]
    pub counts: HashMap<String, u32>,
    /// Keys the user declined; never offered again.
    #[serde(default)]
    pub dismissed: HashSet<String>,
}

/// Corrections needed before one is offered as a term.
pub const SUGGEST_AFTER: u32 = 2;
/// Most distinct corrections remembered; the rarest are forgotten beyond this.
const MAX_CORRECTIONS: usize = 5_000;

fn correction_key(from: &str, to: &str) -> String {
    format!("{}\t{}", from.to_lowercase(), to)
}

impl Corrections {
    /// Reads the file; missing is empty.
    pub fn load(path: &Utf8Path) -> Result<Self> {
        Ok(read_json_opt(path)?.unwrap_or_default())
    }

    /// Writes the file.
    pub fn save(&self, path: &Utf8Path) -> Result<()> {
        atomic_write_json(path, self)
    }

    /// Counts the word-level corrections between `before` and `after` and returns the ones that just became worth
    /// offering: seen [`SUGGEST_AFTER`] times, not declined, and not in `vocabulary` already.
    pub fn record(
        &mut self,
        before: &str,
        after: &str,
        vocabulary: &Vocabulary,
    ) -> Vec<TermSuggestion> {
        let mut out = Vec::new();
        for (from, to) in word_corrections(before, after) {
            let key = correction_key(&from, &to);
            let n = self.counts.entry(key.clone()).or_insert(0);
            *n += 1;
            if *n >= SUGGEST_AFTER
                && !self.dismissed.contains(&key)
                && !vocabulary_covers(vocabulary, &from, &to)
            {
                out.push(suggestion(&from.to_lowercase(), &to, *n));
            }
        }
        if self.counts.len() > MAX_CORRECTIONS {
            let mut by_count: Vec<(String, u32)> =
                self.counts.iter().map(|(k, v)| (k.clone(), *v)).collect();
            by_count.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            by_count.truncate(MAX_CORRECTIONS / 2);
            self.counts = by_count.into_iter().collect();
        }
        out
    }

    /// Every correction currently worth offering, most frequent first.
    pub fn suggestions(&self, vocabulary: &Vocabulary) -> Vec<TermSuggestion> {
        let mut out: Vec<TermSuggestion> = self
            .counts
            .iter()
            .filter(|(k, n)| **n >= SUGGEST_AFTER && !self.dismissed.contains(*k))
            .filter_map(|(k, n)| {
                let (from, to) = k.split_once('\t')?;
                (!vocabulary_covers(vocabulary, from, to)).then(|| suggestion(from, to, *n))
            })
            .collect();
        out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.term.cmp(&b.term)));
        out
    }

    /// The user declined the offer for correcting `from` to `term`.
    pub fn dismiss(&mut self, from: &str, term: &str) {
        self.dismissed.insert(correction_key(from, term));
    }
}

fn suggestion(from: &str, to: &str, count: u32) -> TermSuggestion {
    TermSuggestion {
        term: to.to_owned(),
        sounds_like: if joined(from) == joined(to) {
            Vec::new()
        } else {
            vec![from.to_owned()]
        },
        count,
    }
}

fn vocabulary_covers(v: &Vocabulary, from: &str, to: &str) -> bool {
    let (jf, jt) = (joined(from), joined(to));
    v.terms.iter().any(|t| {
        joined(&t.term) == jt && (jf == jt || t.sounds_like.iter().any(|s| joined(s) == jf))
    })
}

/// The replaced word runs between two versions of a line: `("risk span", "RiskSpan")`. Only short replacements
/// count (at most three words on either side, the new side at least three letters); inserted or removed words, and
/// rewrites of most of the line, teach nothing about vocabulary.
pub fn word_corrections(before: &str, after: &str) -> Vec<(String, String)> {
    let (bs, as_) = (word_spans(before), word_spans(after));
    let bw: Vec<&str> = bs.iter().map(|(s, e)| &before[*s..*e]).collect();
    let aw: Vec<&str> = as_.iter().map(|(s, e)| &after[*s..*e]).collect();
    // Longest common subsequence over words, then every gap between matched words is one replacement.
    let (n, m) = (bw.len(), aw.len());
    if n == 0 || m == 0 || n > 400 || m > 400 {
        return Vec::new();
    }
    let mut lcs = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if bw[i] == aw[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    let (mut gi, mut gj) = (0, 0);
    let flush = |gi: usize, i: usize, gj: usize, j: usize, out: &mut Vec<(String, String)>| {
        let (bl, al) = (i - gi, j - gj);
        if (1..=3).contains(&bl) && (1..=3).contains(&al) {
            let from = &before[bs[gi].0..bs[i - 1].1];
            let to = &after[as_[gj].0..as_[j - 1].1];
            if joined(to).chars().count() >= 3 && from != to {
                out.push((from.to_owned(), to.to_owned()));
            }
        }
    };
    while i < n && j < m {
        if bw[i] == aw[j] {
            flush(gi, i, gj, j, &mut out);
            i += 1;
            j += 1;
            gi = i;
            gj = j;
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    flush(gi, n, gj, m, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(words: &[&str]) -> Option<Dictionary> {
        Some(Arc::new(words.iter().map(|w| (*w).to_owned()).collect()))
    }

    fn vocab(terms: Vec<Term>) -> Vocabulary {
        Vocabulary {
            schema_version: 1,
            terms,
        }
    }

    #[test]
    fn sounds_like_casing_and_spacing() {
        let v = vocab(vec![
            Term::new("RiskSpan", &["risk spam"]),
            Term::new("Mihir", &["me here", "mihear"]),
            Term::new("Fannie Mae", &[]),
            Term::new("CPR", &[]),
        ]);
        let c = Corrector::new(&v, None);
        assert_eq!(
            c.correct("so me here from risk spam said riskspan, Risk Span and RISKSPAN."),
            "so Mihir from RiskSpan said RiskSpan, RiskSpan and RiskSpan."
        );
        assert_eq!(c.correct("fanniemae's cpr is up"), "Fannie Mae's CPR is up");
        assert_eq!(c.correct("Fannie-mae"), "Fannie Mae");
        // A match never crosses punctuation, and untouched text is returned byte for byte.
        assert_eq!(c.correct("at risk. Span of time"), "at risk. Span of time");
        assert_eq!(c.correct("  nothing here…  "), "  nothing here…  ");
        assert_eq!(c.correct(""), "");
    }

    #[test]
    fn near_misses_need_a_dictionary_and_spare_ordinary_words() {
        let v = vocab(vec![
            Term::new("Suhrud", &[]),
            Term::new("Claude", &[]),
            Term::new("Snowflake", &[]),
            Term::new("Okta", &[]),
        ]);
        let off = Corrector::new(&v, None);
        assert_eq!(off.correct("ask surud"), "ask surud");
        let c = Corrector::new(
            &v,
            dict(&["clause", "cloud", "snow", "flake", "ask", "the"]),
        );
        assert_eq!(c.correct("ask Suhrod and suhrud"), "ask Suhrud and Suhrud");
        assert_eq!(c.correct("the clause in clauses"), "the clause in clauses");
        assert_eq!(c.correct("Claudd said"), "Claude said");
        assert_eq!(
            c.correct("on snowflack and snow flaik"),
            "on Snowflake and Snowflake"
        );
        assert_eq!(
            c.correct("snow flake"),
            "Snowflake",
            "spacing is an exact match"
        );
        assert_eq!(
            c.correct("octa"),
            "octa",
            "short terms are only matched exactly"
        );
        assert_eq!(c.correct("xuhrud"), "xuhrud", "the first letter must agree");
    }

    #[test]
    fn equally_close_terms_are_left_alone() {
        let v = vocab(vec![Term::new("Marcus", &[]), Term::new("Marcos", &[])]);
        let c = Corrector::new(&v, dict(&[]));
        assert_eq!(c.correct("marcis"), "marcis");
        assert_eq!(c.correct("marcus"), "Marcus");
    }

    #[test]
    fn disabled_terms_do_nothing() {
        let mut t = Term::new("RiskSpan", &["risk spam"]);
        t.enabled = false;
        let c = Corrector::new(&vocab(vec![t]), None);
        assert!(c.is_empty());
        assert_eq!(c.correct("risk spam"), "risk spam");
    }

    #[test]
    fn normalise_merges_and_sync_people() {
        let v = vocab(vec![
            Term {
                source: TermSource::Person,
                ..Term::new("priya shah", &[])
            },
            Term::new("  Priya   Shah ", &["pria shaw", "Priya Shah", ""]),
            Term::new("   ", &["x"]),
        ])
        .normalised();
        assert_eq!(v.terms.len(), 1);
        assert_eq!(v.terms[0].term, "Priya Shah");
        assert_eq!(v.terms[0].source, TermSource::User);
        assert_eq!(v.terms[0].sounds_like, ["pria shaw"]);

        let mut v = v;
        assert!(v.sync_people(["Priya Shah", "Patrick Doherty"]));
        assert_eq!(v.terms.len(), 2);
        assert_eq!(v.terms[1].source, TermSource::Person);
        assert!(!v.sync_people(["Priya Shah", "Patrick Doherty"]));
        // A person who is gone takes their automatic term along; a switched-off one stays switched off.
        v.terms.push(Term {
            enabled: false,
            source: TermSource::Person,
            ..Term::new("Old Name", &[])
        });
        assert!(v.sync_people(["Priya Shah"]));
        assert_eq!(
            v.terms.iter().map(|t| t.term.as_str()).collect::<Vec<_>>(),
            ["Priya Shah", "Old Name"]
        );
    }

    #[test]
    fn file_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = Utf8Path::from_path(tmp.path())
            .unwrap()
            .join("vocabulary.json");
        assert_eq!(Vocabulary::load(&path).unwrap().terms.len(), 0);
        let v = vocab(vec![Term::new("RiskSpan", &["risk spam"])]);
        v.save(&path).unwrap();
        assert_eq!(Vocabulary::load(&path).unwrap(), v);
        std::fs::write(&path, r#"{"terms":[{"term":"Edge"}]}"#).unwrap();
        let v = Vocabulary::load(&path).unwrap();
        assert!(v.terms[0].enabled);
    }

    #[test]
    fn word_corrections_find_short_replacements() {
        assert_eq!(
            word_corrections(
                "we met risk span and surud today",
                "we met RiskSpan and Suhrud today"
            ),
            [
                ("risk span".to_owned(), "RiskSpan".to_owned()),
                ("surud".to_owned(), "Suhrud".to_owned())
            ]
        );
        assert!(word_corrections("hello there", "hello there friend").is_empty());
        assert!(word_corrections("a b c d e f", "totally different words in this line").is_empty());
        assert!(word_corrections("same", "same").is_empty());
    }

    #[test]
    fn repeated_corrections_become_suggestions_once() {
        let mut c = Corrections::default();
        let mut v = Vocabulary::default();
        assert!(c.record("ask surud", "ask Suhrud", &v).is_empty());
        let s = c.record("then Surud said", "then Suhrud said", &v);
        assert_eq!(
            s,
            [TermSuggestion {
                term: "Suhrud".into(),
                sounds_like: vec!["surud".into()],
                count: 2
            }]
        );
        assert_eq!(c.suggestions(&v), s);
        v.terms.push(Term::new("Suhrud", &["surud"]));
        assert!(c.suggestions(&v).is_empty());
        assert!(c.record("surud again", "Suhrud again", &v).is_empty());

        c.record("riskspan", "RiskSpan", &Vocabulary::default());
        let s = c.record("riskspan", "RiskSpan", &Vocabulary::default());
        assert_eq!(s[0].sounds_like, Vec::<String>::new());
        c.dismiss("riskspan", "RiskSpan");
        assert!(c.suggestions(&v).is_empty());
    }
}
