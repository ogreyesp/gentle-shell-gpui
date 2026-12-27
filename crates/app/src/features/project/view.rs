//! The screen's state: what was read, the switches moved and not applied, and
//! what it asks of the workspace. `view/render.rs` draws it, `view/list.rs`
//! says what the list shows.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gentle_core::project_inventory::reasons::Refusal;
use gentle_core::project_inventory::{Change, Context as Usage, Inventory, Scope, Uses};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

use super::data::{self, Details, Trust};
use crate::shared::{language, ui};

mod details;
mod hooks;
mod list;
mod reasons;
mod render;

pub(super) use list::Filter;
#[cfg(test)]
pub(super) use list::{Acting, Hooks, Moment, adjusted, is_known, moments, rows, tokens};
#[cfg(test)]
pub(super) use reasons::{problem, refusal};
#[cfg(test)]
pub(super) use render::brief;

/// Shown again this long after it was read, it reads again.
pub(super) const STALE: Duration = Duration::from_secs(5 * 60);

/// What the screen asks of the workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectEvent {
    /// Move it to a window of its own.
    ToWindow,
    /// Bring it back to a pane.
    ToPane,
    /// Its switches were written: the agents they are for start again.
    Applied(Scope),
    /// They weren't ([`ProjectView::not_applied`]).
    NotApplied,
    /// It shows the open conversations: tell which there are now.
    Conversations,
    /// Show this file as the app shows any other.
    Open(PathBuf),
}

/// Where it is drawn: one place at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Pane,
    Window,
}

/// An open conversation of the folder, as its session last told.
#[derive(Clone, Debug, PartialEq)]
pub struct Conversation {
    pub id: usize,
    pub title: SharedString,
    pub file: Option<PathBuf>,
    /// Tokens in use, and how many fit; `None` until its agent says.
    pub context: Option<(usize, usize)>,
}

/// What the screen is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    Project,
    Conversation,
}

type Asked<R> = Arc<dyn Fn(&Path) -> R + Send + Sync>;
type Count = dyn Fn(&Inventory) -> HashMap<String, Uses> + Send + Sync;
type When = dyn Fn(&Inventory) -> list::Hooks + Send + Sync;
type Measure = dyn Fn(&Path, usize, usize) -> Option<Usage> + Send + Sync;
type Look = dyn Fn(&Inventory, &str) -> Details + Send + Sync;
type Preview = dyn Fn(&Inventory, &[Change]) -> Inventory + Send + Sync;
type Write = dyn Fn(&Inventory, &[Change], Scope) -> Result<(), Refusal> + Send + Sync;

/// The calls that read and write the files, all blocking: [`data`]'s with the
/// homes of now, and a test's own.
#[derive(Clone)]
pub(crate) struct Files {
    /// `None` when the folder isn't there.
    pub inventory: Asked<Option<Inventory>>,
    pub uses: Arc<Count>,
    /// At which moments the extensions act, as their code says.
    pub hooks: Arc<When>,
    pub context: Arc<Measure>,
    pub details: Arc<Look>,
    pub with_changes: Arc<Preview>,
    pub apply: Arc<Write>,
    pub trust: Asked<Trust>,
    pub give_trust: Asked<Result<(), Refusal>>,
}

/// The homes agents read where they run, once the app knows them.
fn homes() -> pi_rpc::Homes {
    crate::features::backend::ensure_homes();
    pi_rpc::resolve_homes()
}

impl Default for Files {
    fn default() -> Self {
        Self {
            inventory: Arc::new(|folder| {
                folder.is_dir().then(|| data::inventory(folder, &homes()))
            }),
            uses: Arc::new(|inventory| data::uses(inventory, &homes())),
            hooks: Arc::new(|inventory| data::hooks(inventory, &homes())),
            context: Arc::new(data::context),
            details: Arc::new(|inventory, id| data::details(inventory, id, &homes())),
            with_changes: Arc::new(data::with_changes),
            apply: Arc::new(|inventory, changes, scope| {
                data::apply(inventory, changes, scope, &homes())
            }),
            trust: Arc::new(|folder| data::trust(folder, &homes())),
            give_trust: Arc::new(|folder| data::give_trust(folder, &homes())),
        }
    }
}

/// What the footer is at.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    /// The changes wait for the user.
    Changes,
    /// Whether Gentle Shell may load what the folder keeps, naming what is
    /// there already: nothing was written.
    Trust(Vec<String>),
    /// They are being written.
    Applying,
}

/// The context of a conversation, read for this version of it.
struct Read {
    of: Conversation,
    context: Option<Usage>,
}

/// A search field, made in the window it is drawn in: it hears the keyboard
/// only there.
struct Field {
    window: WindowId,
    input: Entity<InputState>,
    _typed: Subscription,
}

pub struct ProjectView {
    folder: PathBuf,
    files: Files,
    focus: FocusHandle,
    place: Place,
    /// As it is on disk, once read.
    read: Option<Inventory>,
    /// The same with `changes` made.
    shown: Option<Inventory>,
    /// The folder isn't there.
    gone: bool,
    /// `None` until they are counted.
    uses: Option<HashMap<String, Uses>>,
    /// `None` until the code of the extensions is read.
    hooks: Option<list::Hooks>,
    reading: bool,
    read_at: Option<Instant>,
    /// Its pane is in the tab on screen.
    on_screen: bool,
    changes: Vec<Change>,
    /// `shown` doesn't have the last change yet.
    counting: bool,
    scope: Scope,
    step: Step,
    /// Why the last Apply wrote nothing.
    failed: Option<Refusal>,
    filter: Filter,
    query: String,
    search: Option<Field>,
    subject: Subject,
    /// Last used first.
    conversations: Vec<Conversation>,
    /// The one chosen by hand.
    picked: Option<usize>,
    context: Option<Read>,
    scroll: ScrollHandle,
    /// Each row's by its key, to know which has the keyboard: its item's id,
    /// or that and the moment it is under ([`hooks::key`]).
    rows: HashMap<String, FocusHandle>,
    /// Each name's, where the keyboard goes back from the panel.
    names: HashMap<String, FocusHandle>,
    /// The item whose panel is open.
    details: Option<details::Open>,
    details_focus: FocusHandle,
    /// The row last scrolled to for the keyboard.
    followed: Option<String>,
    /// The row to scroll to once it is laid out.
    bring: Option<String>,
    _read: Task<()>,
    _count: Task<()>,
    _context: Task<()>,
}

impl EventEmitter<ProjectEvent> for ProjectView {}

impl ProjectView {
    pub fn new(folder: PathBuf, cx: &mut Context<Self>) -> Self {
        Self::with_files(folder, Files::default(), cx)
    }

    pub(crate) fn with_files(folder: PathBuf, files: Files, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            folder,
            files,
            focus: cx.focus_handle(),
            place: Place::Pane,
            read: None,
            shown: None,
            gone: false,
            uses: None,
            hooks: None,
            reading: false,
            read_at: None,
            on_screen: false,
            changes: Vec::new(),
            counting: false,
            scope: Scope::default(),
            step: Step::Changes,
            failed: None,
            filter: Filter::All,
            query: String::new(),
            search: None,
            subject: Subject::Project,
            conversations: Vec::new(),
            picked: None,
            context: None,
            scroll: ScrollHandle::new(),
            rows: HashMap::new(),
            names: HashMap::new(),
            details: None,
            details_focus: cx.focus_handle(),
            followed: None,
            bring: None,
            _read: Task::ready(()),
            _count: Task::ready(()),
            _context: Task::ready(()),
        };
        this.refresh(cx);
        this
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn name(&self) -> String {
        ui::split_path(&self.folder).1
    }

    pub fn title(&self, cx: &App) -> SharedString {
        let kind = language::text(cx, "workspace.pane_kind.project");
        format!("{kind} · {}", self.name()).into()
    }

    /// Whether closing it would lose switches moved and not applied. Those
    /// being written are not lost: that goes on without the screen.
    pub fn unsaved(&self) -> bool {
        !self.changes.is_empty() && self.step != Step::Applying
    }

    /// Why the last Apply wrote nothing, when it did: for whoever can't see
    /// the footer that says it.
    pub fn not_applied(&self, cx: &App) -> Option<String> {
        let asks = matches!(self.step, Step::Trust(_)).then_some(&Refusal::Untrusted);
        let why = self.failed.as_ref().or(asks)?;
        Some(reasons::refusal(why, cx))
    }

    pub fn place(&self) -> Place {
        self.place
    }

    pub fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        self.place = place;
        cx.notify();
    }

    /// Whether its pane is in the tab on screen. Told every frame; coming
    /// back to an old reading reads again.
    pub fn set_on_screen(&mut self, on_screen: bool, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.on_screen, on_screen) && on_screen {
            self.refresh_if_stale(cx);
        }
    }

    pub fn refresh_if_stale(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if self.read_at.is_some_and(|at| now - at >= STALE) {
            self.refresh(cx);
        }
    }

    /// The switches wait: an answer about them is on its way.
    fn waits(&self) -> bool {
        self.step != Step::Changes
    }

    /// Read the folder again: the list first, then when its extensions act,
    /// and then how often each thing was used. What shows stays meanwhile.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.waits() {
            return;
        }
        self.reading = true;
        let (files, folder) = (self.files.clone(), self.folder.clone());
        self._read = cx.spawn(async move |this, cx| {
            let ask = files.clone();
            let work = async move { (ask.inventory)(&folder) };
            let inventory = cx.background_executor().spawn(work).await;
            let counted = inventory.clone();
            let told = this.update(cx, |this, cx| this.was_read(inventory, cx));
            let (Ok(()), Some(inventory)) = (told, counted) else {
                return;
            };
            let inventory = Arc::new(inventory);
            let (ask, of) = (files.clone(), inventory.clone());
            let work = async move { (ask.hooks)(&of) };
            let hooks = cx.background_executor().spawn(work).await;
            let told = this.update(cx, |this, cx| {
                this.hooks = Some(hooks);
                cx.notify();
            });
            if told.is_err() {
                return;
            }
            let work = async move { (files.uses)(&inventory) };
            let uses = cx.background_executor().spawn(work).await;
            let _ = this.update(cx, |this, cx| {
                this.uses = Some(uses);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn was_read(&mut self, inventory: Option<Inventory>, cx: &mut Context<Self>) {
        self.reading = false;
        self.read_at = Some(cx.background_executor().now());
        self.gone = inventory.is_none();
        if let Some(inventory) = inventory {
            // A change made elsewhere meanwhile, or whose thing is gone.
            self.changes.retain(|change| {
                let mut items = inventory.items.iter();
                items.any(|item| {
                    item.id == change.id && item.fixed.is_none() && list::is_on(item) != change.on
                })
            });
            self.shown = Some(inventory.clone());
            self.read = Some(inventory);
            self.count(cx);
            self.read_details(cx);
        }
        cx.notify();
    }

    /// Work out the figures with the changes made.
    fn count(&mut self, cx: &mut Context<Self>) {
        let Some(read) = self.read.clone() else {
            return;
        };
        self.counting = !self.changes.is_empty();
        if !self.counting {
            self._count = Task::ready(());
            self.shown = Some(read);
            return;
        }
        let (work, changes) = (self.files.with_changes.clone(), self.changes.clone());
        self._count = cx.spawn(async move |this, cx| {
            let work = async move { work(&read, &changes) };
            let shown = cx.background_executor().spawn(work).await;
            let _ = this.update(cx, |this, cx| {
                this.shown = Some(shown);
                this.counting = false;
                cx.notify();
            });
        });
    }

    /// Whether the switch of `id` is on, with the changes made.
    fn switch_on(&self, id: &str) -> bool {
        let change = self.changes.iter().find(|change| change.id == id);
        let mut items = self.read.iter().flat_map(|read| &read.items);
        change.map_or_else(
            || items.any(|item| item.id == id && list::is_on(item)),
            |change| change.on,
        )
    }

    /// Move the switch of `id`: nothing is written until it is applied.
    pub(super) fn switch(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        if self.waits() {
            return;
        }
        self.failed = None;
        self.changes.retain(|change| change.id != id);
        if self.switch_on(id) != on {
            self.changes.push(Change { id: id.into(), on });
        }
        self.count(cx);
        cx.notify();
    }

    pub(crate) fn save_for(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if !self.waits() {
            self.scope = scope;
            cx.notify();
        }
    }

    pub(super) fn discard(&mut self, cx: &mut Context<Self>) {
        if self.waits() {
            return;
        }
        self.failed = None;
        self.changes.clear();
        self.count(cx);
        cx.notify();
    }

    /// Write the changes. For this project only, Gentle Shell has to trust
    /// the folder first: the user is asked, and nothing is written.
    pub(super) fn apply(&mut self, cx: &mut Context<Self>) {
        if self.waits() || self.changes.is_empty() {
            return;
        }
        self.write(false, cx);
    }

    /// [`Self::apply`], for the workspace's tests.
    #[cfg(test)]
    pub(crate) fn start_applying(&mut self, cx: &mut Context<Self>) {
        self.apply(cx);
    }

    /// "Trust and apply": the only place that gives trust.
    fn trust_and_apply(&mut self, cx: &mut Context<Self>) {
        if matches!(self.step, Step::Trust(_)) {
            self.write(true, cx);
        }
    }

    fn dont_trust(&mut self, cx: &mut Context<Self>) {
        if matches!(self.step, Step::Trust(_)) {
            self.step = Step::Changes;
            cx.notify();
        }
    }

    fn write(&mut self, give_trust: bool, cx: &mut Context<Self>) {
        let Some(read) = self.read.clone() else {
            return;
        };
        self.step = Step::Applying;
        self.failed = None;
        let (files, folder) = (self.files.clone(), self.folder.clone());
        let (changes, scope) = (self.changes.clone(), self.scope);
        // What it asks, or how it went.
        let work = async move {
            if give_trust {
                (files.give_trust)(&folder)?;
                let applied = (files.apply)(&read, &changes, scope);
                return applied
                    .map(|()| None)
                    .map_err(|why| Refusal::OnlyTrusted(Box::new(why)));
            }
            if scope == Scope::Project
                && let Trust::Asks(there) = (files.trust)(&folder)
            {
                return Ok(Some(there));
            }
            (files.apply)(&read, &changes, scope).map(|()| None)
        };
        let writing = cx.background_executor().spawn(work);
        // What is half written goes on to its end, and the view with it, also
        // closed meanwhile: its agents have to start again.
        let view = cx.entity();
        cx.spawn(async move |_, cx| {
            let done: Result<Option<Vec<String>>, Refusal> = writing.await;
            view.update(cx, |this, cx| this.was_written(done, cx));
        })
        .detach();
        cx.notify();
    }

    fn was_written(&mut self, done: Result<Option<Vec<String>>, Refusal>, cx: &mut Context<Self>) {
        self.step = Step::Changes;
        match done {
            Ok(Some(there)) => {
                self.step = Step::Trust(there);
                cx.emit(ProjectEvent::NotApplied);
            }
            Ok(None) => {
                self.changes.clear();
                // The figures stay until the files are read again.
                self._count = Task::ready(());
                self.counting = false;
                if let Some(shown) = &self.shown {
                    self.read = Some(shown.clone());
                }
                cx.emit(ProjectEvent::Applied(self.scope));
                self.refresh(cx);
            }
            Err(why) => {
                self.failed = Some(why);
                cx.emit(ProjectEvent::NotApplied);
            }
        }
        cx.notify();
    }

    fn about(&mut self, subject: Subject, cx: &mut Context<Self>) {
        self.subject = subject;
        if self.follows_conversations() {
            cx.emit(ProjectEvent::Conversations);
        }
        cx.notify();
    }

    /// Whether the open conversations show.
    pub fn follows_conversations(&self) -> bool {
        self.subject == Subject::Conversation
    }

    /// The folder's open conversations, the one last used first.
    pub fn set_conversations(&mut self, open: Vec<Conversation>, cx: &mut Context<Self>) {
        if self.conversations != open {
            self.conversations = open;
            cx.notify();
        }
        self.read_context(cx);
    }

    fn pick(&mut self, id: usize, cx: &mut Context<Self>) {
        self.picked = Some(id);
        self.read_context(cx);
        cx.notify();
    }

    /// The conversation shown: the one chosen while it is open, else the one
    /// last used.
    fn conversation(&self) -> Option<&Conversation> {
        let mut open = self.conversations.iter();
        open.find(|one| Some(one.id) == self.picked)
            .or(self.conversations.first())
    }

    /// Read the parts of the conversation shown, when it has changed.
    fn read_context(&mut self, cx: &mut Context<Self>) {
        let Some(of) = self.conversation().cloned() else {
            self.context = None;
            self._context = Task::ready(());
            return;
        };
        if self.context.as_ref().is_some_and(|read| read.of == of) {
            return;
        }
        // Another one's parts say nothing of it; its own older ones stay.
        let kept = self.context.take().filter(|read| read.of.id == of.id);
        self.context = Some(Read {
            of: of.clone(),
            context: kept.and_then(|read| read.context),
        });
        let (Some(file), Some((used, window))) = (of.file, of.context) else {
            self._context = Task::ready(());
            return;
        };
        let work = self.files.context.clone();
        self._context = cx.spawn(async move |this, cx| {
            let work = async move { work(&file, used, window) };
            let context = cx.background_executor().spawn(work).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(read) = &mut this.context {
                    read.context = context;
                    cx.notify();
                }
            });
        });
    }

    /// A search field for this window, with what was typed in the last one.
    fn new_field(
        hint: &'static str,
        query: &str,
        typed: impl Fn(&mut Self, String) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Field {
        let (hint, query) = (language::text(cx, hint), query.to_string());
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(hint)
                .default_value(query)
        });
        let heard = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                typed(this, input.read(cx).value().to_string());
                cx.notify();
            }
        });
        Field {
            window: window.window_handle().window_id(),
            input,
            _typed: heard,
        }
    }

    /// The list's search field.
    fn search_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let here = window.window_handle().window_id();
        let known = self.search.take().filter(|field| field.window == here);
        let field = known.unwrap_or_else(|| {
            let typed = |this: &mut Self, query| this.query = query;
            Self::new_field("project.search", &self.query, typed, window, cx)
        });
        self.search.insert(field).input.clone()
    }
}

#[cfg(test)]
impl ProjectView {
    /// How often `id` was used; `None` until that is counted.
    pub(super) fn uses_of(&self, id: &str) -> Option<usize> {
        let uses = self.uses.as_ref()?;
        Some(uses.get(id).map_or(0, |uses| uses.times))
    }

    /// How many moments it knows; `None` until they are read.
    pub(super) fn known_moments(&self) -> Option<usize> {
        self.moments_count()
    }

    /// How many things it lists.
    pub(super) fn listed(&self) -> usize {
        self.read.as_ref().map_or(0, |read| read.items.len())
    }

    /// Open the panel of `id` as its row does.
    pub(super) fn open_details(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_details_from(id, id, window, cx);
    }

    /// The panes of the conversations it knows, in their order.
    pub(crate) fn open_conversations(&self) -> Vec<usize> {
        self.conversations.iter().map(|open| open.id).collect()
    }

    /// The list's.
    pub(super) fn list_scroll(&self) -> ScrollHandle {
        self.scroll.clone()
    }

    /// The Markdown in the panel.
    pub(super) fn details_text(&self) -> Option<String> {
        self.details.as_ref()?.markdown().map(str::to_string)
    }
}
