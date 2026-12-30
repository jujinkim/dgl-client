//! Unsent first messages of new chats. They live in memory. Only when this device's user turns
//! it on, one sealed copy is kept in the protected store that also holds the credentials.
//! There is no plain file to fall back to, and no draft enters the settings, sync, a host or a log.
use super::*;
use dgl_core::Error;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::Instant,
};
use zeroize::Zeroizing;

/// Holds the choice, never a draft. It stays outside the settings, which other devices can share.
const FILE: &str = "vibe-drafts.json";
// Colons exclude every SSH credential ID. Trust entries have a separate host-key: prefix.
// Never probe a legacy unqualified name, even for migration or cleanup.
const REFERENCE: &str = "vibe:drafts:v1";
const VERSION: u32 = 1;
const MAX_BYTES: usize = 512 * 1024;
/// How often the drafts are compared with the sealed copy.
const LOOK: Duration = Duration::from_millis(500);
/// A pause in typing that saves, and the longest that steady typing goes unsaved.
const SETTLE: Duration = Duration::from_secs(1);
const LIMIT: Duration = Duration::from_secs(5);
/// After a failure the next attempt needs a changed draft and this much time.
const RETRY: Duration = Duration::from_secs(60);

type Result<T> = dgl_core::Result<T>;

pub(super) trait Vault: Send + Sync {
    fn read(&self) -> Result<Option<Credential>>;
    fn write(&self, value: &Credential) -> Result<()>;
    fn delete(&self) -> Result<()>;
}
struct Protected;
impl Vault for Protected {
    fn read(&self) -> Result<Option<Credential>> {
        storage::read_optional(REFERENCE)
    }
    fn write(&self, value: &Credential) -> Result<()> {
        storage::write(REFERENCE, value)
    }
    fn delete(&self) -> Result<()> {
        storage::delete(REFERENCE)
    }
}

/// For tests and the debug sample, which must never reach the real store.
#[cfg(debug_assertions)]
#[derive(Default)]
pub(super) struct Memory {
    pub(super) saved: Mutex<Option<String>>,
    pub(super) error: Mutex<Option<Error>>,
    pub(super) writes: Mutex<usize>,
}
#[cfg(debug_assertions)]
impl Memory {
    fn check(&self) -> Result<()> {
        self.error.lock().unwrap().clone().map_or(Ok(()), Err)
    }
}
#[cfg(debug_assertions)]
impl Vault for Memory {
    fn read(&self) -> Result<Option<Credential>> {
        self.check()?;
        Ok(self.saved.lock().unwrap().clone().map(sealed))
    }
    fn write(&self, value: &Credential) -> Result<()> {
        self.check()?;
        *self.writes.lock().unwrap() += 1;
        *self.saved.lock().unwrap() = Some(value.password.clone());
        Ok(())
    }
    fn delete(&self) -> Result<()> {
        self.check()?;
        *self.saved.lock().unwrap() = None;
        Ok(())
    }
}
#[cfg(debug_assertions)]
impl Vault for Arc<Memory> {
    fn read(&self) -> Result<Option<Credential>> {
        self.as_ref().read()
    }
    fn write(&self, value: &Credential) -> Result<()> {
        self.as_ref().write(value)
    }
    fn delete(&self) -> Result<()> {
        self.as_ref().delete()
    }
}

fn sealed(text: String) -> Credential {
    let mut value = Credential::default();
    value.password = text;
    value
}

enum Job {
    Read,
    Write(Credential),
    Delete,
}
/// The store can answer slowly, and quitting does not wait for a background thread. Every job
/// has a number, so one that comes late never replaces the result of a newer one.
struct Store {
    vault: Box<dyn Vault>,
    newest: Mutex<u64>,
}
impl Store {
    fn new(vault: impl Vault + 'static) -> Arc<Self> {
        Arc::new(Self {
            vault: Box::new(vault),
            newest: Mutex::new(0),
        })
    }
    fn run(&self, number: u64, job: Job) -> Result<Option<Credential>> {
        let mut newest = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        if number < *newest {
            return Err(Error::Cancelled);
        }
        *newest = number;
        match job {
            Job::Read => self.vault.read(),
            Job::Write(value) => self.vault.write(&value).map(|_| None),
            Job::Delete => self.vault.delete().map(|_| None),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Choice {
    restore: bool,
    /// The sealed copy has to go. It stays set until the store has confirmed that.
    cleanup: bool,
}

/// No `Debug`: a draft must not end up in a log or a panic message.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Draft {
    host: String,
    project: String,
    text: String,
    start: usize,
    end: usize,
    reversed: bool,
    /// The model, effort, collaboration level and Fast providers chosen for the first message.
    options: Value,
    plan: bool,
}
impl Draft {
    fn worth_keeping(&self) -> bool {
        !self.text.trim().is_empty()
            || self.plan
            || self.options["profile"]["model"].is_string()
            || self.options["profile"]["effort"].is_string()
            || self.options["orchestrate"].is_u64()
            || self.options["fast"]
                .as_object()
                .is_some_and(|agents| agents.values().any(|on| on == true))
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    version: u32,
    drafts: Vec<Draft>,
}

/// The empty text stands for no drafts and is never stored.
type Text = Zeroizing<String>;

fn encode(drafts: Vec<Draft>) -> Text {
    if drafts.is_empty() {
        return Text::default();
    }
    let saved = Saved {
        version: VERSION,
        drafts,
    };
    Text::new(serde_json::to_string(&saved).expect("drafts are plain data"))
}
fn decode(saved: Option<Credential>) -> Result<(Text, Vec<Draft>)> {
    let Some(mut saved) = saved else {
        return Ok(Default::default());
    };
    let text = Text::new(std::mem::take(&mut saved.password));
    let saved: Saved = serde_json::from_str(&text).map_err(|_| Error::Storage)?;
    if saved.version != VERSION {
        return Err(Error::Storage);
    }
    Ok((text, saved.drafts))
}

enum Step {
    Enable(Text),
    Read,
    Save(Text),
    Delete,
}
impl Step {
    fn job(&self) -> Result<Job> {
        Ok(match self {
            Self::Read => Job::Read,
            Self::Delete => Job::Delete,
            Self::Save(text) if text.is_empty() => Job::Delete,
            // Turning it on tries the store even without a draft to keep.
            Self::Enable(text) | Self::Save(text) => {
                if text.len() > MAX_BYTES {
                    return Err(Error::InvalidArgument);
                }
                Job::Write(sealed(if text.is_empty() {
                    format!(r#"{{"version":{VERSION}}}"#)
                } else {
                    text.to_string()
                }))
            }
        })
    }
}

struct Change {
    first: Instant,
    last: Instant,
    text: Text,
}

pub(crate) struct Keeper {
    path: PathBuf,
    store: Arc<Store>,
    choice: Choice,
    number: u64,
    step: Option<Step>,
    /// What the store holds. Until it has been read, nothing may replace it.
    saved: Option<Text>,
    /// Includes turning plan mode on and back off before the first read finishes.
    edited_options: HashSet<String>,
    change: Option<Change>,
    look: Option<Instant>,
    hurry: bool,
    failed: Option<(Instant, Text)>,
    cleaned: bool,
}
impl Default for Keeper {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            store: Store::new(Protected),
            choice: Choice::default(),
            number: 0,
            step: None,
            saved: None,
            edited_options: HashSet::new(),
            change: None,
            look: None,
            hurry: false,
            failed: None,
            cleaned: false,
        }
    }
}
impl Keeper {
    pub(super) fn load(settings: &Path) -> Self {
        let keeper = Self::default();
        // Tests never reach the store of this account.
        #[cfg(debug_assertions)]
        let keeper = if cfg!(test) {
            Self {
                store: Store::new(Memory::default()),
                ..keeper
            }
        } else {
            keeper
        };
        let path = settings.with_file_name(FILE);
        let choice = std::fs::read(&path)
            .ok()
            .filter(|bytes| bytes.len() <= 1024)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            choice,
            ..keeper
        }
    }
    #[cfg(debug_assertions)]
    pub(super) fn use_vault(&mut self, vault: impl Vault + 'static) {
        self.store = Store::new(vault);
    }
    pub(super) fn hurry(&mut self) {
        self.hurry = true;
    }
    pub(super) fn options_edited(&mut self, key: &str) {
        if self.choice.restore && self.saved.is_none() && key.ends_with(':') {
            self.edited_options.insert(key.to_owned());
        }
    }
    /// Turning it on counts from the click. It goes back off when the store refuses.
    fn on(&self) -> bool {
        self.choice.restore || matches!(self.step, Some(Step::Enable(_)))
    }
    fn next(&mut self) -> u64 {
        self.number += 1;
        self.number
    }
}

fn new_chat(host: &str, project: &str) -> String {
    format!("{host}:{project}:")
}

impl Panel {
    fn new_draft(&self, host: &str, project: &str, cx: &App) -> Option<&Entity<TextInput>> {
        self.drafts
            .get(&new_chat(host, project))
            .filter(|input| !input.read(cx).content.trim().is_empty())
    }
    /// Whether a first message for this project is still unsent.
    pub(super) fn has_new_draft(&self, host: &str, project: &str, cx: &App) -> bool {
        self.new_draft(host, project, cx).is_some()
    }
}

impl Desktop {
    /// The drafts of the hosts this device still knows, in a stable order.
    fn new_drafts(&self, cx: &App) -> Vec<Draft> {
        let mut drafts = Vec::new();
        let v = &self.vibe;
        // An option can be chosen before the composer has been drawn.
        let keys: HashSet<_> = v
            .drafts
            .keys()
            .chain(v.initial.keys())
            .chain(&v.plans)
            .filter(|key| key.ends_with(':'))
            .collect();
        for host in self.vibe_hosts() {
            for &key in &keys {
                let Some(project) = key
                    .strip_prefix(&host.id)
                    .and_then(|key| key.strip_prefix(':')?.strip_suffix(':'))
                    .filter(|project| !project.is_empty() && !project.contains(':'))
                else {
                    continue;
                };
                let input = v.drafts.get(key).map(|input| input.read(cx));
                let range = input.map(|i| i.selection_range()).unwrap_or_default();
                let draft = Draft {
                    host: host.id.clone(),
                    project: project.into(),
                    text: input.map(|i| i.content.to_string()).unwrap_or_default(),
                    start: range.start,
                    end: range.end,
                    reversed: input.is_some_and(|i| i.cursor_offset() < range.end),
                    options: v.initial.get(key).cloned().unwrap_or_default(),
                    plan: v.plans.contains(key),
                };
                if draft.worth_keeping() {
                    drafts.push(draft);
                }
            }
        }
        drafts.sort_by(|a, b| (&a.host, &a.project).cmp(&(&b.host, &b.project)));
        drafts
    }

    fn restore_drafts(&mut self, drafts: Vec<Draft>, cx: &mut Context<Self>) {
        let hosts = self.vibe_hosts();
        let edited = std::mem::take(&mut self.vibe.keeper.edited_options);
        for draft in drafts {
            let key = new_chat(&draft.host, &draft.project);
            // Whatever was written before the store answered is newer.
            if draft.project.is_empty()
                || draft.project.contains(':')
                || !draft.worth_keeping()
                || !hosts.iter().any(|h| h.id == draft.host)
                || edited.contains(&key)
                || self.vibe.initial.contains_key(&key)
                || self.vibe.plans.contains(&key)
                || self.vibe.drafts.get(&key).is_some_and(|input| {
                    let input = input.read(cx);
                    input.edit_revision() != 0 || !input.content.is_empty() || input.is_composing()
                })
            {
                continue;
            }
            self.draft(key.clone(), cx).update(cx, |input, cx| {
                input.set_content(&draft.text, cx);
                let text = &draft.text;
                let place = |mut i: usize| {
                    i = i.min(text.len());
                    while !text.is_char_boundary(i) {
                        i -= 1;
                    }
                    i
                };
                let (start, end) = (place(draft.start), place(draft.end));
                input.restore_selection(start.min(end)..end, draft.reversed, cx);
            });
            if draft.options.as_object().is_some_and(|o| !o.is_empty()) {
                self.vibe.initial.insert(key.clone(), draft.options);
            }
            if draft.plan {
                self.vibe.plans.insert(key);
            }
        }
    }

    fn save_draft_choice(&mut self, choice: Choice) -> bool {
        let keeper = &mut self.vibe.keeper;
        let result = serde_json::to_vec(&choice)
            .map_err(|_| Error::Storage)
            .and_then(|bytes| dgl_core::sync::save_private(&keeper.path, &bytes));
        match result {
            Ok(()) => keeper.choice = choice,
            Err(e) => self.snackbar.show_snackbar_with_duration(
                tr!("app.settings_save_failed", e),
                SnackbarDuration::Long,
            ),
        }
        self.vibe.keeper.choice == choice
    }

    pub(crate) fn draft_restore_setting(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        self.settings_toggle(
            "vibe-draft-restore",
            t("vibe.draft_restore"),
            Some(t("vibe.draft_restore_note").into()),
            self.vibe.keeper.on(),
            true,
            cx,
            |s, _, cx| s.set_draft_restore(!s.vibe.keeper.on(), cx),
        )
        .debug_selector(|| "vibe-draft-restore".into())
    }

    /// An unfinished start leaves the same mark as an unfinished end, so both are cleaned up.
    pub(super) fn set_draft_restore(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.vibe.keeper.on() == on
            || !self.save_draft_choice(Choice {
                restore: false,
                cleanup: true,
            })
        {
            return;
        }
        let text = on.then(|| encode(self.new_drafts(cx)));
        let keeper = &mut self.vibe.keeper;
        keeper.saved = None;
        keeper.edited_options.clear();
        keeper.change = None;
        keeper.failed = None;
        keeper.cleaned = true;
        self.start_draft_step(text.map_or(Step::Delete, Step::Enable), cx);
    }

    fn start_draft_step(&mut self, step: Step, cx: &mut Context<Self>) {
        let keeper = &mut self.vibe.keeper;
        let number = keeper.next();
        let store = keeper.store.clone();
        let job = step.job();
        keeper.step = Some(step);
        keeper.hurry = false;
        // A locked or slow store must not hold up the window.
        let work = cx
            .background_executor()
            .spawn(async move { store.run(number, job?) });
        cx.spawn(async move |view, cx| {
            let result = work.await;
            let _ = view.update(cx, |s, cx| s.finish_draft_step(number, result, cx));
        })
        .detach();
        cx.notify();
    }

    fn finish_draft_step(
        &mut self,
        number: u64,
        result: Result<Option<Credential>>,
        cx: &mut Context<Self>,
    ) {
        let keeper = &mut self.vibe.keeper;
        if keeper.number != number {
            return;
        }
        let Some(step) = keeper.step.take() else {
            return;
        };
        cx.notify();
        let failure = match &step {
            Step::Read => "vibe.draft_restore_failed",
            Step::Delete => "vibe.draft_clear_failed",
            Step::Save(text) if text.is_empty() => "vibe.draft_clear_failed",
            Step::Enable(_) | Step::Save(_) => "vibe.draft_save_failed",
        };
        let result = match (step, result) {
            (Step::Read, Ok(saved)) => decode(saved).map(|(text, drafts)| {
                self.vibe.keeper.saved = Some(text);
                self.vibe.keeper.failed = None;
                self.restore_drafts(drafts, cx);
            }),
            (Step::Save(text), Ok(_)) => {
                keeper.saved = Some(text);
                keeper.change = None;
                keeper.failed = None;
                Ok(())
            }
            (Step::Enable(text), Ok(_)) => {
                keeper.saved = Some(text);
                if !self.save_draft_choice(Choice {
                    restore: true,
                    cleanup: false,
                }) {
                    self.vibe.keeper.saved = None;
                    self.start_draft_step(Step::Delete, cx);
                }
                return;
            }
            (Step::Delete, Ok(_)) => {
                self.save_draft_choice(Choice::default());
                return;
            }
            (_, Err(e)) => Err(e),
        };
        if result.is_err() {
            let text = encode(self.new_drafts(cx));
            let keeper = &mut self.vibe.keeper;
            let at = keeper.look.unwrap_or_else(Instant::now);
            let first = keeper.failed.replace((at, text)).is_none();
            // The drafts are still in memory. Say so once, not after every attempt.
            if first {
                self.snackbar
                    .show_snackbar_with_duration(t(failure), SnackbarDuration::Long);
            }
        }
    }

    pub(crate) fn tick_drafts(&mut self, now: Instant, cx: &mut Context<Self>) {
        let keeper = &mut self.vibe.keeper;
        if keeper.step.is_some() {
            return;
        }
        if !keeper.choice.restore {
            if keeper.choice.cleanup && !std::mem::replace(&mut keeper.cleaned, true) {
                self.start_draft_step(Step::Delete, cx);
            }
            return;
        }
        if !keeper.hurry && keeper.look.is_some_and(|at| now < at) {
            return;
        }
        keeper.look = Some(now + LOOK);
        let text = encode(self.new_drafts(cx));
        let keeper = &mut self.vibe.keeper;
        if let Some((at, failed)) = &keeper.failed
            && (*failed == text || now < *at + RETRY)
        {
            return;
        }
        let Some(saved) = &keeper.saved else {
            self.start_draft_step(Step::Read, cx);
            return;
        };
        if *saved == text {
            keeper.change = None;
            keeper.hurry = false;
            return;
        }
        let change = keeper.change.get_or_insert_with(|| Change {
            first: now,
            last: now,
            text: text.clone(),
        });
        if change.text != text {
            change.text = text.clone();
            change.last = now;
        }
        if keeper.hurry || now >= change.last + SETTLE || now >= change.first + LIMIT {
            self.start_draft_step(Step::Save(text), cx);
        }
    }

    /// Before the app ends. It waits for the store, so a job that already runs can't undo it.
    pub(crate) fn flush_drafts(&mut self, cx: &App) {
        if !self.vibe.keeper.choice.restore && !self.vibe.keeper.choice.cleanup {
            return;
        }
        let text = encode(self.new_drafts(cx));
        let keeper = &mut self.vibe.keeper;
        let step = if keeper.choice.restore {
            // A copy that has not been read yet may hold drafts that are not shown here.
            if keeper
                .saved
                .as_ref()
                .is_none_or(|saved| *saved == text && keeper.step.is_none())
            {
                return;
            }
            Step::Save(text)
        } else if keeper.choice.cleanup {
            Step::Delete
        } else {
            return;
        };
        let number = keeper.next();
        let store = keeper.store.clone();
        keeper.step = None;
        if step.job().and_then(|job| store.run(number, job)).is_err() {
            return;
        }
        match step {
            Step::Save(text) => keeper.saved = Some(text),
            _ => {
                self.save_draft_choice(Choice::default());
            }
        }
    }
}

#[cfg(test)]
mod tests;
