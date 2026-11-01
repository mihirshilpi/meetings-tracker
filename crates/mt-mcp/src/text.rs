//! Pure text helpers: the folder-scan search matcher, snippets with `**bold**` markers, and the conversion of the
//! index's HTML snippets into the plain-text form the MCP tools return (BACKEND-SPEC 1.4 `search_transcripts`).

/// Words of context around the first match in a fallback snippet (the index uses `snippet(..., 12)`).
pub(crate) const SNIPPET_WORDS: usize = 12;
/// Words shown before the first match in a fallback snippet.
const SNIPPET_LEAD_WORDS: usize = 4;
const ELLIPSIS: &str = "…";

/// Lowercased alphanumeric runs of a search query. Every one must prefix-match a word of the searched text.
///
/// This mirrors `fts_match_expression` + the `unicode61` tokenizer closely enough for the folder fallback: query
/// tokens are split on anything that is not a letter or digit, and empty queries yield no words.
pub(crate) fn query_words(query: &str) -> Vec<String> {
    word_spans(query)
        .into_iter()
        .map(|(s, e)| query[s..e].to_lowercase())
        .collect()
}

/// Byte ranges of the alphanumeric runs of `text`.
fn word_spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, text.len()));
    }
    out
}

/// True when every query word is a prefix of some word of `text` (case-insensitive). An empty query never matches.
pub(crate) fn matches_all(text: &str, words: &[String]) -> bool {
    if words.is_empty() {
        return false;
    }
    let lower: Vec<String> = word_spans(text)
        .into_iter()
        .map(|(s, e)| text[s..e].to_lowercase())
        .collect();
    words
        .iter()
        .all(|q| lower.iter().any(|w| w.starts_with(q.as_str())))
}

/// Snippet of `text` around the first matching word, with every matching word wrapped in `**`. `None` unless every
/// query word matches somewhere in `text`.
pub(crate) fn snippet(text: &str, words: &[String]) -> Option<String> {
    if !matches_all(text, words) {
        return None;
    }
    let spans = word_spans(text);
    let hit: Vec<bool> = spans
        .iter()
        .map(|&(s, e)| {
            let w = text[s..e].to_lowercase();
            words.iter().any(|q| w.starts_with(q.as_str()))
        })
        .collect();
    let first = hit.iter().position(|h| *h)?;
    let lo = first.saturating_sub(SNIPPET_LEAD_WORDS);
    let hi = (lo + SNIPPET_WORDS).min(spans.len());

    let mut out = String::with_capacity(text.len().min(256) + 16);
    if lo > 0 {
        out.push_str(ELLIPSIS);
    }
    let mut cursor = spans[lo].0;
    for i in lo..hi {
        let (s, e) = spans[i];
        out.push_str(&text[cursor..s]);
        if hit[i] {
            out.push_str("**");
            out.push_str(&text[s..e]);
            out.push_str("**");
        } else {
            out.push_str(&text[s..e]);
        }
        cursor = e;
    }
    if hi < spans.len() {
        out.push_str(ELLIPSIS);
    } else {
        out.push_str(&text[cursor..]);
    }
    Some(out.trim().to_owned())
}

/// Converts an index `snippet_html` (HTML-escaped text with `<b>`/`</b>` markers) into plain text with `**bold**`
/// markers.
pub(crate) fn html_snippet_to_plain(html: &str) -> String {
    let bolded = html.replace("<b>", "**").replace("</b>", "**");
    html_unescape(&bolded)
}

/// Reverses `mt_core::index::queries::html_escape` (`&amp; &lt; &gt; &quot; &#39;`). Unknown entities stay as they
/// are.
pub(crate) fn html_unescape(s: &str) -> String {
    const ENTITIES: [(&str, char); 5] = [
        ("&amp;", '&'),
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&quot;", '"'),
        ("&#39;", '\''),
    ];
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        match ENTITIES.iter().find(|(e, _)| tail.starts_with(e)) {
            Some((e, c)) => {
                out.push(*c);
                rest = &tail[e.len()..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(q: &str) -> Vec<String> {
        query_words(q)
    }

    #[test]
    fn query_words_split_and_lowercase() {
        assert_eq!(w("  Launch  Date "), vec!["launch", "date"]);
        assert_eq!(w("follow-up"), vec!["follow", "up"]);
        assert!(w(" -- ** ").is_empty());
    }

    #[test]
    fn matching_is_prefix_and_all_words() {
        assert!(matches_all("The November launch.", &w("nov laun")));
        assert!(!matches_all("The November launch.", &w("nov blog")));
        assert!(!matches_all("anything", &[]));
        assert!(matches_all("Déjà vu", &w("déj")));
    }

    #[test]
    fn snippet_bolds_matches_and_keeps_punctuation() {
        let s = snippet("Thanks. First item is the launch date.", &w("launch"));
        assert_eq!(s.as_deref(), Some("…First item is the **launch** date."));
        let s = snippet("Legal, the vendor contract.", &w("legal contract"));
        assert_eq!(s.as_deref(), Some("**Legal**, the vendor **contract**."));
        assert_eq!(snippet("nothing here", &w("launch")), None);
    }

    #[test]
    fn snippet_truncates_long_text() {
        let text = (0..40)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let s = snippet(&text, &w("w20")).unwrap_or_default();
        assert!(s.starts_with('…') && s.ends_with('…'), "{s}");
        assert!(s.contains("**w20**"));
        assert_eq!(s.split_whitespace().count(), SNIPPET_WORDS);
    }

    #[test]
    fn html_snippets_become_plain_markdown() {
        assert_eq!(
            html_snippet_to_plain(
                "p99 latency &lt;300 ms &amp; <b>no</b> errors &#39;ok&#39; &quot;x&quot; &bogus;"
            ),
            "p99 latency <300 ms & **no** errors 'ok' \"x\" &bogus;"
        );
        assert_eq!(html_unescape("&amp;lt;"), "&lt;");
    }
}
