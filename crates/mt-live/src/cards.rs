//! Cards: short notes an agent puts in front of the user during a meeting.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

pub const TITLE_MAX: usize = 200;
pub const BODY_MAX: usize = 4000;
pub const ACTIONS_MAX: usize = 3;
pub const LABEL_MAX: usize = 40;
pub const URL_MAX: usize = 2000;
pub const SOURCE_MAX: usize = 60;
pub const KEY_MAX: usize = 120;
/// Longest a card may stay up when it asks for a lifetime.
pub const TTL_MAX_S: u32 = 3600;
/// Cards kept in memory (oldest dropped first).
pub const CARDS_KEPT: usize = 100;
/// Cards accepted per rolling minute.
pub const CARDS_PER_MINUTE: usize = 30;

/// How the app styles the card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    /// Something useful to know.
    #[default]
    Info,
    /// An answer to a question that was just asked in the meeting.
    Answer,
    /// Needs attention now.
    Alert,
    /// A task the agent did or proposes.
    Action,
}

/// A button on a card. With `url` the app opens it; either way a `card_action` event tells agents it was pressed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardAction {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// What an agent sends.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewCard {
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub kind: CardKind,
    /// Opened when the card itself is clicked.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub actions: Vec<CardAction>,
    /// Who is speaking, e.g. "Hermes".
    #[serde(default)]
    pub source: Option<String>,
    /// Seconds until the card dismisses itself. Omitted: it stays until dismissed.
    #[serde(default)]
    pub ttl_s: Option<u32>,
    /// A card with the same key replaces the earlier one in place (for answers that are refined).
    #[serde(default)]
    pub dedupe_key: Option<String>,
    /// Transcript segment this card is about, if any.
    #[serde(default)]
    pub segment_id: Option<String>,
}

/// A card as stored and shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub meeting_id: Option<String>,
    pub kind: CardKind,
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub actions: Vec<CardAction>,
    pub source: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub dedupe_key: Option<String>,
    pub segment_id: Option<String>,
    pub dismissed: bool,
}

fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect::<String>()
        .trim()
        .to_owned()
}

fn clean_opt(s: Option<String>) -> Option<String> {
    s.map(|s| clean(&s)).filter(|s| !s.is_empty())
}

fn check_len(what: &str, s: &str, max: usize) -> Result<()> {
    if s.chars().count() > max {
        return Err(Error::Invalid(format!(
            "{what} is longer than {max} characters"
        )));
    }
    Ok(())
}

/// Only web links: a card must not be able to open a file or another app's URL scheme.
fn check_url(what: &str, url: &str) -> Result<()> {
    check_len(what, url, URL_MAX)?;
    let ok = reqwest::Url::parse(url)
        .map(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
        .unwrap_or(false);
    if !ok {
        return Err(Error::Invalid(format!(
            "{what} must be an http or https link"
        )));
    }
    Ok(())
}

impl NewCard {
    /// Trims and validates; the result is safe to show.
    pub fn validated(mut self) -> Result<Self> {
        self.title = clean(&self.title).replace('\n', " ");
        if self.title.is_empty() {
            return Err(Error::Invalid("title is required".into()));
        }
        check_len("title", &self.title, TITLE_MAX)?;
        self.body = clean_opt(self.body);
        if let Some(b) = &self.body {
            check_len("body", b, BODY_MAX)?;
        }
        self.url = clean_opt(self.url);
        if let Some(u) = &self.url {
            check_url("url", u)?;
        }
        self.source = clean_opt(self.source);
        if let Some(s) = &self.source {
            check_len("source", s, SOURCE_MAX)?;
        }
        self.dedupe_key = clean_opt(self.dedupe_key);
        if let Some(k) = &self.dedupe_key {
            check_len("dedupe_key", k, KEY_MAX)?;
        }
        self.segment_id = clean_opt(self.segment_id);
        if let Some(k) = &self.segment_id {
            check_len("segment_id", k, KEY_MAX)?;
        }
        if self.actions.len() > ACTIONS_MAX {
            return Err(Error::Invalid(format!(
                "at most {ACTIONS_MAX} actions per card"
            )));
        }
        for a in &mut self.actions {
            a.id = clean(&a.id);
            a.label = clean(&a.label).replace('\n', " ");
            if a.id.is_empty() || a.label.is_empty() {
                return Err(Error::Invalid("an action needs an id and a label".into()));
            }
            check_len("action id", &a.id, KEY_MAX)?;
            check_len("action label", &a.label, LABEL_MAX)?;
            a.url = clean_opt(a.url.take());
            if let Some(u) = &a.url {
                check_url("action url", u)?;
            }
        }
        if let Some(t) = self.ttl_s
            && !(1..=TTL_MAX_S).contains(&t)
        {
            return Err(Error::Invalid(format!(
                "ttl_s must be between 1 and {TTL_MAX_S}"
            )));
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(title: &str) -> NewCard {
        NewCard {
            title: title.into(),
            ..NewCard::default()
        }
    }

    #[test]
    fn title_is_required_and_trimmed() {
        assert!(card("  ").validated().is_err());
        assert_eq!(card(" Hi\nthere ").validated().unwrap().title, "Hi there");
        assert!(card(&"x".repeat(TITLE_MAX + 1)).validated().is_err());
    }

    #[test]
    fn only_web_links() {
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "msteams://x",
            "notaurl",
        ] {
            let mut c = card("t");
            c.url = Some(bad.into());
            assert!(c.validated().is_err(), "{bad}");
        }
        let mut c = card("t");
        c.url = Some("https://example.com/a?b=1".into());
        assert!(c.validated().is_ok());
    }

    #[test]
    fn actions_and_ttl_are_bounded() {
        let mut c = card("t");
        c.actions = (0..4)
            .map(|i| CardAction {
                id: format!("a{i}"),
                label: "Go".into(),
                url: None,
            })
            .collect();
        assert!(c.validated().is_err());
        let mut c = card("t");
        c.ttl_s = Some(0);
        assert!(c.validated().is_err());
        let mut c = card("t");
        c.ttl_s = Some(TTL_MAX_S);
        assert!(c.validated().is_ok());
    }

    #[test]
    fn kind_defaults_to_info() {
        let c: NewCard = serde_json::from_str(r#"{"title":"x"}"#).unwrap();
        assert_eq!(c.kind, CardKind::Info);
        let c: NewCard = serde_json::from_str(r#"{"title":"x","kind":"answer"}"#).unwrap();
        assert_eq!(c.kind, CardKind::Answer);
    }
}
