//! The screen's state: how far the table is read, what is asked of it and
//! the rows it has. `view/render.rs` draws it; `view/grid.rs`, the rows;
//! `view/menu.rs`, what opens over them; `view/panel.rs`, the summary and the
//! groups; `view/ask.rs`, what is done with the rows.
//!
//! The table answers off the UI thread, one question of each kind at a time.
//! An answer is for the question it was asked for: with another one since,
//! its task is gone and nobody hears it.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gentle_core::table_ask::{self, Figures};
use gentle_core::table_query::{
    Cell, Column, Filter, Groups, Kind, Measure, Meta, Problem, Progress, Query, Row, Sort, Source,
    Summary,
};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

use crate::shared::{language, ui};

mod ask;
mod grid;
mod menu;
mod notes;
mod panel;
mod render;

/// Rows are asked for by this many.
const PAGE: u64 = 100;
/// The pages kept: those nearest to what is in sight.
const KEPT: usize = 12;
/// The search waits this long for the next letter.
const TYPING: Duration = Duration::from_millis(250);
/// A question stopped by another one is asked again after this.
const AGAIN: Duration = Duration::from_millis(50);
/// How often it looks whether the file changed.
const WATCH: Duration = Duration::from_secs(5);

/// What the screen asks of whoever holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TableEvent {
    /// Move it to a window of its own.
    ToWindow,
    /// Bring it back to a pane.
    ToPane,
    /// Show the file as text.
    AsText,
    /// The user opened or closed the summary: how to show the next one.
    Panel(bool),
    /// Leave this text in a composer for the user to finish. Never send it.
    Ask(String),
}

/// Where it is drawn: one place at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Pane,
    Window,
}

/// Who a question about its rows goes to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AskTo {
    /// The conversation it is from or the one in front: nothing to say.
    #[default]
    Unsaid,
    /// There is no conversation.
    Nobody,
    /// The one called so.
    Conversation(SharedString),
}

/// How the table tells its reading, from any thread.
pub type Told = Box<dyn Fn(Progress) + Send>;

/// Whoever has the rows: the engine, and a test's own. All but `cancel`
/// block. A new `rows`, `count` or `summary` stops the one of its kind under
/// way, which gives [`Problem::Superseded`].
pub trait TableData: Send + Sync {
    /// Stop the reading.
    fn cancel(&self);
    /// Read it whole again, after a cancel or a change.
    fn resume(&self);
    fn rows(&self, query: &Query, first: u64, count: usize) -> Result<Vec<Row>, Problem>;
    fn count(&self, query: &Query) -> Result<u64, Problem>;
    fn summary(&self, query: &Query, column: usize) -> Result<Summary, Problem>;
    fn groups(
        &self,
        query: &Query,
        by: usize,
        measure: Measure,
        limit: usize,
    ) -> Result<Groups, Problem>;
    /// The values of a column and how many of each, the most repeated first.
    fn values(&self, column: usize, limit: usize) -> Result<Vec<(Cell, u64)>, Problem>;
    /// Write the rows to a CSV; how many there were.
    fn export(&self, query: &Query, to: &Path) -> Result<u64, Problem>;
    /// The file isn't the one that was read.
    fn changed(&self) -> bool;
}

/// How far the reading is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    /// Nothing of it came yet.
    Opening,
    /// Its first rows are here.
    Reading,
    Ready,
    /// The user stopped it: what was read stays.
    Stopped,
    Failed(Problem),
}

/// Rows by the page they are in.
#[derive(Default)]
struct Pages(BTreeMap<u64, Vec<Row>>);

impl Pages {
    fn of(rows: &[Row]) -> Self {
        let pages = rows.chunks(PAGE as usize).enumerate();
        Self(pages.map(|(at, rows)| (at as u64, rows.to_vec())).collect())
    }

    fn row(&self, at: u64) -> Option<&Row> {
        self.0.get(&(at / PAGE))?.get((at % PAGE) as usize)
    }

    /// Leave only the pages nearest to `page`.
    fn keep_near(&mut self, page: u64) {
        while self.0.len() > KEPT {
            let farthest = self.0.keys().max_by_key(|at| at.abs_diff(page)).copied();
            let Some(farthest) = farthest else { break };
            self.0.remove(&farthest);
        }
    }
}

/// The search field, made in the window it is drawn in: it hears the
/// keyboard only there.
struct Field {
    window: WindowId,
    input: Entity<InputState>,
    _typed: Subscription,
}

pub struct TableView {
    data: Arc<dyn TableData>,
    focus: FocusHandle,
    place: Place,
    title: SharedString,
    path: Option<PathBuf>,
    /// Its rows are what a query of a database gave: nothing here asks for
    /// them again.
    result: bool,
    ask_to: AskTo,
    stage: Stage,
    /// The per cent read, when it is known.
    percent: Option<u8>,
    /// The file isn't the one that was read.
    changed: bool,
    /// The user asked to stop the reading; it may also stop because the file
    /// changed meanwhile.
    halted: bool,
    columns: Vec<Column>,
    meta: Option<Meta>,
    query: Query,
    /// How many rows the query leaves; `None` until they are counted.
    left: Option<u64>,
    /// Why the rows of the query didn't come.
    problem: Option<Problem>,
    /// The first rows, shown while the table is read.
    first: Vec<Row>,
    pages: Pages,
    /// Those of the query before, dimmed until the new ones come.
    former: Pages,
    former_total: u64,
    grid: grid::Grid,
    /// What is open over the screen.
    open: Option<menu::Pop>,
    form: Option<menu::Form>,
    whole: Option<menu::Whole>,
    /// The values of each column of a list, as they were read.
    values: HashMap<usize, Vec<(Cell, u64)>>,
    panel: panel::Panel,
    search: Option<Field>,
    doing: Option<ask::Doing>,
    /// It reads rows for that: the grid's wait.
    taking: bool,
    /// What the last thing done came to.
    said: Option<SharedString>,
    /// The page being read.
    reading: Option<(u64, Task<()>)>,
    _count: Task<()>,
    _typed: Task<()>,
    _values: Task<()>,
    _told: Task<()>,
    _watch: Task<()>,
}

impl EventEmitter<TableEvent> for TableView {}

impl Drop for TableView {
    /// Nobody waits for the rest of it.
    fn drop(&mut self) {
        self.data.cancel();
    }
}

impl TableView {
    /// See `source`, which `open` opens telling how its reading goes.
    pub fn new(
        source: Source,
        open: impl FnOnce(Source, Told) -> Arc<dyn TableData>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (title, path) = match &source {
            Source::File(path) => (ui::split_path(path).1, Some(path.clone())),
            Source::Rows { title, .. } | Source::Result { title } => (title.clone(), None),
        };
        let (tell, telling) = async_channel::unbounded();
        let told = move |progress| {
            let _ = tell.try_send(progress);
        };
        let data = open(source, Box::new(told));
        let _told = cx.spawn(async move |this, cx| {
            while let Ok(progress) = telling.recv().await {
                if this.update(cx, |this, cx| this.told(progress, cx)).is_err() {
                    break;
                }
            }
        });
        let _watch = match path {
            Some(_) => Self::watch(cx),
            None => Task::ready(()),
        };
        Self {
            data,
            focus: cx.focus_handle(),
            place: Place::Pane,
            title: title.into(),
            // A file's first column tells its rows apart, most times.
            grid: grid::Grid::new(path.is_some(), cx),
            path,
            result: false,
            ask_to: AskTo::default(),
            stage: Stage::Opening,
            percent: None,
            changed: false,
            halted: false,
            columns: Vec::new(),
            meta: None,
            query: Query::default(),
            left: None,
            problem: None,
            first: Vec::new(),
            pages: Pages::default(),
            former: Pages::default(),
            former_total: 0,
            open: None,
            form: None,
            whole: None,
            values: HashMap::new(),
            panel: panel::Panel::new(),
            search: None,
            doing: None,
            taking: false,
            said: None,
            reading: None,
            _count: Task::ready(()),
            _typed: Task::ready(()),
            _values: Task::ready(()),
            _told,
            _watch,
        }
    }

    /// See what a query of a database gives, called `title`, as it comes to
    /// what `open` returns.
    pub fn of_result(
        title: SharedString,
        open: impl FnOnce(Told) -> Arc<dyn TableData>,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = Source::Result {
            title: title.into(),
        };
        let mut this = Self::new(source, |_, told| open(told), cx);
        this.result = true;
        this
    }

    pub fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn title(&self) -> SharedString {
        self.title.clone()
    }

    /// The file, of a table that isn't a conversation's.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// What a table of a conversation is called: a file has its own name.
    pub fn name(&mut self, title: SharedString, cx: &mut Context<Self>) {
        self.title = title;
        cx.notify();
    }

    /// It says beside the button who a question goes to.
    pub fn set_ask_to(&mut self, to: AskTo, cx: &mut Context<Self>) {
        self.ask_to = to;
        cx.notify();
    }

    pub fn place(&self) -> Place {
        self.place
    }

    pub fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        self.place = place;
        // Its fields are of the window they were made in.
        self.close(cx);
    }

    /// Show the summary, or not, as whoever holds the view remembers it.
    pub fn set_panel(&mut self, open: bool, cx: &mut Context<Self>) {
        self.panel.open = open;
        self.read_panel(cx);
        cx.notify();
    }

    /// Look now and then whether the file is still the one that was read.
    fn watch(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH).await;
                let look = this.update(cx, |this, cx| {
                    let read = matches!(this.stage, Stage::Ready | Stage::Stopped);
                    (read && !this.changed).then(|| this.ask(cx, |data| data.changed()))
                });
                let Ok(look) = look else { break };
                let Some(look) = look else { continue };
                if look.await {
                    let _ = this.update(cx, |this, cx| {
                        this.changed = matches!(this.stage, Stage::Ready | Stage::Stopped);
                        cx.notify();
                    });
                }
            }
        })
    }

    /// Ask the table something, off the UI thread.
    fn ask<R: Send + 'static>(
        &self,
        cx: &App,
        call: impl FnOnce(&dyn TableData) -> R + Send + 'static,
    ) -> Task<R> {
        let data = self.data.clone();
        cx.background_executor().spawn(async move { call(&*data) })
    }

    /// Whether it can't be sorted, filtered or worked out yet.
    fn waits(&self) -> bool {
        !matches!(self.stage, Stage::Ready | Stage::Stopped)
    }

    fn told(&mut self, progress: Progress, cx: &mut Context<Self>) {
        match progress {
            Progress::First { columns, rows } => {
                self.stage = Stage::Reading;
                self.set_columns(columns, cx);
                self.grid.measure(&self.columns, &rows);
                self.first = rows;
            }
            Progress::Reading(percent) => {
                self.percent = percent;
                if self.stage != Stage::Opening {
                    self.stage = Stage::Reading;
                }
            }
            Progress::Ready(meta) => self.was_read(meta, Stage::Ready, cx),
            Progress::Stopped(meta) => {
                self.was_read(meta, Stage::Stopped, cx);
                // Only a file changes by itself.
                self.changed = !self.halted && self.path.is_some();
            }
            Progress::Failed(problem) => {
                self.stage = Stage::Failed(problem);
                self.close(cx);
            }
        }
        cx.notify();
    }

    fn was_read(&mut self, meta: Meta, stage: Stage, cx: &mut Context<Self>) {
        self.set_columns(meta.columns.clone(), cx);
        self.stage = stage;
        if self.path.is_some() {
            self.title = meta.title.clone().into();
        }
        // What shows stays until its page comes.
        let first = std::mem::take(&mut self.first);
        self.former_total = first.len() as u64;
        self.former = Pages::of(&first);
        self.meta = Some(meta);
        self.pages = Pages::default();
        self.reading = None;
        self.problem = None;
        self.values.clear();
        self.grid.picked.clear();
        self.panel.forget();
        self.count(cx);
        self.read_panel(cx);
    }

    /// The filters and the order are by the place of each column: with other
    /// columns they are gone.
    fn set_columns(&mut self, columns: Vec<Column>, cx: &mut Context<Self>) {
        if self.columns == columns {
            return;
        }
        if self.query != Query::default() {
            self.query = Query::default();
            self.empty_search();
            self.said = Some(language::text(cx, "tables.other_columns").into());
        }
        self.close(cx);
        self.grid.lay(columns.len());
        self.panel.choose_for(&columns);
        self.columns = columns;
    }

    /// Read it whole again. What it has stays meanwhile.
    fn read_again(&mut self, cx: &mut Context<Self>) {
        if self.result {
            return;
        }
        if self.waits() && !matches!(self.stage, Stage::Failed(_)) {
            return;
        }
        let page = self.pages.0.get(&0).or(self.former.0.get(&0));
        if let Some(page) = page {
            self.first = page.clone();
        }
        self.stage = match self.columns.is_empty() {
            true => Stage::Opening,
            false => Stage::Reading,
        };
        self.percent = None;
        self.changed = false;
        self.halted = false;
        self.problem = None;
        self.said = None;
        self.doing = None;
        self.taking = false;
        self.reading = None;
        self._count = Task::ready(());
        self.close(cx);
        self.ask(cx, |data| data.resume()).detach();
        cx.notify();
    }

    /// How many rows there are to go through.
    fn total(&self) -> u64 {
        if self.waits() {
            return self.first.len() as u64;
        }
        self.left.unwrap_or(self.former_total)
    }

    /// The row at `at`, and whether it is of the query before.
    fn row(&self, at: u64) -> Option<(&Row, bool)> {
        if self.waits() {
            return Some((self.first.get(at as usize)?, false));
        }
        let now = self.pages.row(at).map(|row| (row, false));
        now.or_else(|| Some((self.former.row(at)?, true)))
    }

    /// See the table through `query`.
    fn change(&mut self, query: Query, cx: &mut Context<Self>) {
        if self.waits() || self.query == query {
            return;
        }
        let same = self.query.search == query.search && self.query.filters == query.filters;
        self.former_total = self.total();
        if !self.pages.0.is_empty() {
            self.former = std::mem::take(&mut self.pages);
        }
        self.query = query;
        self.reading = None;
        self.problem = None;
        self.said = None;
        self.whole = None;
        self.grid.picked.clear();
        self.grid.go_to_top();
        if !same {
            self.count(cx);
        }
        self.read_panel(cx);
        cx.notify();
    }

    fn set_filter(&mut self, column: usize, filter: Option<Filter>, cx: &mut Context<Self>) {
        let mut query = self.query.clone();
        query.set_filter(column, filter);
        self.change(query, cx);
    }

    fn set_sort(&mut self, sort: Option<Sort>, cx: &mut Context<Self>) {
        let query = Query {
            sort,
            ..self.query.clone()
        };
        self.change(query, cx);
    }

    /// Up, down and as the file has it.
    fn turn_sort(&mut self, column: usize, cx: &mut Context<Self>) {
        let descending = match self.query.sort {
            Some(sort) if sort.column == column && sort.descending => {
                return self.set_sort(None, cx);
            }
            Some(sort) => sort.column == column,
            None => false,
        };
        self.set_sort(Some(Sort { column, descending }), cx);
    }

    /// Without what leaves rows out; the order stays.
    fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.empty_search();
        let query = Query {
            sort: self.query.sort,
            ..Default::default()
        };
        self.change(query, cx);
    }

    fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.empty_search();
        let query = Query {
            search: String::new(),
            ..self.query.clone()
        };
        self.change(query, cx);
    }

    /// Take the field away: the next one drawn has the query's search.
    fn empty_search(&mut self) {
        self.search = None;
        self._typed = Task::ready(());
    }

    /// Count the rows the query leaves.
    fn count(&mut self, cx: &mut Context<Self>) {
        if !self.query.narrows() {
            self._count = Task::ready(());
            self.left = self.meta.as_ref().map(|meta| meta.rows);
            return;
        }
        self.left = None;
        let query = Query {
            sort: None,
            ..self.query.clone()
        };
        let counting = self.ask(cx, move |data| data.count(&query));
        self._count = cx.spawn(async move |this, cx| {
            let answer = counting.await;
            if answer == Err(Problem::Superseded) {
                cx.background_executor().timer(AGAIN).await;
            }
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(left) => this.left = Some(left),
                    Err(Problem::Superseded) => this.count(cx),
                    Err(problem) => this.problem = Some(problem),
                }
                cx.notify();
            });
        });
    }

    /// Read the pages in sight that aren't here, and the next one. Called as
    /// the grid is drawn: only then is it known what is in sight.
    fn read_rows(&mut self, cx: &mut Context<Self>) {
        // What is done with the rows reads them itself (`view/ask.rs`).
        if self.waits() || self.problem.is_some() || self.taking {
            return;
        }
        let missing = |page: &u64| !self.pages.0.contains_key(page);
        let (seen, ahead) = self.grid.pages(self.total());
        let urgent = seen.clone().find(missing);
        let Some(page) = urgent.or(ahead.filter(missing)) else {
            return;
        };
        if let Some((busy, _)) = &self.reading {
            // Another question would stop it: only when it isn't needed.
            let needed = seen.contains(busy) || (urgent.is_none() && ahead == Some(*busy));
            if needed {
                return;
            }
        }
        let query = self.query.clone();
        let asked = self.ask(cx, move |data| {
            data.rows(&query, page * PAGE, PAGE as usize)
        });
        let task = cx.spawn(async move |this, cx| {
            let answer = asked.await;
            if answer == Err(Problem::Superseded) {
                cx.background_executor().timer(AGAIN).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match answer {
                    Ok(rows) => this.page_came(page, rows),
                    Err(Problem::Superseded) => {}
                    Err(problem) => this.problem = Some(problem),
                }
                cx.notify();
            });
        });
        self.reading = Some((page, task));
    }

    fn page_came(&mut self, page: u64, rows: Vec<Row>) {
        self.grid.measure(&self.columns, &rows);
        if self.left.is_none() && (rows.len() as u64) < PAGE && (page == 0 || !rows.is_empty()) {
            self.left = Some(page * PAGE + rows.len() as u64);
        }
        self.pages.0.insert(page, rows);
        let (seen, _) = self.grid.pages(self.total());
        self.pages.keep_near(*seen.start());
        if seen
            .into_iter()
            .all(|page| self.pages.0.contains_key(&page))
        {
            self.former = Pages::default();
        }
    }

    /// Ask again what failed.
    fn try_again(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        if self.left.is_none() {
            self.count(cx);
        }
        cx.notify();
    }

    /// The search field, with what is searched.
    fn search_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let here = window.window_handle().window_id();
        let known = self.search.take().filter(|field| field.window == here);
        let field = known.unwrap_or_else(|| {
            let hint = language::text(cx, "tables.search");
            let now = self.query.search.clone();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(now)
            });
            let _typed = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                let wait = match event {
                    InputEvent::Change => TYPING,
                    InputEvent::PressEnter { .. } => Duration::ZERO,
                    _ => return,
                };
                let search = input.read(cx).value().trim().to_string();
                this._typed = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |this, cx| {
                        let query = Query {
                            search,
                            ..this.query.clone()
                        };
                        this.change(query, cx);
                    });
                });
            });
            Field {
                window: here,
                input,
                _typed,
            }
        });
        self.search.insert(field).input.clone()
    }
}

/// How the app's language writes numbers and days.
fn figures(cx: &App) -> Figures {
    Figures::new(&|key| language::text(cx, key))
}

/// `n` rows, in words.
fn rows_said(n: u64, cx: &App) -> String {
    table_ask::rows_said(n, &|key| language::text(cx, key))
}

/// A text with its values in their places.
fn said(cx: &App, key: &'static str, values: &[(&str, &str)]) -> String {
    table_ask::fill(&language::text(cx, key), values)
}

/// A kind in words.
fn kind_said(kind: Kind, cx: &App) -> String {
    table_ask::kind_said(kind, &|key| language::text(cx, key))
}

/// Why something gave nothing, in words.
fn problem_said(problem: &Problem, cx: &App) -> String {
    let size = |bytes: u64| figures(cx).size(bytes);
    match problem {
        Problem::Missing => language::text(cx, "tables.problem.missing"),
        Problem::Unreadable(why) => said(cx, "tables.problem.unreadable", &[("why", why)]),
        Problem::NotUtf8 => language::text(cx, "tables.problem.not_utf8"),
        Problem::NoRoom { needs, free } => {
            let (needs, free) = (size(*needs), size(*free));
            let values = [("needs", needs.as_str()), ("free", free.as_str())];
            said(cx, "tables.problem.no_room", &values)
        }
        Problem::Superseded => language::text(cx, "tables.problem.superseded"),
        Problem::Other(why) => said(cx, "tables.problem.other", &[("why", why)]),
    }
}
