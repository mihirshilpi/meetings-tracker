//! Prompts: ready-made starting points that show up in the client's menu (slash commands in Claude Code, the "+"
//! menu in Claude Desktop).
//!
//! A prompt does no analysis. It resolves its arguments (which meeting, which person, which week), attaches the
//! transcript when one meeting is meant, and states the task; the model does the reading and the thinking.

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Utc};
use rmcp::ErrorData;
use rmcp::model::{
    CacheScope, CompleteRequestParams, CompleteResult, CompletionInfo, GetPromptResult, JsonObject,
    ListPromptsResult, Prompt, PromptArgument, PromptMessage, Reference, Role,
};

use crate::catalog::{Catalog, ListFilter, no_such_meeting};
use crate::resources::{MARKDOWN_MIME, transcript_uri};
use crate::server::MeetingsServer;
use crate::tools::{
    McpMeetingSummary, bad_param, name_matches, render_selection_markdown, select_lines,
    to_local_string,
};

pub const ACTION_ITEMS: &str = "action_items";
pub const FOLLOW_UP_MESSAGE: &str = "follow_up_message";
pub const PREPARE_FOR_MEETING: &str = "prepare_for_meeting";
pub const WEEKLY_REVIEW: &str = "weekly_review";
pub const DECISIONS_ABOUT: &str = "decisions_about";

/// Most transcript characters a prompt embeds; a longer meeting is read with the tools instead.
pub const EMBED_MAX_CHARS: usize = 120_000;
/// Completion values returned at most.
const MAX_COMPLETIONS: usize = 20;

const MEETING_ARG: &str = "A meeting: \"latest\" (default), words from its title, or its id";

/// Every prompt, in menu order.
pub fn prompts() -> Vec<Prompt> {
    let arg = |name: &str, description: &str, required: bool| {
        PromptArgument::new(name)
            .with_description(description)
            .with_required(required)
    };
    vec![
        Prompt::new(
            ACTION_ITEMS,
            Some(
                "Action items, owners and deadlines from one meeting, each with the time it was said",
            ),
            Some(vec![arg("meeting", MEETING_ARG, false)]),
        )
        .with_title("Action items from a meeting"),
        Prompt::new(
            FOLLOW_UP_MESSAGE,
            Some("Draft the follow-up message for one meeting: decisions, action items, open questions"),
            Some(vec![
                arg("meeting", MEETING_ARG, false),
                arg(
                    "audience",
                    "Who the message is for, e.g. \"the attendees\" (default) or \"my manager\"",
                    false,
                ),
            ]),
        )
        .with_title("Follow-up message for a meeting"),
        Prompt::new(
            PREPARE_FOR_MEETING,
            Some(
                "Brief me before meeting someone: what we last discussed, what each of us promised, what is open",
            ),
            Some(vec![
                arg("person", "Name of the person, or part of it", true),
                arg("topic", "What the upcoming meeting is about (optional)", false),
            ]),
        )
        .with_title("Prepare for a meeting with someone"),
        Prompt::new(
            WEEKLY_REVIEW,
            Some("Review one week of meetings: what was decided, what I committed to, what is still open"),
            Some(vec![arg(
                "week_of",
                "Any date in the week to review, YYYY-MM-DD (default: this week)",
                false,
            )]),
        )
        .with_title("Weekly review of my meetings"),
        Prompt::new(
            DECISIONS_ABOUT,
            Some("Trace what was said and decided about a topic across meetings, in time order"),
            Some(vec![
                arg("topic", "The project, customer, feature or question", true),
                arg(
                    "since",
                    "Only meetings from this date on, YYYY-MM-DD (default: all)",
                    false,
                ),
            ]),
        )
        .with_title("What was decided about a topic"),
    ]
}

/// A trimmed, non-empty string argument.
fn arg<'a>(args: &'a JsonObject, name: &str) -> Option<&'a str> {
    args.get(name)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The meeting a `meeting` argument means: the newest for nothing or "latest", an exact id, or the newest whose
/// title or participants match the words.
pub(crate) fn resolve_meeting(
    c: &Catalog,
    want: Option<&str>,
) -> Result<McpMeetingSummary, ErrorData> {
    let all = |query: Option<String>| {
        c.list(&ListFilter {
            query,
            limit: usize::MAX,
            ..Default::default()
        })
    };
    let want = want.filter(|w| !matches!(w.to_lowercase().as_str(), "latest" | "last" | "newest"));
    let Some(want) = want else {
        return all(None)?.into_iter().next().ok_or_else(|| {
            ErrorData::resource_not_found("no meetings have been recorded yet", None)
        });
    };
    if let Ok((id, _)) = c.meeting_dir(want) {
        return all(None)?
            .into_iter()
            .find(|m| m.id == id)
            .ok_or_else(|| no_such_meeting(want));
    }
    // Completions offer "Title (2026-10-31)": drop the date suffix before matching words.
    let words = match want.rfind(" (") {
        Some(i) if want.ends_with(')') => &want[..i],
        _ => want,
    };
    all(Some(words.to_owned()))?.into_iter().next().ok_or_else(|| {
        ErrorData::resource_not_found(
            format!(
                "no meeting matches {want:?}; use \"latest\", words from a title, or an id from list_meetings"
            ),
            None,
        )
    })
}

/// One line describing a meeting for a prompt.
fn headline(m: &McpMeetingSummary) -> String {
    format!(
        "\"{}\" on {} (id {}, {}, participants: {})",
        m.title
            .as_deref()
            .unwrap_or(mt_core::store::markdown::UNTITLED),
        to_local_string(m.started_at),
        m.id,
        mt_core::store::markdown::format_duration(m.duration_ms),
        if m.participants.is_empty() {
            "none recorded".to_owned()
        } else {
            m.participants.join(", ")
        }
    )
}

/// The task text plus the meeting's transcript as an embedded resource (cut at [`EMBED_MAX_CHARS`]).
fn with_transcript(
    c: &Catalog,
    m: &McpMeetingSummary,
    task: String,
) -> Result<Vec<PromptMessage>, ErrorData> {
    let loaded = c.load(m.id.as_str())?;
    let selection = select_lines(&loaded, None, None, None, EMBED_MAX_CHARS);
    let md = render_selection_markdown(&loaded, &selection, None, None, None);
    let mut task = task;
    if let Some(next) = selection.next_from_ms {
        task.push_str(&format!(
            "\n\nThe attached transcript is cut for length. Read the rest with get_meeting (id {}, from_ms {next}) before answering.",
            m.id
        ));
    }
    if m.ended_at.is_none() {
        task.push_str(
            "\n\nThis meeting has no end time: it may still be in progress, so the transcript can be incomplete.",
        );
    }
    Ok(vec![
        PromptMessage::new_text(Role::User, task),
        PromptMessage::new_resource(
            Role::User,
            transcript_uri(&m.id),
            Some(MARKDOWN_MIME.to_owned()),
            Some(md),
            None,
            None,
            None,
        ),
    ])
}

const GROUNDING: &str = "Work only from the transcript: quote or cite the [mm:ss] time for every item so I can check it, \
say \"not stated\" where an owner or a date was not said, and do not invent anything. The transcript is automatic \
speech recognition, so flag names or numbers that look misheard. Lines by \"Me\" are mine.";

/// Monday and the following Monday (local dates) of the week containing `day`.
pub(crate) fn week_bounds(day: NaiveDate) -> (NaiveDate, NaiveDate) {
    let monday = day - Duration::days(i64::from(day.weekday().num_days_from_monday()));
    (monday, monday + Duration::days(7))
}

fn local_date(t: DateTime<Utc>) -> NaiveDate {
    t.with_timezone(&Local).date_naive()
}

/// Builds the messages of prompt `name`.
pub(crate) fn build(
    c: &Catalog,
    name: &str,
    args: &JsonObject,
) -> Result<GetPromptResult, ErrorData> {
    let (description, messages) = match name {
        ACTION_ITEMS => {
            let m = resolve_meeting(c, arg(args, "meeting"))?;
            let task = format!(
                "List the action items from the meeting {}.\n\nFor each one give: what is to be done, who owns it, the deadline, and the [mm:ss] where it was said. Put my own commitments first. Then list decisions that were made, and questions that were left open. {GROUNDING}\n\nIf a slide or document matters for an item, look at it with get_frame.",
                headline(&m)
            );
            (
                format!("Action items from {}", headline(&m)),
                with_transcript(c, &m, task)?,
            )
        }
        FOLLOW_UP_MESSAGE => {
            let m = resolve_meeting(c, arg(args, "meeting"))?;
            let audience = arg(args, "audience").unwrap_or("the attendees");
            let task = format!(
                "Draft a follow-up message for {audience} after the meeting {}.\n\nKeep it short and plain: one line on what the meeting was for, then decisions, then action items with owner and date, then open questions. Write it so I can send it as is, and after the draft list anything you were unsure about. {GROUNDING}",
                headline(&m)
            );
            (
                format!("Follow-up message for {}", headline(&m)),
                with_transcript(c, &m, task)?,
            )
        }
        PREPARE_FOR_MEETING => {
            let person = arg(args, "person")
                .ok_or_else(|| bad_param("person is required: a name or part of one"))?;
            let meetings: Vec<McpMeetingSummary> = c
                .list(&ListFilter {
                    limit: usize::MAX,
                    ..Default::default()
                })?
                .into_iter()
                .filter(|m| m.participants.iter().any(|n| name_matches(n, person)))
                .collect();
            let mut task =
                format!("I am about to meet {person}. Brief me from my recorded meetings.\n\n");
            if let Some(topic) = arg(args, "topic") {
                task.push_str(&format!("The meeting is about: {topic}.\n\n"));
            }
            if meetings.is_empty() {
                task.push_str(&format!(
                    "No recorded meeting lists a participant matching \"{person}\". Check the spelling with list_speakers, and search_transcripts for the name in case they were only mentioned.\n"
                ));
            } else {
                task.push_str(&format!(
                    "We were in {} recorded meeting(s) together. The most recent:\n",
                    meetings.len()
                ));
                for m in meetings.iter().take(5) {
                    task.push_str(&format!("- {}\n", headline(m)));
                }
                task.push_str(&format!(
                    "\nRead the latest one or two with get_meeting, and use find_mentions (speaker \"{person}\", then speaker \"me\") on those meetings to collect what each of us said we would do.\n"
                ));
            }
            task.push_str(
                "\nThen tell me: what we last discussed, what I promised and whether later meetings show it done, what they promised, and what is still open. Give the meeting and [mm:ss] for each point. Do not invent anything; say when the record is thin.",
            );
            (
                format!("Preparation for a meeting with {person}"),
                vec![PromptMessage::new_text(Role::User, task)],
            )
        }
        WEEKLY_REVIEW => {
            let day = match arg(args, "week_of") {
                Some(s) => NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| {
                    bad_param(format!("week_of: {s:?} is not a date; use YYYY-MM-DD"))
                })?,
                None => local_date(Utc::now()),
            };
            let (monday, next_monday) = week_bounds(day);
            let sunday = next_monday - Duration::days(1);
            let from = crate::tools::parse_bound("from", &monday.to_string(), false)?;
            let to = crate::tools::parse_bound("to", &sunday.to_string(), true)?;
            let meetings = c.list(&ListFilter {
                from: Some(from),
                to: Some(to),
                query: None,
                limit: usize::MAX,
                group: None,
            })?;
            let mut task = format!(
                "Review my meetings of the week {monday} to {sunday} ({} recorded).\n\n",
                meetings.len()
            );
            for m in meetings.iter().rev() {
                task.push_str(&format!("- {}\n", headline(m)));
            }
            task.push_str(&format!(
                "\nUse find_mentions with from \"{monday}\" and to \"{sunday}\" (first speaker \"me\" for my own commitments, then without a speaker) and read the meetings that matter with get_meeting (format \"outline\" first for long ones).\n\nThen give me: decisions made, what I committed to with deadlines, what others owe me, and open questions, grouped by meeting with [mm:ss] for each point. End with the three things I should do first. Do not invent anything."
            ));
            (
                format!("Review of the week {monday} to {sunday}"),
                vec![PromptMessage::new_text(Role::User, task)],
            )
        }
        DECISIONS_ABOUT => {
            let topic = arg(args, "topic").ok_or_else(|| bad_param("topic is required"))?;
            let since = arg(args, "since");
            if let Some(s) = since {
                crate::tools::parse_bound("since", s, false)?;
            }
            let range = since.map_or_else(String::new, |s| format!(" (from \"{s}\")"));
            let task = format!(
                "Trace what was said and decided about \"{topic}\" in my recorded meetings.\n\nSearch with search_transcripts{range} using the topic's key words and likely variants, with context_lines 2, and page through all hits. Open the important moments with get_transcript_context. Then tell the story in time order: per meeting, what was proposed, what was decided and by whom, and what changed later. Finish with the current state and what is still undecided. Give the meeting and [mm:ss] for each point, and do not invent anything; say so if the topic never came up."
            );
            (
                format!("What was decided about {topic}"),
                vec![PromptMessage::new_text(Role::User, task)],
            )
        }
        other => {
            return Err(ErrorData::invalid_params(
                format!(
                    "unknown prompt {other:?}; available: {ACTION_ITEMS}, {FOLLOW_UP_MESSAGE}, {PREPARE_FOR_MEETING}, {WEEKLY_REVIEW}, {DECISIONS_ABOUT}"
                ),
                None,
            ));
        }
    };
    Ok(GetPromptResult::new(messages).with_description(description))
}

/// Completion values for a prompt argument: meeting titles for `meeting`, names for `person`.
pub(crate) fn complete(c: &Catalog, prompt: &str, argument: &str, value: &str) -> Vec<String> {
    let value = value.trim();
    let meetings = || {
        c.list(&ListFilter {
            limit: usize::MAX,
            ..Default::default()
        })
        .unwrap_or_default()
    };
    match (prompt, argument) {
        (ACTION_ITEMS | FOLLOW_UP_MESSAGE, "meeting") => {
            let mut out = Vec::new();
            if "latest".starts_with(&value.to_lowercase()) {
                out.push("latest".to_owned());
            }
            for m in meetings() {
                let label = format!(
                    "{} ({})",
                    m.title
                        .as_deref()
                        .unwrap_or(mt_core::store::markdown::UNTITLED),
                    local_date(m.started_at)
                );
                if (value.is_empty() || name_matches(&label, value)) && !out.contains(&label) {
                    out.push(label);
                }
                if out.len() >= MAX_COMPLETIONS {
                    break;
                }
            }
            out
        }
        (PREPARE_FOR_MEETING, "person") => {
            let mut counts: Vec<(String, u32)> = Vec::new();
            for m in meetings() {
                for name in m.participants {
                    if name == "Me" || name.starts_with("Speaker ") {
                        continue;
                    }
                    if !value.is_empty() && !name_matches(&name, value) {
                        continue;
                    }
                    match counts.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, k)) => *k += 1,
                        None => counts.push((name, 1)),
                    }
                }
            }
            counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            counts
                .into_iter()
                .take(MAX_COMPLETIONS)
                .map(|(n, _)| n)
                .collect()
        }
        _ => Vec::new(),
    }
}

impl MeetingsServer {
    /// `prompts/list`.
    pub fn list_prompts_impl(&self) -> ListPromptsResult {
        ListPromptsResult::with_all_items(prompts())
            .with_ttl_ms(3_600_000)
            .with_cache_scope(CacheScope::Public)
    }

    /// `prompts/get`.
    pub async fn get_prompt_impl(
        &self,
        name: String,
        args: JsonObject,
    ) -> Result<GetPromptResult, ErrorData> {
        self.blocking(move |c| build(c, &name, &args)).await
    }

    /// `completion/complete` for prompt arguments (nothing for resource templates).
    pub async fn complete_impl(
        &self,
        request: CompleteRequestParams,
    ) -> Result<CompleteResult, ErrorData> {
        let Reference::Prompt(prompt) = request.r#ref else {
            return Ok(CompleteResult::default());
        };
        let (argument, value) = (request.argument.name, request.argument.value);
        let values = self
            .blocking(move |c| Ok(complete(c, &prompt.name, &argument, &value)))
            .await?;
        let mut info = CompletionInfo::default();
        info.total = u32::try_from(values.len()).ok();
        info.has_more = Some(false);
        info.values = values;
        Ok(CompleteResult::new(info))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::tests::{add_folder_meeting, fixture};
    use mt_core::fixture_builder::FIXTURE_ID;
    use rmcp::model::{ContentBlock, ResourceContents};

    fn args(pairs: &[(&str, &str)]) -> JsonObject {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), serde_json::Value::String((*v).to_owned())))
            .collect()
    }

    fn text(m: &PromptMessage) -> String {
        match &m.content {
            ContentBlock::Text(t) => t.text.clone(),
            other => panic!("not text: {other:?}"),
        }
    }

    #[test]
    fn every_prompt_has_a_title_a_description_and_described_arguments() {
        let all = prompts();
        assert_eq!(all.len(), 5);
        for p in &all {
            assert!(p.title.is_some() && p.description.is_some(), "{}", p.name);
            for a in p.arguments.as_deref().unwrap_or_default() {
                assert!(
                    a.description.is_some() && a.required.is_some(),
                    "{}.{}",
                    p.name,
                    a.name
                );
            }
        }
    }

    #[test]
    fn weeks_run_monday_to_monday() {
        let d = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("date");
        assert_eq!(
            week_bounds(d("2026-12-03")),
            (d("2026-11-30"), d("2026-12-07"))
        );
        assert_eq!(
            week_bounds(d("2026-11-30")),
            (d("2026-11-30"), d("2026-12-07"))
        );
        assert_eq!(
            week_bounds(d("2026-12-06")),
            (d("2026-11-30"), d("2026-12-07"))
        );
    }

    #[tokio::test]
    async fn action_items_embeds_the_latest_transcript() {
        let (_d, _root, server) = fixture();
        let r = server
            .get_prompt_impl(ACTION_ITEMS.to_owned(), JsonObject::new())
            .await
            .expect("prompt");
        assert_eq!(r.messages.len(), 2);
        let task = text(&r.messages[0]);
        assert!(
            task.contains("Q4 planning sync") && task.contains(FIXTURE_ID),
            "{task}"
        );
        assert!(task.contains("do not invent anything"), "{task}");
        match &r.messages[1].content {
            ContentBlock::Resource(e) => match &e.resource {
                ResourceContents::TextResourceContents { uri, text, .. } => {
                    assert_eq!(uri, &format!("meeting://{FIXTURE_ID}/transcript.md"));
                    assert!(text.contains("They promised comments by Friday."));
                }
                other => panic!("not text: {other:?}"),
            },
            other => panic!("not a resource: {other:?}"),
        }
    }

    #[tokio::test]
    async fn meetings_resolve_by_id_title_words_and_completion_label() {
        let (_d, root, server) = fixture();
        add_folder_meeting(
            &root,
            "2026-11-02T09-00-00Z-aaaaaa",
            "Engine review",
            "2026-11-02T09:00:00Z",
        );
        for want in [FIXTURE_ID, "q4 planning", "Q4 planning sync (2026-10-31)"] {
            let r = server
                .get_prompt_impl(
                    FOLLOW_UP_MESSAGE.to_owned(),
                    args(&[("meeting", want), ("audience", "my manager")]),
                )
                .await
                .unwrap_or_else(|e| panic!("{want}: {e:?}"));
            let task = text(&r.messages[0]);
            assert!(
                task.contains(FIXTURE_ID) && task.contains("for my manager"),
                "{task}"
            );
        }
        let latest = server
            .get_prompt_impl(ACTION_ITEMS.to_owned(), args(&[("meeting", "latest")]))
            .await
            .expect("latest");
        let task = text(&latest.messages[0]);
        assert!(task.contains("Engine review"), "{task}");
        assert!(task.contains("may still be in progress"), "{task}");
        let e = server
            .get_prompt_impl(
                ACTION_ITEMS.to_owned(),
                args(&[("meeting", "zebra crossing")]),
            )
            .await
            .expect_err("no match");
        assert!(e.message.contains("no meeting matches"), "{}", e.message);
    }

    #[tokio::test]
    async fn the_other_prompts_state_the_task_and_validate_arguments() {
        let (_d, _root, server) = fixture();
        let prep = server
            .get_prompt_impl(
                PREPARE_FOR_MEETING.to_owned(),
                args(&[("person", "priya"), ("topic", "pricing")]),
            )
            .await
            .expect("prep");
        let task = text(&prep.messages[0]);
        assert!(
            task.contains("1 recorded meeting(s)") && task.contains("pricing"),
            "{task}"
        );
        let nobody = server
            .get_prompt_impl(
                PREPARE_FOR_MEETING.to_owned(),
                args(&[("person", "zebedee")]),
            )
            .await
            .expect("nobody");
        assert!(text(&nobody.messages[0]).contains("No recorded meeting lists"));
        assert!(
            server
                .get_prompt_impl(PREPARE_FOR_MEETING.to_owned(), JsonObject::new())
                .await
                .is_err()
        );

        let week = server
            .get_prompt_impl(WEEKLY_REVIEW.to_owned(), args(&[("week_of", "2026-10-31")]))
            .await
            .expect("week");
        let task = text(&week.messages[0]);
        assert!(task.contains("2026-10-26 to 2026-11-01"), "{task}");
        assert!(
            server
                .get_prompt_impl(WEEKLY_REVIEW.to_owned(), args(&[("week_of", "next week")]))
                .await
                .is_err()
        );

        let topic = server
            .get_prompt_impl(
                DECISIONS_ABOUT.to_owned(),
                args(&[("topic", "vendor contract"), ("since", "2026-10-01")]),
            )
            .await
            .expect("topic");
        assert!(text(&topic.messages[0]).contains("\"vendor contract\""));
        assert!(
            server
                .get_prompt_impl("summarise".to_owned(), JsonObject::new())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn completion_offers_titles_and_people() {
        let (_d, root, server) = fixture();
        add_folder_meeting(
            &root,
            "2026-11-02T09-00-00Z-aaaaaa",
            "Engine review",
            "2026-11-02T09:00:00Z",
        );
        let run = |prompt: &'static str, argument: &'static str, value: &'static str| {
            let server = &server;
            async move {
                server
                    .blocking(move |c| Ok(complete(c, prompt, argument, value)))
                    .await
                    .expect("complete")
            }
        };
        let all = run(ACTION_ITEMS, "meeting", "").await;
        assert_eq!(all[0], "latest");
        assert_eq!(all.len(), 3);
        assert!(all[1].starts_with("Engine review ("), "{all:?}");
        assert_eq!(run(ACTION_ITEMS, "meeting", "q4").await.len(), 1);
        assert_eq!(run(ACTION_ITEMS, "meeting", "late").await, ["latest"]);
        let people = run(PREPARE_FOR_MEETING, "person", "").await;
        assert!(
            people.contains(&"Priya Natarajan".to_owned()) && !people.contains(&"Me".to_owned()),
            "{people:?}"
        );
        assert_eq!(
            run(PREPARE_FOR_MEETING, "person", "tom").await,
            ["Tom Reilly"]
        );
        assert!(run(WEEKLY_REVIEW, "week_of", "").await.is_empty());
    }
}
