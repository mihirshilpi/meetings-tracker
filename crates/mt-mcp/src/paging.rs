//! Cursor paging shared by every list-shaped tool and by `resources/list`.
//!
//! A cursor is opaque to the caller: URL-safe base64 of `v1|<kind>|<skip>|<anchor>`. `anchor` is the key of the last
//! item of the previous page and `skip` how many items came before the next one. The next page starts right after
//! the anchor when it is still in the list (so a meeting that finishes between two calls does not shift the pages)
//! and at `skip` otherwise. `kind` ties a cursor to the tool that issued it.

use base64::Engine as _;
use rmcp::ErrorData;

const VERSION: &str = "v1";
const ENGINE: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// One page cut out of a fully computed list.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Paged<T> {
    pub items: Vec<T>,
    /// Pass back as `cursor` for the next page; `None` on the last page.
    pub next_cursor: Option<String>,
    /// Number of items in the whole list.
    pub total: u64,
}

fn encode(kind: &str, skip: usize, anchor: &str) -> String {
    ENGINE.encode(format!("{VERSION}|{kind}|{skip}|{anchor}"))
}

fn decode(kind: &str, cursor: &str) -> Result<(usize, String), ErrorData> {
    let bad = || {
        ErrorData::invalid_params(
            format!(
                "cursor {cursor:?} is not valid here; pass the next_cursor of the previous {kind} result unchanged, or omit it to start from the beginning"
            ),
            None,
        )
    };
    let raw = ENGINE.decode(cursor.trim()).map_err(|_| bad())?;
    let raw = String::from_utf8(raw).map_err(|_| bad())?;
    let mut parts = raw.splitn(4, '|');
    let (Some(v), Some(k), Some(skip), Some(anchor)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad());
    };
    if v != VERSION || k != kind {
        return Err(bad());
    }
    let skip = skip.parse::<usize>().map_err(|_| bad())?;
    Ok((skip, anchor.to_owned()))
}

/// Cuts the page that follows `cursor` out of `all`. `key` must identify an item within the list.
pub(crate) fn paginate<T>(
    all: Vec<T>,
    cursor: Option<&str>,
    limit: usize,
    kind: &str,
    key: impl Fn(&T) -> String,
) -> Result<Paged<T>, ErrorData> {
    let total = all.len();
    let start = match cursor.map(str::trim).filter(|c| !c.is_empty()) {
        None => 0,
        Some(c) => {
            let (skip, anchor) = decode(kind, c)?;
            match all.iter().position(|item| key(item) == anchor) {
                Some(i) => i + 1,
                None => skip.min(total),
            }
        }
    };
    let limit = limit.max(1);
    let end = start.saturating_add(limit).min(total);
    let mut items: Vec<T> = all.into_iter().skip(start).take(end - start).collect();
    let next_cursor = match items.last() {
        Some(last) if end < total => Some(encode(kind, end, &key(last))),
        _ => None,
    };
    items.shrink_to_fit();
    Ok(Paged {
        items,
        next_cursor,
        total: u64::try_from(total).unwrap_or(u64::MAX),
    })
}

/// `0` or absent → `default`; otherwise clamped to `max`.
pub(crate) fn effective_limit(limit: Option<u32>, default: u32, max: u32) -> usize {
    let n = match limit {
        None | Some(0) => default,
        Some(n) => n.min(max),
    };
    usize::try_from(n).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(all: &[&str], cursor: Option<&str>, limit: usize) -> Paged<String> {
        paginate(
            all.iter().map(|s| s.to_string()).collect(),
            cursor,
            limit,
            "t",
            |s| s.clone(),
        )
        .expect("page")
    }

    #[test]
    fn walks_every_item_once() {
        let all = ["e", "d", "c", "b", "a"];
        let p1 = page(&all, None, 2);
        assert_eq!(p1.items, ["e", "d"]);
        assert_eq!(p1.total, 5);
        let p2 = page(&all, p1.next_cursor.as_deref(), 2);
        assert_eq!(p2.items, ["c", "b"]);
        let p3 = page(&all, p2.next_cursor.as_deref(), 2);
        assert_eq!(p3.items, ["a"]);
        assert_eq!(p3.next_cursor, None);
    }

    #[test]
    fn a_new_item_at_the_front_does_not_shift_the_next_page() {
        let p1 = page(&["e", "d", "c", "b"], None, 2);
        let p2 = page(&["f", "e", "d", "c", "b"], p1.next_cursor.as_deref(), 2);
        assert_eq!(p2.items, ["c", "b"]);
        assert_eq!(p2.total, 5);
    }

    #[test]
    fn a_vanished_anchor_falls_back_to_the_position() {
        let p1 = page(&["e", "d", "c", "b"], None, 2);
        let p2 = page(&["e", "c", "b"], p1.next_cursor.as_deref(), 2);
        assert_eq!(p2.items, ["b"]);
    }

    #[test]
    fn exact_fit_has_no_next_cursor_and_empty_lists_work() {
        assert_eq!(page(&["a", "b"], None, 2).next_cursor, None);
        let empty = page(&[], None, 5);
        assert!(empty.items.is_empty());
        assert_eq!(empty.total, 0);
    }

    #[test]
    fn foreign_and_garbage_cursors_are_caller_errors() {
        let p1 = page(&["c", "b", "a"], None, 1);
        let cursor = p1.next_cursor.expect("cursor");
        let other = paginate(vec!["x".to_owned()], Some(&cursor), 1, "other", |s| {
            s.clone()
        });
        assert_eq!(
            other.expect_err("kind mismatch").code,
            rmcp::model::ErrorCode::INVALID_PARAMS
        );
        for junk in ["???", "aGVsbG8", "djF8dHxub3BlfA"] {
            let r = paginate(vec!["x".to_owned()], Some(junk), 1, "t", |s| s.clone());
            assert!(r.is_err(), "{junk}");
        }
    }

    #[test]
    fn limits_clamp() {
        assert_eq!(effective_limit(None, 50, 500), 50);
        assert_eq!(effective_limit(Some(0), 50, 500), 50);
        assert_eq!(effective_limit(Some(7), 50, 500), 7);
        assert_eq!(effective_limit(Some(9999), 50, 500), 500);
    }
}
