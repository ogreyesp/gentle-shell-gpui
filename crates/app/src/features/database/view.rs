//! The screen's state: the user's connections, the one shown and what is open
//! in each. `view/connections.rs` has their list and `view/form.rs` the form;
//! `view/tree.rs`, the tables at the left; `view/structure.rs` and
//! `view/query.rs`, what is at the right; `view/render.rs` puts them together.
//!
//! What a database answers comes from its own thread (`link.rs`), and only
//! while its connection is the one that asked: with it gone, so is the task
//! that would hear it. What is written and what was open is kept as it
//! changes (`kept.rs`).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gentle_core::db::model::{Catalog, Connection, DbProblem, Engine, TableId, TableInfo};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

use super::diagram::{DiagramEvent, DiagramView};
use super::drivers::{self, Database, Secret};
use super::kept::{self, Kept, Section, Work};
use super::link::{Leaving, Link};
use super::{AskTo, secrets, store};
use crate::features::table_viewer;
use crate::shared::{data_dir, language, ui};

mod connections;
mod form;
mod query;
mod render;
mod structure;
mod tree;
mod words;

#[cfg(test)]
pub(super) use query::{editor_text, marks, offered};
#[cfg(test)]
pub(super) use words::problem_said;

/// What changed is written once it has been still for this long.
const STILL: Duration = Duration::from_millis(400);
/// What quitting waits for the servers to stop what runs there: one far from
/// here takes some round trips to hear it.
const LEAVES: Duration = Duration::from_secs(2);

/// What the screen asks of whoever holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DatabaseEvent {
    /// Move it to a window of its own.
    ToWindow,
    /// Bring it back to the main window.
    ToMain,
    /// Leave this text in a composer for the user to finish. Never send it.
    Ask(String),
}

/// Where it is drawn: one place at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Over the panes of the main window.
    Main,
    /// In a window of its own.
    Window,
}

type Opens =
    dyn Fn(&Connection, Option<&Secret>) -> Result<Arc<dyn Database>, DbProblem> + Send + Sync;
type Address = dyn Fn(&str) -> Result<secrets::Parsed, secrets::NoAddress> + Send + Sync;
type Keeps = dyn Fn(&str, &Secret) -> Result<(), DbProblem> + Send + Sync;
type Reads = dyn Fn(&str) -> Result<Option<Secret>, DbProblem> + Send + Sync;
type Forgets = dyn Fn(&str) -> Result<(), DbProblem> + Send + Sync;

/// The calls that leave the app, all but `address` blocking: the drivers and
/// the system's keychain, and a test's own.
#[derive(Clone)]
pub(crate) struct Doors {
    pub connect: Arc<Opens>,
    /// A pasted address, with its password apart.
    pub address: Arc<Address>,
    pub keep: Arc<Keeps>,
    pub read: Arc<Reads>,
    pub forget: Arc<Forgets>,
}

impl Doors {
    /// Enters with the password just `typed`, or else, when it may be `kept`,
    /// with the keychain's. If nobody could read that one it is tried without
    /// any, for not every server asks; when it does, the password isn't what
    /// was wrong.
    fn enter(
        &self,
        to: &Connection,
        typed: Option<Secret>,
        kept: bool,
    ) -> Result<Arc<dyn Database>, DbProblem> {
        let read = match typed {
            None if kept && to.engine != Some(Engine::Sqlite) => (self.read)(&to.id),
            typed => Ok(typed),
        };
        let (secret, unread) = match read {
            Ok(secret) => (secret, None),
            Err(problem) => (None, Some(problem)),
        };
        (self.connect)(to, secret.as_ref()).map_err(|problem| match (problem, unread) {
            (DbProblem::Refused(_), Some(unread)) => unread,
            (DbProblem::Refused(_), None) if secret.is_none() => DbProblem::NoSecret(String::new()),
            (problem, _) => problem,
        })
    }
}

impl Default for Doors {
    fn default() -> Self {
        Self {
            connect: Arc::new(drivers::connect),
            address: Arc::new(secrets::parse_address),
            keep: Arc::new(secrets::keep),
            read: Arc::new(secrets::read),
            forget: Arc::new(secrets::forget),
        }
    }
}

/// A field, made in the window it is drawn in: it hears the keyboard only
/// there.
struct Field {
    window: WindowId,
    input: Entity<InputState>,
    _typed: Subscription,
}

/// What is on screen.
enum Shown {
    /// The connections.
    List,
    Form(Box<form::Form>),
    /// The one connection, by [`Kept::shown`].
    Work,
}

/// How a connection is.
#[derive(Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Off,
    Connecting,
    On,
    /// It couldn't be made.
    Failed(DbProblem),
    /// It was, and it isn't any more.
    Lost(DbProblem),
}

/// A connection since the app opened. What goes with the app is in its
/// [`Work`].
#[derive(Default)]
struct Open {
    state: State,
    /// While it connects or is connected: with it goes the connection.
    link: Option<Link>,
    /// What it holds, as last told: it stays to look at when it is lost.
    catalog: Option<Arc<Catalog>>,
    tree: tree::Tree,
    details: Option<structure::Details>,
    /// The table whose first rows are shown, and them.
    peeked: Option<(TableId, query::Rows)>,
    /// Other rows wait for the ones on their way to stop.
    peek_next: bool,
    diagram: Option<(Entity<DiagramView>, Subscription)>,
    queries: HashMap<u32, query::Query>,
    running: Option<query::Running>,
    history: Option<query::History>,
    /// The password is asked for: it has none, or not a good one.
    asks: Option<Option<Field>>,
    /// The user read that he could write.
    advised: bool,
    _connecting: Option<Task<()>>,
    refreshing: Option<Task<()>>,
}

pub struct DatabaseView {
    doors: Doors,
    /// The app's folder; none keeps nothing.
    data: Option<PathBuf>,
    focus: FocusHandle,
    place: Place,
    /// Who a question about the rows goes to.
    ask_to: AskTo,
    connections: Vec<Connection>,
    shown: Shown,
    open: HashMap<String, Open>,
    kept: Kept,
    /// The work of each connection as it was last in the file.
    in_file: BTreeMap<String, Work>,
    /// The connection whose going away is being asked about.
    removing: Option<String>,
    /// What the last thing done came to.
    said: Option<String>,
    /// The tables are over the rest, where they have no room beside it.
    drawer: bool,
    /// Where the tabs are, when they don't fit.
    tabs: ScrollHandle,
    unsaved: bool,
    _save: Task<()>,
    _quit: Subscription,
}

impl EventEmitter<DatabaseEvent> for DatabaseView {}

impl Drop for DatabaseView {
    /// With it go the connections, each stopped as its [`Link`] goes.
    fn drop(&mut self) {
        self.save();
    }
}

impl DatabaseView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::with(Doors::default(), data_dir::app(), cx)
    }

    pub(crate) fn with(doors: Doors, data: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let read = data.as_deref().map(store::read).unwrap_or_default();
        let kept = data.as_deref().map(kept::read).unwrap_or_default();
        let said = unread(&read, &kept, cx);
        let connections = read.connections;
        let was = kept.shown.as_ref();
        let there = was.is_some_and(|id| connections.iter().any(|one| one.id == *id));
        let _quit = cx.on_app_quit(|this, _| {
            this.save();
            // What runs in a server has to stop before the app is gone. It
            // waits here: GPUI gives much less to what is waited for later.
            let until = Instant::now() + LEAVES;
            let links = this.open.values_mut().filter_map(|open| open.link.take());
            let leaving: Vec<Leaving> = links.map(Link::leave).collect();
            leaving.iter().for_each(|one| one.wait(until));
            this.open.clear();
            std::future::ready(())
        });
        cx.on_release(|this, cx| {
            let rows = this.open.values_mut().flat_map(Open::all_rows);
            for window in rows.filter_map(|rows| rows.window.take()) {
                table_viewer::close_window(window, cx);
            }
        })
        .detach();
        Self {
            doors,
            data,
            focus: cx.focus_handle(),
            place: Place::Main,
            ask_to: AskTo::default(),
            connections,
            shown: if there { Shown::Work } else { Shown::List },
            open: HashMap::new(),
            in_file: kept.work.clone(),
            kept,
            removing: None,
            said,
            drawer: false,
            tabs: ScrollHandle::new(),
            unsaved: false,
            _save: Task::ready(()),
            _quit,
        }
    }

    pub fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn place(&self) -> Place {
        self.place
    }

    pub fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        self.place = place;
        cx.notify();
    }

    /// A question about the rows goes there: they say so before it is made.
    pub fn set_ask_to(&mut self, to: AskTo, cx: &mut Context<Self>) {
        if self.ask_to == to {
            return;
        }
        for rows in self.open.values_mut().flat_map(Open::all_rows) {
            rows.set_ask_to(&to, cx);
        }
        self.ask_to = to;
    }

    // ── What is kept ────────────────────────────────────────────────────────

    fn save(&mut self) {
        let Some(data) = self.data.as_deref().filter(|_| self.unsaved) else {
            return;
        };
        self.unsaved = false;
        if let Err(err) = kept::save(data, &mut self.kept, &mut self.in_file) {
            eprintln!("gentle-shell-gpui: could not save what the databases had open: {err}");
        }
    }

    /// Something of [`Self::kept`] changed.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.unsaved = true;
        self._save = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STILL).await;
            // It may bring what another copy of the app wrote.
            let _ = this.update(cx, |this, cx| {
                let before = this.kept.work.clone();
                this.save();
                this.follow(&before, cx);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn id(&self) -> Option<&String> {
        self.kept.shown.as_ref()
    }

    fn connection(&self) -> Option<&Connection> {
        let id = self.id()?;
        self.connections.iter().find(|one| one.id == *id)
    }

    /// What is open in the connection shown.
    fn now(&self) -> Option<&Open> {
        self.open.get(self.id()?)
    }

    fn now_mut(&mut self) -> Option<&mut Open> {
        let id = self.kept.shown.clone()?;
        Some(self.open.entry(id).or_default())
    }

    fn work(&self) -> Option<&Work> {
        self.kept.work.get(self.id()?)
    }

    /// Change what is kept of the connection shown.
    fn keep(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Work)) {
        if let Some(id) = self.kept.shown.clone() {
            change(self.kept.work.entry(id).or_default());
            self.changed(cx);
        }
    }

    fn section(&self) -> Section {
        let Some(work) = self.work() else {
            return Section::default();
        };
        let there = match work.section {
            Section::Query(number) => work.queries.iter().any(|one| one.number == number),
            _ => true,
        };
        if there {
            work.section
        } else {
            Section::default()
        }
    }

    /// The engine of the connection shown.
    fn engine(&self) -> Engine {
        let catalog = self.now().and_then(|open| open.catalog.as_ref());
        let own = || self.connection().and_then(|one| one.engine);
        let known = catalog.map(|catalog| catalog.engine).or_else(own);
        known.unwrap_or(Engine::Postgres)
    }

    fn catalog(&self) -> Option<Arc<Catalog>> {
        self.now()?.catalog.clone()
    }

    fn is_on(&self) -> bool {
        self.now().is_some_and(|open| open.state == State::On)
    }

    // ── Connecting ──────────────────────────────────────────────────────────

    /// Go to a connection, without connecting to it.
    fn show_connection(&mut self, id: &str, cx: &mut Context<Self>) {
        self.shown = Shown::Work;
        self.removing = None;
        self.kept.shown = Some(id.into());
        self.changed(cx);
    }

    fn show_list(&mut self, cx: &mut Context<Self>) {
        self.shown = Shown::List;
        self.said = None;
        self.drawer = false;
        self.kept.shown = None;
        self.changed(cx);
    }

    /// Connect to `id`, with the password just `typed` or the keychain's.
    fn connect(&mut self, id: &str, typed: Option<Secret>, cx: &mut Context<Self>) {
        let mut all = self.connections.iter();
        let Some(to) = all.find(|one| one.id == id).cloned() else {
            return;
        };
        let doors = self.doors.clone();
        let open = self.open.entry(id.into()).or_default();
        if matches!(open.state, State::Connecting | State::On) {
            return;
        }
        let (link, connected) = Link::open(move || doors.enter(&to, typed, true));
        let catalog = link.ask(|database| database.catalog());
        open.state = State::Connecting;
        open.link = Some(link);
        open.asks = None;
        let id = id.to_string();
        open._connecting = Some(cx.spawn(async move |this, cx| {
            let gone = || DbProblem::Other("the connection broke".into());
            let ended = match connected.recv().await {
                Ok(None) => catalog.recv().await.unwrap_or_else(|_| Err(gone())),
                Ok(Some(problem)) => Err(problem),
                Err(_) => Err(gone()),
            };
            let _ = this.update(cx, |this, cx| this.connected(&id, ended, cx));
        }));
        self.said = None;
        cx.notify();
    }

    fn connected(&mut self, id: &str, ended: Result<Catalog, DbProblem>, cx: &mut Context<Self>) {
        let Some(open) = self.open.get_mut(id) else {
            return;
        };
        match ended {
            Ok(catalog) => {
                open.state = State::On;
                self.was_read(id, catalog, cx);
            }
            Err(problem) => {
                open.link = None;
                let asks = matches!(problem, DbProblem::Refused(_) | DbProblem::NoSecret(_));
                open.asks = asks.then_some(None);
                open.state = State::Failed(problem);
            }
        }
        cx.notify();
    }

    /// What it holds came, for the first time or once more.
    fn was_read(&mut self, id: &str, catalog: Catalog, cx: &mut Context<Self>) {
        let Some(open) = self.open.get_mut(id) else {
            return;
        };
        open.catalog = Some(Arc::new(catalog));
        open.details = None;
        // It is drawn again over what there is now.
        open.diagram = None;
        if self.kept.shown.as_deref() == Some(id) {
            self.read_details(cx);
        }
    }

    /// Leave it: what runs is stopped, and what is here stays to look at.
    fn disconnect(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(open) = self.open.get_mut(id) {
            open.leave(State::Off);
        }
        cx.notify();
    }

    /// What was asked ended so: when the connection is lost, it says it once
    /// for all.
    fn heard_of(&mut self, id: &str, problem: &DbProblem) {
        if let (DbProblem::Lost(_), Some(open)) = (problem, self.open.get_mut(id)) {
            open.leave(State::Lost(problem.clone()));
        }
    }

    /// Read again what it holds.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id().cloned() else { return };
        let Some(open) = self.open.get_mut(&id) else {
            return;
        };
        let Some(link) = open.link.as_ref().filter(|_| open.refreshing.is_none()) else {
            return;
        };
        let told = link.ask(|database| database.catalog());
        open.refreshing = Some(cx.spawn(async move |this, cx| {
            let told = told.recv().await;
            let _ = this.update(cx, |this, cx| {
                if let Some(open) = this.open.get_mut(&id) {
                    open.refreshing = None;
                }
                match told {
                    Ok(Ok(catalog)) => this.was_read(&id, catalog, cx),
                    Ok(Err(problem)) => {
                        this.said = Some(words::said_whole(&problem, cx));
                        this.heard_of(&id, &problem);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ── The diagram ─────────────────────────────────────────────────────────

    /// The diagram of what it holds, made when it is first seen.
    fn diagram(&mut self, cx: &mut Context<Self>) -> Option<Entity<DiagramView>> {
        let catalog = self.catalog()?;
        if let Some((view, _)) = &self.now()?.diagram {
            return Some(view.clone());
        }
        let saved = self.work().map(|work| work.diagram.clone());
        let saved = saved.and_then(|saved| serde_json::from_value(saved).ok());
        let view = cx.new(|cx| DiagramView::new(catalog, saved.unwrap_or_default(), cx));
        let events = cx.subscribe(&view, |this, _, event: &DiagramEvent, cx| match event {
            DiagramEvent::Open(table) => {
                this.choose(table.clone(), cx);
                this.go(Section::Data, cx);
            }
            DiagramEvent::Changed(state) => {
                let state = serde_json::to_value(state).unwrap_or_default();
                this.keep(cx, |work| work.diagram = state);
            }
        });
        self.now_mut()?.diagram = Some((view.clone(), events));
        Some(view)
    }

    /// Show the diagram from `table`.
    fn see_in_diagram(&mut self, table: &TableId, window: &mut Window, cx: &mut Context<Self>) {
        self.go(Section::Diagram, cx);
        if let Some(view) = self.diagram(cx) {
            view.update(cx, |view, cx| view.show(table, cx));
        }
        self.look_at_diagram(window, cx);
    }

    /// The diagram takes the keyboard, once it is drawn.
    fn look_at_diagram(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.diagram(cx) {
            let focus = view.focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
    }

    // ── What is at the right ────────────────────────────────────────────────

    /// The user goes to `section`; the first rows of a table are asked for
    /// then, and only then.
    fn go(&mut self, section: Section, cx: &mut Context<Self>) {
        self.keep(cx, |work| work.section = section);
        if let Some(open) = self.now_mut() {
            open.history = None;
        }
        let queries = self.work().map(|work| work.queries.as_slice());
        self.tabs.scroll_to_item(match section {
            Section::Structure => 0,
            Section::Data => 1,
            Section::Diagram => 2,
            Section::Query(number) => {
                let mut queries = queries.unwrap_or_default().iter();
                3 + queries.position(|one| one.number == number).unwrap_or(0)
            }
        });
        if section == Section::Data {
            self.peek(false, cx);
        }
    }

    /// The table shown, as last known.
    fn table(&self) -> Option<&TableInfo> {
        let id = self.work()?.table.as_ref()?;
        let open = self.now()?;
        let details = open.details.as_ref().filter(|details| details.of == *id);
        let known = || {
            open.catalog
                .as_ref()?
                .tables
                .iter()
                .find(|one| one.id == *id)
        };
        details
            .and_then(|details| details.info.as_ref())
            .or_else(known)
    }

    /// The user chose `table`: its structure shows, or its rows where the
    /// other's did.
    fn choose(&mut self, table: TableId, cx: &mut Context<Self>) {
        self.drawer = false;
        let section = match self.section() {
            Section::Data => Section::Data,
            _ => Section::Structure,
        };
        self.keep(cx, |work| work.table = Some(table));
        self.read_details(cx);
        self.go(section, cx);
    }

    /// Make sure a field drawn in `window` is of that window.
    fn field(
        known: &mut Option<Field>,
        hint: SharedString,
        now: &str,
        secret: bool,
        typed: impl Fn(&mut Self, String, &InputEvent, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let here = window.window_handle().window_id();
        let field = known.take().filter(|field| field.window == here);
        let field = field.unwrap_or_else(|| {
            let now = now.to_string();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .masked(secret)
                    .default_value(now)
            });
            let _typed = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                let value = input.read(cx).value().to_string();
                typed(this, value, event, cx);
            });
            Field {
                window: here,
                input,
                _typed,
            }
        });
        known.insert(field).input.clone()
    }
}

/// What was saved and can't be read, which is still in its file.
fn unread(read: &store::Read, kept: &Kept, cx: &App) -> Option<String> {
    let mut notes = Vec::new();
    if read.broken {
        notes.push(language::text(cx, "database.unread.connections"));
    }
    match read.unknown {
        0 => {}
        1 => notes.push(language::text(cx, "database.unread.newer.one")),
        n => {
            let n = n.to_string();
            notes.push(said(cx, "database.unread.newer.many", &[("n", &n)]));
        }
    }
    if let Some(aside) = &kept.aside {
        let name = aside.file_name().unwrap_or_default().to_string_lossy();
        notes.push(said(cx, "database.unread.open", &[("file", &name)]));
    }
    if kept.stuck {
        notes.push(language::text(cx, "database.unread.stuck"));
    }
    (!notes.is_empty()).then(|| notes.join(" "))
}

impl Open {
    /// What is left when it goes to another server: nothing of what was read,
    /// and all that was written. The windows of its rows, to be closed.
    fn elsewhere(&mut self) -> Vec<AnyWindowHandle> {
        let windows = self.all_rows().filter_map(|rows| rows.window.take());
        let windows = windows.collect();
        let mut queries = std::mem::take(&mut self.queries);
        for query in queries.values_mut() {
            query.rows = None;
        }
        *self = Self {
            queries,
            ..Self::default()
        };
        windows
    }

    /// The connection goes, and with it all that was on its way.
    fn leave(&mut self, state: State) {
        self.state = state;
        self.link = None;
        self.running = None;
        self.peek_next = false;
        self.refreshing = None;
        self.asks = None;
        self._connecting = None;
        if let Some(details) = &mut self.details {
            details.stop();
        }
        // Those that were still coming never end.
        self.peeked.take_if(|(_, rows)| rows.is_coming());
        for query in self.queries.values_mut() {
            query.rows.take_if(|rows| rows.is_coming());
        }
    }

    /// Every table of rows there is.
    fn all_rows(&mut self) -> impl Iterator<Item = &mut query::Rows> {
        let queries = self.queries.values_mut();
        let own = self.peeked.as_mut().map(|(_, rows)| rows);
        queries.filter_map(|query| query.rows.as_mut()).chain(own)
    }
}

/// The app's text for `key` with its values in their places.
fn said(cx: &App, key: &'static str, values: &[(&str, &str)]) -> String {
    gentle_core::table_ask::fill(&language::text(cx, key), values)
}

/// A mark that a screen reader hears whole.
fn heard(parts: impl IntoIterator<Item = String>) -> String {
    let parts: Vec<String> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    parts.join(", ")
}

/// A text of a row: one line, cut at its end.
fn line(text: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().child(text.into())
}

/// A name or a type, in the code font.
fn code(text: impl Into<SharedString>) -> Div {
    line(text)
        .font_family(ui::mono())
        .text_size(ui::code_rems(12.))
}
