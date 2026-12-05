//! Transcript editing, vocabulary, people, marks, auto-export and the meeting-ended hook: the state and the steps
//! shared by the commands and the processing runner. No Tauri types, so it runs in the Linux tests.
//!
//! Files: `automation.json`, `vocabulary.json` and `people.json` in the support dir, `state/corrections.json` for
//! the counts behind vocabulary suggestions. One mutex serialises their read-modify-write cycles.

use std::sync::{Arc, OnceLock};

use camino::Utf8PathBuf;
use mt_core::autoexport::{
    COMMAND_TIMEOUT, ExportState, Exported, HookOutcome, HookPayload, export_meeting_local,
    post_webhook, run_hook_command,
};
use mt_core::automation::Automation;
use mt_core::ids::MeetingId;
use mt_core::index::Index;
use mt_core::ipc_ext::{
    AutomationProblemEvent, EVENT_AUTOMATION_PROBLEM, EVENT_PEOPLE_CHANGED,
    EVENT_VOCABULARY_CHANGED, HookTestResult, VocabularyApplied, VocabularyView,
};
use mt_core::paths::AppPaths;
use mt_core::people::People;
use mt_core::store::layout::{AUTOMATION_JSON, CORRECTIONS_JSON, PEOPLE_JSON, VOCABULARY_JSON};
use mt_core::store::{LoadedMeeting, MeetingStore};
use mt_core::vocabulary::{
    Corrections, Corrector, Dictionary, Term, Vocabulary, load_system_dictionary,
};
use parking_lot::{Mutex, RwLock};

use crate::events::{self, EventSink};

struct VocabState {
    vocabulary: Vocabulary,
    corrector: Arc<Corrector>,
}

/// See the module docs.
pub struct Extras {
    paths: Arc<RwLock<AppPaths>>,
    index: Arc<Mutex<Index>>,
    events: Arc<dyn EventSink>,
    automation: RwLock<Automation>,
    vocab: RwLock<VocabState>,
    dictionary: OnceLock<Option<Dictionary>>,
    /// Held across every read-modify-write of the files above.
    files: Mutex<()>,
}

impl Extras {
    /// Loads the files (missing ones are defaults).
    pub fn new(
        paths: Arc<RwLock<AppPaths>>,
        index: Arc<Mutex<Index>>,
        events: Arc<dyn EventSink>,
    ) -> Arc<Self> {
        let support = paths.read().support_dir.clone();
        let automation = Automation::load(&support.join(AUTOMATION_JSON));
        let vocabulary = Vocabulary::load(&support.join(VOCABULARY_JSON)).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "vocabulary unreadable; starting empty");
            Vocabulary::default()
        });
        let this = Arc::new(Self {
            paths,
            index,
            events,
            automation: RwLock::new(automation),
            vocab: RwLock::new(VocabState {
                corrector: Arc::new(Corrector::new(&vocabulary, None)),
                vocabulary,
            }),
            dictionary: OnceLock::new(),
            files: Mutex::new(()),
        });
        this.rebuild_corrector();
        this
    }

    fn support(&self, name: &str) -> Utf8PathBuf {
        self.paths.read().support_dir.join(name)
    }

    fn corrections_path(&self) -> Utf8PathBuf {
        self.paths.read().state_dir.join(CORRECTIONS_JSON)
    }

    fn store(&self) -> MeetingStore {
        MeetingStore::new(self.paths.read().clone())
    }

    fn dictionary(&self) -> Option<Dictionary> {
        self.dictionary.get_or_init(load_system_dictionary).clone()
    }

    fn rebuild_corrector(&self) {
        let dictionary = self.dictionary();
        let mut v = self.vocab.write();
        v.corrector = Arc::new(Corrector::new(&v.vocabulary, dictionary));
    }

    // ───────────────────────── automation ─────────────────────────

    /// The automation settings.
    pub fn automation(&self) -> Automation {
        self.automation.read().clone()
    }

    /// Applies a partial object and saves; returns the settings and the changed field names.
    pub fn set_automation(
        &self,
        patch: serde_json::Value,
    ) -> crate::Result<(Automation, Vec<&'static str>)> {
        let _files = self.files.lock();
        let mut next = self.automation.read().clone();
        let changed = next.merge_partial(patch)?;
        if !changed.is_empty() {
            next.save(&self.support(AUTOMATION_JSON))?;
            *self.automation.write() = next.clone();
        }
        Ok((next, changed))
    }

    // ───────────────────────── vocabulary ─────────────────────────

    /// The current correction pass.
    pub fn corrector(&self) -> Arc<Corrector> {
        self.vocab.read().corrector.clone()
    }

    /// Terms, suggestions and whether near-miss matching is available.
    pub fn vocabulary_view(&self) -> VocabularyView {
        let vocabulary = self.vocab.read().vocabulary.clone();
        let suggestions = Corrections::load(&self.corrections_path())
            .map(|c| c.suggestions(&vocabulary))
            .unwrap_or_default();
        VocabularyView {
            terms: vocabulary.terms,
            suggestions,
            near_miss: self.dictionary().is_some(),
        }
    }

    fn vocabulary_changed(&self) -> VocabularyView {
        let view = self.vocabulary_view();
        events::emit_ext(self.events.as_ref(), EVENT_VOCABULARY_CHANGED, &view);
        view
    }

    /// Replaces the term list.
    pub fn set_terms(&self, terms: Vec<Term>) -> crate::Result<VocabularyView> {
        {
            let _files = self.files.lock();
            let vocabulary = Vocabulary {
                schema_version: 1,
                terms,
            }
            .normalised();
            vocabulary.save(&self.support(VOCABULARY_JSON))?;
            self.vocab.write().vocabulary = vocabulary;
        }
        self.rebuild_corrector();
        Ok(self.vocabulary_changed())
    }

    /// The user declined the offer to always correct `from` to `term`.
    pub fn dismiss_suggestion(&self, from: &str, term: &str) -> crate::Result<VocabularyView> {
        {
            let _files = self.files.lock();
            let path = self.corrections_path();
            let mut c = Corrections::load(&path)?;
            c.dismiss(from, term);
            c.save(&path)?;
        }
        Ok(self.vocabulary_changed())
    }

    /// Counts a hand-made text correction; tells the UI when it just became a suggestion.
    pub fn record_correction(&self, before: &str, after: &str) {
        let fresh = {
            let _files = self.files.lock();
            let path = self.corrections_path();
            let mut c = match Corrections::load(&path) {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(error = %e, "corrections unreadable; not counting");
                    return;
                }
            };
            let fresh = c.record(before, after, &self.vocab.read().vocabulary);
            if let Err(e) = c.save(&path) {
                tracing::warn!(error = %e, "corrections not saved");
            }
            fresh
        };
        if !fresh.is_empty() {
            self.vocabulary_changed();
        }
    }

    /// Runs the vocabulary pass over one meeting and refreshes its index rows. Returns the lines changed.
    pub fn apply_vocabulary(&self, id: &MeetingId) -> crate::Result<usize> {
        let corrector = self.corrector();
        let (loaded, changed) = self
            .store()
            .apply_text_corrections(id, &|t| corrector.correct(t))?;
        if changed > 0 {
            self.reindex(&loaded)?;
        }
        Ok(changed)
    }

    /// Runs the vocabulary pass over every meeting in the index except `skip` (the live or processing ones).
    pub fn apply_vocabulary_to_all(&self, skip: &[MeetingId]) -> crate::Result<VocabularyApplied> {
        let ids = self.index.lock().all_ids()?;
        let mut out = VocabularyApplied {
            meetings: 0,
            lines: 0,
        };
        for (id, _) in ids {
            if skip.contains(&id) {
                continue;
            }
            match self.apply_vocabulary(&id) {
                Ok(0) => {}
                Ok(n) => {
                    out.meetings += 1;
                    out.lines += u32::try_from(n).unwrap_or(u32::MAX);
                    self.after_edit(&id);
                }
                Err(e) => tracing::warn!(meeting = %id, error = %e, "vocabulary pass failed"),
            }
        }
        Ok(out)
    }

    /// Rewrites the index rows of a meeting after its transcript or speakers changed.
    pub fn reindex(&self, loaded: &LoadedMeeting) -> crate::Result<()> {
        let mut idx = self.index.lock();
        idx.replace_segments(&loaded.id, &loaded.lines, &loaded.speakers)?;
        idx.upsert_meeting(&loaded.meeting, &loaded.dir, false)?;
        Ok(())
    }

    // ───────────────────────── people ─────────────────────────

    /// `people.json`, brought up to date with the names in the index. New people's names also become vocabulary
    /// terms.
    pub fn people(&self) -> crate::Result<People> {
        let (people, added) = {
            let _files = self.files.lock();
            let path = self.support(PEOPLE_JSON);
            let mut people = People::load(&path)?;
            let names = mt_core::people::observed_names(&self.index.lock())?;
            let added = people.sync(names.iter().map(String::as_str));
            if added {
                people.save(&path)?;
            }
            (people, added)
        };
        if added {
            self.sync_people_terms(&people);
            events::emit_ext(self.events.as_ref(), EVENT_PEOPLE_CHANGED, &());
        }
        Ok(people)
    }

    /// Loads, changes and saves `people.json`.
    pub fn edit_people<T>(
        &self,
        f: impl FnOnce(&mut People) -> mt_core::Result<T>,
    ) -> crate::Result<T> {
        let (out, people) = {
            let _files = self.files.lock();
            let path = self.support(PEOPLE_JSON);
            let mut people = People::load(&path)?;
            let out = f(&mut people)?;
            people.save(&path)?;
            (out, people)
        };
        self.sync_people_terms(&people);
        events::emit_ext(self.events.as_ref(), EVENT_PEOPLE_CHANGED, &());
        Ok(out)
    }

    fn sync_people_terms(&self, people: &People) {
        let changed = {
            let _files = self.files.lock();
            let mut v = self.vocab.write();
            let names = people
                .people
                .iter()
                .filter(|p| !p.hidden)
                .map(|p| p.name.as_str());
            let changed = v.vocabulary.sync_people(names);
            if changed && let Err(e) = v.vocabulary.save(&self.support(VOCABULARY_JSON)) {
                tracing::warn!(error = %e, "vocabulary not saved after a people change");
            }
            changed
        };
        if changed {
            self.rebuild_corrector();
            self.vocabulary_changed();
        }
    }

    // ───────────────────────── export and hook ─────────────────────────

    fn problem(&self, id: &MeetingId, step: &str, message: String) {
        tracing::warn!(meeting = %id, step, %message, "automation step failed");
        events::emit_ext(
            self.events.as_ref(),
            EVENT_AUTOMATION_PROBLEM,
            &AutomationProblemEvent {
                meeting_id: id.clone(),
                step: step.to_owned(),
                message,
            },
        );
    }

    /// Exports one meeting now with the current settings (auto-export need not be on, a folder must be set).
    pub fn export(&self, id: &MeetingId) -> crate::Result<Exported> {
        let a = self.automation();
        let cfg = Automation {
            auto_export_enabled: true,
            ..a
        }
        .export_config()
        .ok_or_else(|| crate::Error::Internal("choose an export folder first".into()))?;
        let loaded = self.store().open(id)?;
        Ok(export_meeting_local(&loaded, &cfg)?)
    }

    /// After an edit to a finished meeting: write its export again when auto-export is on and it was exported
    /// before. Never fails the edit.
    pub fn after_edit(&self, id: &MeetingId) {
        let Some(cfg) = self.automation().export_config() else {
            return;
        };
        let loaded = match self.store().open(id) {
            Ok(l) => l,
            Err(e) => return self.problem(id, "export", e.to_string()),
        };
        if ExportState::load(&loaded.dir).exported_at.is_none() {
            return;
        }
        if let Err(e) = export_meeting_local(&loaded, &cfg) {
            self.problem(id, "export", e.to_string());
        }
    }

    fn run_hooks(
        &self,
        a: &Automation,
        payload: &HookPayload,
    ) -> (Option<HookOutcome>, Option<HookOutcome>) {
        let command = (!a.meeting_ended_command.is_empty())
            .then(|| run_hook_command(&a.meeting_ended_command, payload, COMMAND_TIMEOUT));
        let webhook = (!a.meeting_ended_webhook.is_empty())
            .then(|| post_webhook(&a.meeting_ended_webhook, payload));
        (command, webhook)
    }

    /// A meeting finished processing: pick up new people, export it, and fire the hook the first time. Blocks for
    /// as long as the hook runs (the runner calls it on its own thread). Never returns an error: failures are
    /// logged and sent as `automation://problem`.
    pub fn after_ready(&self, id: &MeetingId) {
        if let Err(e) = self.people() {
            tracing::warn!(error = %e, "people not refreshed");
        }
        let a = self.automation();
        let loaded = match self.store().open(id) {
            Ok(l) => l,
            Err(e) => return self.problem(id, "export", e.to_string()),
        };
        let exported = match a.export_config() {
            Some(cfg) => export_meeting_local(&loaded, &cfg).unwrap_or_else(|e| {
                self.problem(id, "export", e.to_string());
                Exported::default()
            }),
            None => Exported::default(),
        };
        let mut state = ExportState::load(&loaded.dir);
        if !a.has_hook() || state.hook_fired_at.is_some() {
            return;
        }
        // Marked before running: a hook that crashes the app must not fire again at the next launch.
        state.hook_fired_at = Some(chrono::Utc::now());
        if let Err(e) = state.save(&loaded.dir) {
            tracing::warn!(error = %e, "hook state not saved");
        }
        let payload = HookPayload::new(&loaded, &exported);
        let (command, webhook) = self.run_hooks(&a, &payload);
        for (step, outcome) in [("command", command), ("webhook", webhook)] {
            match outcome {
                Some(o) if !o.ok => {
                    let tail = o.output.lines().last().unwrap_or("").to_owned();
                    self.problem(id, step, format!("{} {tail}", o.detail).trim().to_owned());
                }
                Some(o) => tracing::info!(meeting = %id, step, detail = %o.detail, "hook ran"),
                None => {}
            }
        }
    }

    /// The Settings "Run now" button: runs the configured hook steps on the newest meeting and reports what
    /// happened. Does not mark the meeting as hooked.
    pub fn test_hook(&self) -> crate::Result<HookTestResult> {
        let a = self.automation();
        let newest = self
            .index
            .lock()
            .all_ids()?
            .into_iter()
            .max_by_key(|(_, at)| *at)
            .map(|(id, _)| id)
            .ok_or_else(|| crate::Error::Internal("there is no meeting to test with yet".into()))?;
        let loaded = self.store().open(&newest)?;
        let state = ExportState::load(&loaded.dir);
        let payload = HookPayload::new(
            &loaded,
            &Exported {
                markdown: state.markdown,
                json: state.json,
            },
        );
        let (command, webhook) = self.run_hooks(&a, &payload);
        Ok(HookTestResult {
            meeting_id: newest,
            command,
            webhook,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::CollectingSink;
    use mt_core::fixture_builder::build_fixture_root;
    use mt_core::store::edits::EditBy;

    fn fixture() -> (
        tempfile::TempDir,
        Arc<Extras>,
        MeetingId,
        Arc<CollectingSink>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = camino::Utf8Path::from_path(tmp.path()).unwrap().to_owned();
        let id = build_fixture_root(&root).unwrap();
        let paths = AppPaths::for_root(&root);
        let index = Arc::new(Mutex::new(Index::open_rw(&paths.db_path).unwrap()));
        let sink = Arc::new(CollectingSink::default());
        let extras = Extras::new(Arc::new(RwLock::new(paths)), index, sink.clone());
        (tmp, extras, id, sink)
    }

    fn events_named(sink: &CollectingSink, name: &str) -> Vec<serde_json::Value> {
        sink.events
            .lock()
            .iter()
            .filter(|(_, e, _)| *e == name)
            .map(|(_, _, v)| v.clone())
            .collect()
    }

    #[test]
    fn people_feed_the_vocabulary_and_the_pass_updates_the_index() {
        let (_tmp, extras, id, sink) = fixture();
        let people = extras.people().unwrap();
        assert!(people.find_by_name("Priya Natarajan").is_some());
        let view = extras.vocabulary_view();
        assert!(view.terms.iter().any(|t| t.term == "Priya Natarajan"));
        assert_eq!(events_named(&sink, EVENT_PEOPLE_CHANGED).len(), 1);
        // A second look adds nobody and announces nothing.
        extras.people().unwrap();
        assert_eq!(events_named(&sink, EVENT_PEOPLE_CHANGED).len(), 1);

        let word = "launch";
        let mut terms = view.terms;
        terms.push(Term::new("Zorblax", &[word]));
        extras.set_terms(terms).unwrap();
        let changed = extras.apply_vocabulary(&id).unwrap();
        assert!(changed > 0);
        let hits = extras
            .index
            .lock()
            .search(
                "Zorblax",
                mt_core::ipc::SidebarScope::All,
                10,
                chrono::Utc::now(),
                0,
            )
            .unwrap();
        assert!(hits.hits > 0, "the index sees the corrected text");
        assert_eq!(extras.apply_vocabulary(&id).unwrap(), 0, "idempotent");
        let all = extras
            .apply_vocabulary_to_all(std::slice::from_ref(&id))
            .unwrap();
        assert_eq!((all.meetings, all.lines), (0, 0));
    }

    #[test]
    fn repeated_hand_corrections_are_announced() {
        let (_tmp, extras, _id, sink) = fixture();
        extras.record_correction("ask surud", "ask Suhrud");
        assert!(events_named(&sink, EVENT_VOCABULARY_CHANGED).is_empty());
        extras.record_correction("surud said", "Suhrud said");
        let ev = events_named(&sink, EVENT_VOCABULARY_CHANGED);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0]["suggestions"][0]["term"], "Suhrud");
        let view = extras.dismiss_suggestion("surud", "Suhrud").unwrap();
        assert!(view.suggestions.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn ready_exports_and_fires_the_hook_once() {
        let (tmp, extras, id, sink) = fixture();
        let root = camino::Utf8Path::from_path(tmp.path()).unwrap();
        let vault = root.join("vault");
        let marker = root.join("hook.log");
        extras
            .set_automation(serde_json::json!({
                "auto_export_enabled": true,
                "auto_export_dir": vault.as_str(),
                "auto_export_format": "both",
                "meeting_ended_command": format!("echo \"$MT_EXPORT_MD\" >> '{marker}'"),
            }))
            .unwrap();
        extras.after_ready(&id);
        let md = vault.join("2026-10-31 Q4 planning sync.md");
        assert!(md.is_file() && md.with_extension("json").is_file());
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap().trim(),
            md.as_str()
        );
        assert!(events_named(&sink, EVENT_AUTOMATION_PROBLEM).is_empty());

        // An edit re-exports in place; a second "ready" (re-run diarization) does not fire the hook again.
        let store = extras.store();
        let seg = store.open(&id).unwrap().lines[0].id.clone();
        store
            .edit_segment_text(&id, &seg, "Edited by hand", EditBy::User)
            .unwrap();
        extras.after_edit(&id);
        assert!(
            std::fs::read_to_string(&md)
                .unwrap()
                .contains("Edited by hand")
        );
        extras.after_ready(&id);
        assert_eq!(std::fs::read_to_string(&marker).unwrap().lines().count(), 1);

        let test = extras.test_hook().unwrap();
        assert!(test.command.unwrap().ok);
        assert!(test.webhook.is_none());
        assert_eq!(std::fs::read_to_string(&marker).unwrap().lines().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_hook_is_reported_not_raised() {
        let (_tmp, extras, id, sink) = fixture();
        extras
            .set_automation(serde_json::json!({"meeting_ended_command": "echo nope >&2; exit 7"}))
            .unwrap();
        extras.after_ready(&id);
        let ev = events_named(&sink, EVENT_AUTOMATION_PROBLEM);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0]["step"], "command");
        assert_eq!(ev[0]["message"], "exit 7 nope");
        assert!(extras.export(&id).is_err(), "no folder chosen");
    }
}
