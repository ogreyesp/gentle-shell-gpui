//! The queries and the first rows of a table: writing, running one each time
//! for a connection, and what came. The rows are the viewer of tables' own,
//! here or in a window; nothing ever runs again by itself.

use std::time::Instant;

use gentle_core::db::complete;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Editor, EditorState, IndentInline, Input};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable as _, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::render::{Fit, action, icon_action, instead};
use super::words::{about_rows, figures, problem_card, rows_said, time_said};
use super::*;
use crate::features::database::drivers::PEEK;
use crate::features::database::editor;
use crate::features::database::fill::fill;
use crate::features::database::kept::{LIMITS, Written, limit, now};
use crate::features::database::link::Run;
use crate::features::table_viewer::{self as tables, TableEvent, TableView, settings};
use crate::shared::ui::ScrollArea as _;

/// How often it says how long it takes.
const TICK: Duration = Duration::from_secs(1);
/// What the editor leaves to the rows, and its least height (px at 100 %).
const EDITOR: f32 = 0.38;
const EDITOR_LEAST: f32 = 88.;

/// A query's editor, made in the window it is drawn in.
struct Writing {
    window: WindowId,
    state: Entity<EditorState>,
    _events: Subscription,
}

#[derive(Default)]
pub(super) struct Query {
    writing: Option<Writing>,
    pub rows: Option<Rows>,
}

/// What the last run gave.
pub(super) struct Rows {
    /// None when it gave none: it failed first.
    view: Option<Entity<TableView>>,
    /// While they are in a window of their own.
    pub window: Option<AnyWindowHandle>,
    /// How it ended; none while they come.
    end: Option<End>,
    _events: Option<Subscription>,
}

struct End {
    rows: u64,
    /// Only the first ones came, these many.
    cut: Option<usize>,
    took: Duration,
    problem: Option<DbProblem>,
    /// The line and the column of the text where it went wrong.
    at: Option<(usize, usize)>,
}

impl Rows {
    pub fn is_coming(&self) -> bool {
        self.end.is_none()
    }

    pub fn set_ask_to(&self, to: &AskTo, cx: &mut App) {
        if let Some(view) = &self.view {
            view.update(cx, |view, cx| view.set_ask_to(to.clone(), cx));
        }
    }

    fn is_of(&self, view: &Entity<TableView>) -> bool {
        self.view.as_ref() == Some(view)
    }
}

/// Whose rows they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Of {
    Table,
    Query(u32),
}

/// What is on its way.
pub(super) struct Running {
    of: Of,
    since: Instant,
    run: Arc<Run>,
    _ticks: Task<()>,
    _task: Task<()>,
}

/// The text of a query as it is run.
struct Statement {
    text: String,
    /// Where it begins in `whole`, the text it was cut from.
    from: usize,
    whole: String,
    limit: usize,
}

pub(super) struct History {
    search: Option<Field>,
    query: String,
}

impl DatabaseView {
    // ── Queries ─────────────────────────────────────────────────────────────

    fn written(&self, number: u32) -> Option<&Written> {
        let mut queries = self.work()?.queries.iter();
        queries.find(|one| one.number == number)
    }

    /// Open one with `text`, or with what one of its engine begins with.
    pub(super) fn new_query(
        &mut self,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.unwrap_or_else(|| {
            let first = self.catalog();
            let first = first.as_ref().and_then(|catalog| catalog.tables.first());
            complete::starter(self.engine(), self.table().or(first))
        });
        let number = self.work().map_or(1, |work| work.next_number());
        self.keep(cx, |work| work.queries.push(Written::new(number, text)));
        self.go(Section::Query(number), cx);
        self.write_on(number, window, cx);
    }

    /// One that begins with the first rows of `table`, to go on from there.
    pub(super) fn query_table(
        &mut self,
        table: &TableId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(link) = self.now().and_then(|open| open.link.as_ref()) else {
            return;
        };
        let (table, id) = (table.clone(), self.id().cloned());
        let told = link.ask(move |database| database.peek(&table));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(text) = told.recv().await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.id() == id.as_ref() {
                    this.new_query(Some(text), window, cx);
                }
            });
        })
        .detach();
    }

    /// Close one; what it had written is in the history.
    fn close_query(&mut self, number: u32, cx: &mut Context<Self>) {
        self.stop(Of::Query(number), cx);
        let text = self.written(number).map(|one| one.text.clone());
        let gone = self
            .now_mut()
            .and_then(|open| open.queries.remove(&number))
            .and_then(|query| query.rows?.window);
        if let Some(window) = gone {
            tables::close_window(window, cx);
        }
        self.keep(cx, |work| {
            let at = work.queries.iter().position(|one| one.number == number);
            work.queries.retain(|one| one.number != number);
            work.remember(&text.unwrap_or_default(), now());
            if work.section == Section::Query(number) {
                let next = at.map(|at| at.min(work.queries.len().saturating_sub(1)));
                let next = next.and_then(|at| work.queries.get(at));
                let next = next.map(|one| Section::Query(one.number));
                work.section = next.unwrap_or_default();
            }
        });
    }

    /// What another copy of the app wrote or closed since `before` is so here
    /// too: an editor left with the old text would write it again.
    pub(super) fn follow(&mut self, before: &BTreeMap<String, Work>, cx: &mut Context<Self>) {
        let find = |work: Option<&Work>, number: u32| {
            let mut queries = work.into_iter().flat_map(|work| &work.queries);
            let one = queries.find(|one| one.number == number);
            one.map(|one| one.text.clone())
        };
        let mut windows = Vec::new();
        for (id, open) in &mut self.open {
            let (was, is) = (before.get(id), self.kept.work.get(id));
            open.queries.retain(|number, query| {
                let now = find(is, *number);
                if now != find(was, *number) {
                    query.writing = None;
                }
                if now.is_none() {
                    let rows = query.rows.take();
                    windows.extend(rows.and_then(|rows| rows.window));
                }
                now.is_some()
            });
            // Nobody would see what it brings.
            if let (Some(running), Some(link)) = (&open.running, &open.link)
                && let Of::Query(number) = running.of
                && find(is, number).is_none()
            {
                link.stop(&running.run);
            }
        }
        for window in windows {
            tables::close_window(window, cx);
        }
    }

    fn writing(
        &mut self,
        number: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorState>> {
        let text = self.written(number)?.text.clone();
        let engine = self.engine();
        let here = window.window_handle().window_id();
        let query = self.now_mut()?.queries.entry(number).or_default();
        if let Some(writing) = query.writing.as_ref().filter(|it| it.window == here) {
            return Some(writing.state.clone());
        }
        let hint = language::text(cx, "database.query.hint");
        let state = cx.new(|cx| editor::new(text, engine, hint, window, cx));
        let _events = cx.subscribe(
            &state,
            move |this, state, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    this.keep(cx, |work| {
                        let mut queries = work.queries.iter_mut();
                        if let Some(one) = queries.find(|one| one.number == number) {
                            one.text = text;
                        }
                    });
                    editor::unmark(&state, cx);
                    this.offer(&state, false, cx);
                }
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.run_query(number, cx),
                _ => {}
            },
        );
        let query = self.now_mut()?.queries.entry(number).or_default();
        query.writing = Some(Writing {
            window: here,
            state: state.clone(),
            _events,
        });
        Some(state)
    }

    /// The keyboard goes back to the text of a query.
    fn write_on(&mut self, number: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.writing(number, window, cx) {
            // Once the menu it comes from is closed.
            window.defer(cx, move |window, cx| {
                state.update(cx, |state, cx| state.focus(window, cx))
            });
        }
    }

    /// What may come next; without the tables, only the words.
    fn offer(&self, state: &Entity<EditorState>, asked: bool, cx: &mut Context<Self>) {
        match self.catalog() {
            Some(catalog) => editor::offer(state, &catalog, asked, cx),
            None => {
                let none = Catalog {
                    engine: self.engine(),
                    version: String::new(),
                    tables: Vec::new(),
                    could_write: false,
                };
                editor::offer(state, &none, asked, cx)
            }
        }
    }

    // ── Running ─────────────────────────────────────────────────────────────

    /// Run what is selected, or else the statement the cursor is in.
    fn run_query(&mut self, number: u32, cx: &mut Context<Self>) {
        let engine = self.engine();
        let open = self.now();
        let writing = open.and_then(|open| open.queries.get(&number)?.writing.as_ref());
        let Some(state) = writing.map(|writing| writing.state.clone()) else {
            return;
        };
        if !self.is_on() {
            self.said = Some(language::text(cx, "database.query.off"));
            return cx.notify();
        }
        if self.now().is_some_and(|open| open.running.is_some()) {
            return;
        }
        let limit = self.written(number).map_or(limit(), |one| one.limit);
        let read = state.read(cx);
        let whole = read.value().to_string();
        let mut range = read.selected_range();
        if range.is_empty() {
            range = complete::statement_at(engine, &whole, read.cursor());
        }
        let cut = &whole[range.clone()];
        let from = range.start + (cut.len() - cut.trim_start().len());
        let text = cut.trim().to_string();
        if text.is_empty() {
            self.said = Some(language::text(cx, "database.query.empty"));
            return cx.notify();
        }
        self.said = None;
        editor::unmark(&state, cx);
        self.keep(cx, |work| work.remember(&text, now()));
        let statement = Statement {
            text,
            from,
            whole,
            limit,
        };
        self.start(Of::Query(number), Some(statement), cx);
    }

    /// Ask for the first rows of the table shown, unless they are here.
    pub(super) fn peek(&mut self, again: bool, cx: &mut Context<Self>) {
        let table = self.work().and_then(|work| work.table.clone());
        let Some(table) = table.filter(|_| self.is_on()) else {
            return;
        };
        let Some(open) = self.now_mut() else { return };
        let here = open.peeked.as_ref().is_some_and(|(of, _)| *of == table);
        if here && !again {
            open.peek_next = false;
            return;
        }
        match open.running.as_ref().map(|running| running.of) {
            None => {
                open.peek_next = false;
                self.start(Of::Table, None, cx)
            }
            // The ones on their way are of another table.
            Some(Of::Table) => {
                open.peek_next = true;
                self.stop(Of::Table, cx);
            }
            Some(Of::Query(_)) => {}
        }
    }

    /// Run a statement, or without one show the table's first rows.
    fn start(&mut self, of: Of, statement: Option<Statement>, cx: &mut Context<Self>) {
        let table = self.work().and_then(|work| work.table.clone());
        let Some(id) = self.id().cloned() else { return };
        let title = match (of, &table) {
            (Of::Query(number), _) => {
                said(cx, "database.query.name", &[("n", &number.to_string())])
            }
            (Of::Table, Some(table)) => table.name.clone(),
            (Of::Table, None) => return,
        };
        let open = self.now().filter(|open| open.running.is_none());
        if open.is_none_or(|open| open.link.is_none()) {
            return;
        }
        let mut sink = None;
        let ask_to = self.ask_to.clone();
        let view = cx.new(|cx| {
            let name = SharedString::from(title.clone());
            let opened = |told| {
                let (table, own) = fill(&title, told);
                sink = Some(own);
                table
            };
            let mut view = TableView::of_result(name, opened, cx);
            view.set_ask_to(ask_to, cx);
            view.set_panel(settings::summary(cx), cx);
            view
        });
        let _events = cx.subscribe(&view, Self::on_rows_event);
        let Some(sink) = sink else { return };
        let run = Arc::<Run>::default();
        let rows = Rows {
            view: Some(view),
            window: None,
            end: None,
            _events: Some(_events),
        };
        let since = cx.background_executor().now();
        let Some(open) = self.now_mut() else { return };
        let Some(link) = &open.link else { return };
        let told = {
            let (run, table) = (run.clone(), table.clone());
            let text = statement
                .as_ref()
                .map(|statement| (statement.text.clone(), statement.limit));
            link.ask(move |database| {
                let (text, limit) = text.unwrap_or_else(|| {
                    let table = table.unwrap_or_default();
                    (database.peek(&table), LIMITS[0])
                });
                let began = Instant::now();
                let (rows, ended) = run.go(sink, |sink| database.run(&text, limit, sink));
                (rows, ended, began.elapsed())
            })
        };
        let _task = {
            let id = id.clone();
            cx.spawn(async move |this, cx| {
                let gone = || {
                    let broke = DbProblem::Other("the driver broke".into());
                    (0, Err(broke), Duration::ZERO)
                };
                let (rows, ended, took) = told.recv().await.unwrap_or_else(|_| gone());
                let _ = this.update(cx, |this, cx| {
                    let limit = statement.as_ref().map_or(LIMITS[0], |it| it.limit);
                    let (cut, problem) = match ended {
                        Ok(ran) => (ran.cut.then_some(limit), None),
                        Err(problem) => (None, Some(problem)),
                    };
                    let end = End {
                        rows,
                        cut,
                        took,
                        problem,
                        at: None,
                    };
                    this.ended(&id, of, end, statement, cx);
                });
            })
        };
        let _ticks = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        open.running = Some(Running {
            of,
            since,
            run,
            _ticks,
            _task,
        });
        let before = match (of, table) {
            (Of::Table, Some(table)) => open.peeked.replace((table, rows)).map(|(_, rows)| rows),
            (Of::Table, None) => None,
            (Of::Query(number), _) => {
                open.history = None;
                open.queries.entry(number).or_default().rows.replace(rows)
            }
        };
        // Those of before go, wherever they are.
        if let Some(window) = before.and_then(|rows| rows.window) {
            tables::close_window(window, cx);
        }
        cx.notify();
    }

    /// Stop what runs, when it is this.
    fn stop(&mut self, of: Of, cx: &mut Context<Self>) {
        let Some(open) = self.now() else { return };
        let running = open.running.as_ref().filter(|running| running.of == of);
        if let (Some(running), Some(link)) = (running, &open.link) {
            link.stop(&running.run);
        }
        cx.notify();
    }

    fn ended(
        &mut self,
        id: &str,
        of: Of,
        mut end: End,
        statement: Option<Statement>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open.get_mut(id) else {
            return;
        };
        open.running = None;
        let next = std::mem::take(&mut open.peek_next);
        if let Some(problem) = end.problem.clone().filter(is_lost) {
            // It says so for all, and those that came stay.
            self.heard_of(id, &problem);
            return cx.notify();
        }
        let rows = match of {
            Of::Table => open.peeked.as_mut().map(|(_, rows)| rows),
            Of::Query(number) => {
                let query = open.queries.get_mut(&number);
                if let (Some(query), Some(statement)) = (&query, &statement) {
                    end.at = place(query, &end, statement, cx);
                }
                query.and_then(|query| query.rows.as_mut())
            }
        };
        if let Some(rows) = rows {
            if end.rows == 0 && end.problem.is_some() {
                (rows.view, rows._events) = (None, None);
                if let Some(window) = rows.window.take() {
                    tables::close_window(window, cx);
                }
            }
            rows.end = Some(end);
        }
        if next && self.id().is_some_and(|now| now == id) && self.section() == Section::Data {
            self.peek(true, cx);
        }
        cx.notify();
    }

    // ── The rows ────────────────────────────────────────────────────────────

    /// The rows that `view` shows, wherever they are.
    fn rows_of(&mut self, view: &Entity<TableView>) -> Option<&mut Rows> {
        let mut all = self.open.values_mut().flat_map(Open::all_rows);
        all.find(|rows| rows.is_of(view))
    }

    fn on_rows_event(
        &mut self,
        view: Entity<TableView>,
        event: &TableEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TableEvent::Ask(text) => cx.emit(DatabaseEvent::Ask(text.clone())),
            TableEvent::Panel(open) => settings::keep_summary(*open, cx),
            TableEvent::ToWindow => self.rows_to_window(view, cx),
            TableEvent::ToPane => {
                if let Some(window) = self.rows_of(&view).and_then(|rows| rows.window) {
                    tables::close_window(window, cx);
                }
            }
            TableEvent::AsText => {}
        }
    }

    fn rows_to_window(&mut self, view: Entity<TableView>, cx: &mut Context<Self>) {
        view.update(cx, |view, cx| view.set_place(tables::Place::Window, cx));
        cx.notify();
        let this = cx.weak_entity();
        // The one it was asked from is in front.
        cx.defer(move |cx| {
            let Some(main) = cx.active_window() else {
                return;
            };
            let (made, gone, back) = (this.clone(), this.clone(), view.clone());
            let opened = {
                let view = view.clone();
                move |own: AnyWindowHandle, cx: &mut App| {
                    let wanted = made.update(cx, |this, _| {
                        let rows = this.rows_of(&view);
                        rows.map(|rows| rows.window = Some(own)).is_some()
                    });
                    if !wanted.unwrap_or(false) {
                        tables::close_window(own, cx);
                    }
                }
            };
            let closed = {
                let view = view.clone();
                move |_: WindowId, cx: &mut App| {
                    view.update(cx, |view, cx| view.set_place(tables::Place::Pane, cx));
                    let _ = gone.update(cx, |this, cx| {
                        if let Some(rows) = this.rows_of(&view) {
                            rows.window = None;
                        }
                        cx.notify();
                    });
                }
            };
            let opening = main.update(cx, |_, window, cx| {
                tables::open_window(view.clone(), window, opened, closed, cx)
            });
            let Ok(opening) = opening else { return };
            cx.spawn(async move |cx| {
                if opening.await.is_err() {
                    cx.update(|cx| {
                        back.update(cx, |view, cx| view.set_place(tables::Place::Pane, cx));
                    });
                }
            })
            .detach();
        });
    }

    // ── Drawn ───────────────────────────────────────────────────────────────

    pub(super) fn render_query(
        &mut self,
        number: u32,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Some(state) = self.writing(number, window, cx) else {
            return div().into_any_element();
        };
        let open = self.now();
        let history = open.is_some_and(|open| open.history.is_some());
        let rows = open.and_then(|open| open.queries.get(&number)?.rows.as_ref());
        let below = history || rows.is_some_and(|rows| rows.view.is_some());
        let editor = div()
            .debug_selector(|| "database-editor".into())
            .w_full()
            .min_h(rems(EDITOR_LEAST / 16.))
            .map(|d| match below {
                true => d.h(relative(EDITOR)).flex_none(),
                false => d.flex_1(),
            })
            .bg(ui::well())
            .capture_key_down(cx.listener({
                let state = state.clone();
                move |this, event: &KeyDownEvent, _, cx| {
                    let pressed = &event.keystroke;
                    if pressed.key == "space" && pressed.modifiers.control {
                        cx.stop_propagation();
                        this.offer(&state, true, cx);
                    }
                }
            }))
            // The kit's menu only knows Enter.
            .capture_action({
                let state = state.clone();
                move |_: &IndentInline, window, cx| {
                    if editor::accept(&state, window, cx) {
                        cx.stop_propagation();
                    }
                }
            })
            .child(
                Editor::new(&state)
                    .appearance(false)
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(12.5))
                    .aria_label(language::text(cx, "database.query.editor"))
                    .size_full(),
            );
        let end = rows.and_then(|rows| rows.end.as_ref());
        let problem = end.and_then(|end| {
            let problem = end.problem.as_ref().filter(|it| !is_stopped(it))?;
            let at = end.at.map(|(line, column)| {
                let (line, column) = (line.to_string(), column.to_string());
                let place = [("line", line.as_str()), ("column", column.as_str())];
                said(cx, "database.query.at", &place)
            });
            let card = problem_card(problem, at, cx);
            Some(div().flex_none().px_3().pb_2().child(card))
        });
        let bar = self.render_query_bar(number, fit, cx);
        let rows = match history {
            true => Some(self.render_history(window, cx).into_any_element()),
            false => self.render_rows(Of::Query(number), cx),
        };
        v_flex()
            .size_full()
            .min_h_0()
            .child(editor)
            .child(bar)
            .children(problem)
            .children(rows.map(|rows| {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .border_t_1()
                    .border_color(ui::border())
                    .child(rows)
            }))
            .into_any_element()
    }

    fn render_query_bar(
        &self,
        number: u32,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let of = Of::Query(number);
        let running = self.now().and_then(|open| open.running.as_ref());
        let own = running.is_some_and(|running| running.of == of);
        let run = (!own).then(|| {
            let label = language::text(cx, "database.query.run");
            let keys = ui::shortcut("↵");
            action("database-run", Some(IconName::Play), label.clone())
                .primary()
                .tooltip(format!("{label} ({keys})"))
                .disabled(running.is_some() || !self.is_on())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.write_on(number, window, cx);
                    this.run_query(number, cx)
                }))
        });
        let stop = own.then(|| self.render_stop(of, cx));
        let limit = self.written(number).map_or(limit(), |one| one.limit);
        let limits = self.render_limit(number, limit, cx);
        let label = language::text(cx, "database.history");
        let shown = self.now().is_some_and(|open| open.history.is_some());
        let history = match fit.tiny {
            true => icon_action("database-history", IconName::RotateCcwClock, label),
            false => action("database-history", Some(IconName::RotateCcwClock), label),
        };
        let history = gpui_kit::component::Selectable::selected(history, shown).on_click(
            cx.listener(|this, _, _, cx| {
                if let Some(open) = this.now_mut() {
                    open.history = match open.history.take() {
                        Some(_) => None,
                        None => Some(History {
                            search: None,
                            query: String::new(),
                        }),
                    };
                }
                cx.notify();
            }),
        );
        let rows = self
            .now()
            .and_then(|open| open.queries.get(&number)?.rows.as_ref());
        h_flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .px_3()
            .py_2()
            .children(run)
            .children(stop)
            .child(limits)
            .child(history)
            .child(div().flex_1())
            .children(self.render_end(rows, cx))
    }

    /// Stop, and how long it takes already.
    fn render_stop(&self, of: Of, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let running = self.now().and_then(|open| open.running.as_ref());
        let (since, stopping) = running.map_or((None, false), |running| {
            (Some(running.since), running.run.is_stopped())
        });
        let now = cx.background_executor().now();
        let seconds = since.map_or(0, |since| (now - since).as_secs());
        let text = match stopping {
            true => language::text(cx, "database.query.stopping"),
            false => {
                let time = match seconds {
                    0..60 => format!("{seconds}\u{a0}s"),
                    _ => time_said(Duration::from_secs(seconds), cx),
                };
                said(cx, "database.query.running", &[("time", &time)])
            }
        };
        h_flex()
            .flex_none()
            .gap_2()
            .child(
                action(
                    "database-stop",
                    Some(IconName::Square),
                    language::text(cx, "database.query.stop"),
                )
                .disabled(stopping)
                .on_click(cx.listener(move |this, _, window, cx| {
                    // Its button goes: the keyboard stays on the screen.
                    match of {
                        Of::Query(number) => this.write_on(number, window, cx),
                        Of::Table => window.focus(&this.focus, cx),
                    }
                    this.stop(of, cx)
                })),
            )
            .child(Spinner::new().xsmall())
            .child(quiet("database-running", text))
    }

    /// How the last one ended.
    fn render_end(&self, rows: Option<&Rows>, cx: &App) -> Option<AnyElement> {
        let end = rows?.end.as_ref()?;
        let came = rows_said(end.rows, cx);
        if let Some(problem) = &end.problem {
            if !is_stopped(problem) {
                return None;
            }
            let mut text = language::text(cx, "database.query.stopped");
            if end.rows > 0 {
                text += " ";
                text += &said(cx, "database.query.stopped.rows", &[("rows", &came)]);
            }
            return Some(quiet("database-ended", text).into_any_element());
        }
        let time = time_said(end.took, cx);
        let values = [("rows", came.as_str()), ("time", time.as_str())];
        let mut text = said(cx, "database.query.ended", &values);
        let cut = end.cut.map(|limit| {
            if end.rows < limit as u64 {
                // What they take up cut them before the limit did.
                return language::text(cx, "database.query.cut_size");
            }
            let n = figures(cx).count(limit as u64);
            said(cx, "database.query.cut", &[("n", &n)])
        });
        if let Some(cut) = &cut {
            text = format!("{text} {cut}");
        }
        let color = if cut.is_some() {
            ui::warning()
        } else {
            ui::muted()
        };
        let said = quiet("database-ended", text).text_color(color);
        Some(said.into_any_element())
    }

    /// That a table has more rows than the first ones, which are all there is
    /// to search and to filter in.
    fn render_first(&self, end: &End, cx: &App) -> Option<AnyElement> {
        if end.problem.is_some() || end.rows < PEEK as u64 {
            return None;
        }
        let n = figures(cx).count(end.rows);
        let time = time_said(end.took, cx);
        let known = self.table().and_then(|table| table.rows);
        let text = match known.filter(|rows| *rows > end.rows) {
            Some(rows) => {
                let all = about_rows(rows, cx);
                let values = [("n", n.as_str()), ("rows", &all), ("time", &time)];
                said(cx, "database.data.first_of", &values)
            }
            None => said(cx, "database.data.first", &[("n", &n), ("time", &time)]),
        };
        let said = quiet("database-ended", text).text_color(ui::warning());
        Some(said.into_any_element())
    }

    fn render_limit(
        &self,
        number: u32,
        now: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let options = LIMITS.map(|n| {
            let rows = rows_said(n as u64, cx);
            (n, said(cx, "database.query.limit", &[("rows", &rows)]))
        });
        let label = said(
            cx,
            "database.query.limit",
            &[("rows", &rows_said(now as u64, cx))],
        );
        let view = cx.weak_entity();
        action("database-limit", None, label)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                options.iter().fold(menu, |menu, (n, label)| {
                    let (n, label, view) = (*n, label.clone(), view.clone());
                    let item = PopupMenuItem::element(move |_, _| {
                        div()
                            .debug_selector(move || format!("database-limit-{n}"))
                            .child(label.clone())
                    });
                    menu.item(item.checked(n == now).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.write_on(number, window, cx);
                            this.keep(cx, |work| {
                                let mut queries = work.queries.iter_mut();
                                if let Some(one) = queries.find(|one| one.number == number) {
                                    one.limit = n;
                                }
                            })
                        });
                    }))
                })
            })
    }

    /// The rows of the last run: here, or the way to bring them back.
    fn render_rows(&self, of: Of, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.now()?;
        let rows = match of {
            Of::Table => open.peeked.as_ref().map(|(_, rows)| rows),
            Of::Query(number) => open.queries.get(&number)?.rows.as_ref(),
        };
        let view = rows?.view.clone()?;
        if view.read(cx).place() == tables::Place::Pane {
            return Some(view.into_any_element());
        }
        let away = language::text(cx, "database.result.away");
        let back = language::text(cx, "database.result.back");
        Some(
            instead("database-result-away", IconName::PictureInPicture2, away)
                .child(
                    action("database-result-back", Some(IconName::Columns2), back).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(window) = this.rows_of(&view).and_then(|rows| rows.window) {
                                tables::close_window(window, cx);
                            }
                        }),
                    ),
                )
                .into_any_element(),
        )
    }

    /// The first rows of the table shown.
    pub(super) fn render_data(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(table) = self.table().map(|table| table.id.clone()) else {
            let text = language::text(cx, "database.structure.choose");
            return instead("database-data-none", IconName::Table, text).into_any_element();
        };
        let open = self.now();
        let peeked = open.and_then(|open| open.peeked.as_ref());
        let own = peeked.filter(|(of, _)| *of == table);
        let running = open.and_then(|open| open.running.as_ref());
        let (mine, busy) = (
            running.is_some_and(|running| running.of == Of::Table),
            running.is_some(),
        );
        let stop = mine.then(|| self.render_stop(Of::Table, cx));
        let problem = own.and_then(|(_, rows)| rows.end.as_ref()?.problem.as_ref());
        let problem = problem.filter(|problem| !is_stopped(problem));
        let problem = problem.map(|problem| problem_card(problem, None, cx));
        let again = (!mine).then(|| {
            let label = match own.is_some() {
                true => language::text(cx, "database.data.again"),
                false => language::text(cx, "database.data.see"),
            };
            action("database-data-again", Some(IconName::RefreshCw), label)
                .disabled(busy || !self.is_on())
                .on_click(cx.listener(|this, _, _, cx| this.peek(true, cx)))
        });
        let waits = (busy && !mine).then(|| {
            quiet(
                "database-data-waits",
                language::text(cx, "database.data.waits"),
            )
        });
        let end = own.and_then(|(_, rows)| {
            let first = self.render_first(rows.end.as_ref()?, cx);
            first.or_else(|| self.render_end(Some(rows), cx))
        });
        let rows = own.is_some().then(|| self.render_rows(Of::Table, cx));
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .gap_x_2()
                    .gap_y_1()
                    .px_3()
                    .py_2()
                    .child(
                        code(table.name.clone())
                            .id("database-table-name")
                            .debug_selector(|| "database-table-name".into())
                            .role(Role::Heading)
                            .aria_label(table.name.clone())
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .children(stop)
                    .children(again)
                    .children(waits)
                    .child(div().flex_1())
                    .children(end),
            )
            .children(problem.map(|problem| div().flex_none().px_3().pb_2().child(problem)))
            .children(rows.flatten().map(|rows| {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .border_t_1()
                    .border_color(ui::border())
                    .child(rows)
            }))
            .into_any_element()
    }

    // ── History ─────────────────────────────────────────────────────────────

    /// Put a past text where one can go on from it: in the query shown when
    /// it is empty, else in one of its own.
    fn take_past(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let number = match self.section() {
            Section::Query(number) => Some(number),
            _ => None,
        };
        let empty = |one: &&Written| one.text.trim().is_empty();
        let here = number.and_then(|number| self.written(number)).filter(empty);
        let Some(number) = here.map(|one| one.number) else {
            return self.new_query(Some(text), window, cx);
        };
        self.keep(cx, |work| {
            let mut queries = work.queries.iter_mut();
            if let Some(one) = queries.find(|one| one.number == number) {
                one.text = text.clone();
            }
        });
        if let Some(state) = self.writing(number, window, cx) {
            state.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        if let Some(open) = self.now_mut() {
            open.history = None;
        }
        cx.notify();
    }

    fn history_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let hint = language::text(cx, "database.history.search").into();
        let (mut known, mut now) = (None, String::new());
        if let Some(history) = self.now_mut().and_then(|open| open.history.as_mut()) {
            known = history.search.take();
            now = history.query.clone();
        }
        let typed = |this: &mut Self, value: String, event: &InputEvent, cx: &mut Context<Self>| {
            let history = this.now_mut().and_then(|open| open.history.as_mut());
            if let (InputEvent::Change, Some(history)) = (event, history) {
                history.query = value;
                cx.notify();
            }
        };
        let input = Self::field(&mut known, hint, &now, false, typed, window, cx);
        if let Some(history) = self.now_mut().and_then(|open| open.history.as_mut()) {
            history.search = known;
        }
        input
    }

    fn render_history(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let input = self.history_search(window, cx);
        let history = self.now().and_then(|open| open.history.as_ref());
        let query = history.map(|history| history.query.clone());
        let past = self
            .work()
            .map(|work| work.past(&query.unwrap_or_default()));
        let past: Vec<String> = past
            .unwrap_or_default()
            .into_iter()
            .map(|past| past.text.clone())
            .collect();
        let none = past.is_empty().then(|| {
            div()
                .p_3()
                .text_size(rems(13. / 16.))
                .text_color(ui::muted())
                .child(language::text(cx, "database.history.none"))
        });
        let rows = past.into_iter().enumerate().map(|(at, text)| {
            let id = SharedString::from(format!("database-past-{at}"));
            let selector = id.clone();
            let shown = text.split_whitespace().collect::<Vec<_>>().join(" ");
            ui::tab_stop(
                h_flex()
                    .id(id)
                    .debug_selector(move || selector.to_string())
                    .role(Role::Button)
                    .aria_label(shown.clone())
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_1p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(transparent_black())
                    .cursor_pointer()
                    .hover(|d| d.bg(ui::surface_hover()))
                    .child(code(shown))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.take_past(text.clone(), window, cx)
                    })),
            )
            .test_support()
        });
        let label = language::text(cx, "database.history.search");
        v_flex()
            .id("database-history-list")
            .role(Role::Group)
            .aria_label(language::text(cx, "database.history"))
            .size_full()
            .min_h_0()
            .child(
                div().flex_none().p_2().child(
                    ui::field()
                        .debug_selector(|| "database-history-search".into())
                        .h(rems(30. / 16.))
                        .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
                        .child(
                            Input::new(&input)
                                .appearance(false)
                                .small()
                                .aria_label(label),
                        ),
                ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    div().size_full().scroll_y().child(
                        v_flex()
                            .w_full()
                            .px_2()
                            .pb_2()
                            .children(none)
                            .children(rows),
                    ),
                ),
            )
    }

    // ── Its tabs ────────────────────────────────────────────────────────────

    pub(super) fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let now = self.section();
        let fixed = [
            (
                Section::Structure,
                "database-tab-structure",
                language::text(cx, "database.tab.structure"),
            ),
            (
                Section::Data,
                "database-tab-data",
                language::text(cx, "database.tab.data"),
            ),
            (
                Section::Diagram,
                "database-tab-diagram",
                language::text(cx, "database.tab.diagram"),
            ),
        ];
        let mut tabs: Vec<AnyElement> = fixed
            .into_iter()
            .map(|(section, id, label)| {
                self.render_tab(section, id.into(), label, now, cx)
                    .into_any_element()
            })
            .collect();
        for one in self.work().map_or(&[][..], |work| &work.queries) {
            let number = one.number;
            let label = said(cx, "database.query.name", &[("n", &number.to_string())]);
            let close = said(cx, "database.query.close", &[("name", &label)]);
            let id = SharedString::from(format!("database-tab-query-{number}"));
            let tab = self.render_tab(Section::Query(number), id, label, now, cx);
            let away = SharedString::from(format!("database-query-close-{number}"));
            let selector = away.clone();
            let away = ui::tab_stop(
                crate::shared::button::ActionButton::new(away)
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::X))
                    .tooltip(close)
                    .debug_selector(move || selector.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| this.close_query(number, cx))),
            );
            let both = h_flex().flex_none().child(tab).child(away);
            tabs.push(both.into_any_element());
        }
        let new = icon_action(
            "database-query-new",
            IconName::Plus,
            language::text(cx, "database.query.new"),
        )
        .ghost()
        .on_click(cx.listener(|this, _, window, cx| this.new_query(None, window, cx)));
        h_flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(ui::border())
            .child(
                h_flex()
                    .id("database-tabs")
                    .role(Role::TabList)
                    .aria_label(language::text(cx, "database.tabs"))
                    .min_w_0()
                    .gap_1()
                    .track_scroll(&self.tabs)
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(new)
    }

    fn render_tab(
        &self,
        section: Section,
        id: SharedString,
        label: String,
        now: Section,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let on = section == now;
        let selector = id.clone();
        let running = self.now().and_then(|open| open.running.as_ref());
        let runs = running.is_some_and(|running| match (running.of, section) {
            (Of::Table, Section::Data) => true,
            (Of::Query(own), Section::Query(number)) => own == number,
            _ => false,
        });
        ui::tab_stop(
            h_flex()
                .id(id)
                .debug_selector(move || selector.to_string())
                .role(Role::Tab)
                .aria_label(label.clone())
                .aria_selected(on)
                .flex_none()
                .h(rems(28. / 16.))
                .gap_1p5()
                .px_2p5()
                .rounded_md()
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .text_size(rems(13. / 16.))
                .whitespace_nowrap()
                .map(|d| match on {
                    true => d.bg(ui::raised()).text_color(ui::fg()),
                    false => d
                        .text_color(ui::muted())
                        .hover(|d| d.bg(ui::surface_hover())),
                })
                .when(runs, |d| d.child(Spinner::new().xsmall()))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.go(section, cx);
                    match section {
                        Section::Query(number) => this.write_on(number, window, cx),
                        Section::Diagram => this.look_at_diagram(window, cx),
                        _ => {}
                    }
                })),
        )
        .test_support()
    }
}

fn is_stopped(problem: &DbProblem) -> bool {
    *problem == DbProblem::Cancelled
}

fn is_lost(problem: &DbProblem) -> bool {
    matches!(problem, DbProblem::Lost(_))
}

/// Where in its text an error is, marking it there while the text is the one
/// that ran.
fn place(query: &Query, end: &End, statement: &Statement, cx: &mut App) -> Option<(usize, usize)> {
    let (said, at) = match &end.problem {
        Some(DbProblem::Query { said, at: Some(at) }) => (said, at),
        Some(DbProblem::Json { so, at: Some(at) }) => (so, at),
        _ => return None,
    };
    let text = &statement.whole;
    let from = statement.from + (*at).min(statement.text.len());
    let word = complete::word_from(&text[..statement.from + statement.text.len()], from);
    let state = query.writing.as_ref().map(|writing| writing.state.clone());
    if let Some(state) = state.filter(|state| state.read(cx).value() == text.as_str()) {
        editor::mark(&state, word.clone(), said, cx);
    }
    Some(complete::line_and_column(text, word.start))
}

/// A line that says how something goes.
fn quiet(id: &'static str, text: String) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Status)
        .aria_label(text.clone())
        .min_w_0()
        .text_xs()
        .text_color(ui::muted())
        .child(text)
}

#[cfg(test)]
fn shown(view: &DatabaseView) -> Option<&Entity<EditorState>> {
    let Section::Query(number) = view.section() else {
        return None;
    };
    let writing = view.now()?.queries.get(&number)?.writing.as_ref()?;
    Some(&writing.state)
}

/// What the shown query has written.
#[cfg(test)]
pub(in crate::features::database) fn editor_text(view: &DatabaseView, cx: &App) -> String {
    shown(view).map_or(String::new(), |state| state.read(cx).value().to_string())
}

/// The words marked in it.
#[cfg(test)]
pub(in crate::features::database) fn marks(view: &DatabaseView, cx: &App) -> Vec<String> {
    let Some(state) = shown(view) else {
        return Vec::new();
    };
    let state = state.read(cx);
    let text = state.value();
    let marks = state.diagnostics().into_iter().flat_map(|all| all.iter());
    marks
        .map(|mark| text[mark.range.clone()].to_string())
        .collect()
}

/// What its menu offers now.
#[cfg(test)]
pub(in crate::features::database) fn offered(view: &DatabaseView, cx: &App) -> Vec<String> {
    let Some(state) = shown(view) else {
        return Vec::new();
    };
    let menu = state.read(cx).completion_menu_state();
    let items = menu.items.iter().filter(|_| menu.open);
    items.map(|item| item.label.clone()).collect()
}
