//! The viewer drawn in a headless window over rows that exist only here,
//! driven by clicks and keys as a person would; [`Fake`] stands for the
//! engine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gentle_core::table_ask::day_number;
use gentle_core::table_query::{
    Bar, Cell, Column, Filter, Groups, Kind, Measure, Meta, Problem, Progress, Query, Row, Shape,
    Source, Summary,
};
use gpui_kit::{
    AppContext as _, Bounds, Entity, InputEvent as _, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px,
    size,
};

use super::{TableData, TableEvent, TableView, Told};
use crate::shared::language;

mod asking;
mod bar;
mod grid;
mod joined;
mod layout;
mod panel;
mod states;

/// What was asked of the rows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Asked {
    Rows(Query, u64, usize),
    Count(Query),
    Summary(Query, usize),
    Groups(Query, usize, Measure),
    Values(usize),
    Export(Query, PathBuf),
    Cancel,
    Resume,
}

/// A table that exists only here: how its rows are, and what was asked of it.
pub(crate) struct Fake {
    pub columns: Mutex<Vec<Column>>,
    pub total: u64,
    row: fn(u64) -> [&'static str; 4],
    told: Mutex<Option<Told>>,
    pub asked: Mutex<Vec<Asked>>,
    /// What the next question gives, instead of its answer.
    pub fails: Mutex<Option<Problem>>,
    pub changed: Mutex<bool>,
    pub read: Mutex<Meta>,
    /// What it was opened with, each time.
    pub sources: Mutex<Vec<Source>>,
}

fn column(name: &str, kind: Kind) -> Column {
    let name = name.into();
    Column { name, kind }
}

/// A note that never fits in its column.
pub(crate) const LONG: &str = "Dejar en portería si no contesta; el telefonillo no funciona y hay \
                               que llamar al móvil antes de subir, siempre después de las cinco";

/// The artboard's orders, a few.
fn order(at: u64) -> [&'static str; 4] {
    [
        ["PED-1", "2026-10-03", "65,16", "España"],
        ["PED-2", "2026-01-18", "69,94", "Portugal"],
        ["PED-3", "2026-07-07", "122,66", "España"],
        [LONG, "2026-01-06", "", "Francia"],
        ["PED-5", "2026-03-15", "260,87", "España"],
        ["PED-6", "2026-11-17", "100,27", ""],
    ][at as usize]
}

fn huge(at: u64) -> [&'static str; 4] {
    order(at % 6)
}

fn number(cell: &Cell) -> Option<f64> {
    cell.as_ref()?.replace(',', ".").parse().ok()
}

fn holds(filter: &Filter, row: &Row) -> bool {
    let cell = &row.cells[filter.column()];
    match filter {
        Filter::Contains { text, .. } => cell
            .as_ref()
            .is_some_and(|cell| cell.to_lowercase().contains(&text.to_lowercase())),
        Filter::Numbers { from, to, .. } => number(cell)
            .is_some_and(|n| from.is_none_or(|from| n >= from) && to.is_none_or(|to| n <= to)),
        Filter::Dates { from, to, .. } => cell.as_ref().is_some_and(|day| {
            from.as_ref().is_none_or(|from| day >= from) && to.as_ref().is_none_or(|to| day <= to)
        }),
        Filter::OneOf { values, .. } => values.contains(cell),
        Filter::Empty { .. } => cell.is_none(),
    }
}

impl Fake {
    pub fn new() -> Arc<Self> {
        Self::with(6, order)
    }

    fn with(total: u64, row: fn(u64) -> [&'static str; 4]) -> Arc<Self> {
        let columns = vec![
            column("Pedido", Kind::Text),
            column("Fecha", Kind::Date),
            column("Total", Kind::Number),
            column("País", Kind::List),
        ];
        Arc::new(Self {
            read: Mutex::new(Meta {
                title: "pedidos-2026.csv".into(),
                path: Some(file()),
                size: Some(224_395_264),
                columns: columns.clone(),
                rows: total,
                unread: Vec::new(),
                unread_total: 0,
            }),
            columns: Mutex::new(columns),
            total,
            row,
            told: Mutex::default(),
            asked: Mutex::default(),
            fails: Mutex::default(),
            changed: Mutex::default(),
            sources: Mutex::default(),
        })
    }

    /// What opens it in the place of the engine.
    pub fn door(self: &Arc<Self>) -> impl Fn(Source, Told) -> Arc<dyn TableData> + use<> {
        let fake = self.clone();
        move |source, told| {
            fake.sources.lock().unwrap().push(source);
            *fake.told.lock().unwrap() = Some(told);
            fake.clone()
        }
    }

    /// The last one opened is read whole.
    pub fn read(&self) {
        self.tell(self.first());
        self.tell(Progress::Ready(self.meta()));
    }

    /// A million rows.
    pub fn huge() -> Arc<Self> {
        Self::with(1_000_000, huge)
    }

    fn row(&self, at: u64) -> Row {
        let cell = |cell: &str| (!cell.is_empty()).then(|| cell.to_string());
        Row {
            number: at + 1,
            cells: (self.row)(at).map(cell).into(),
        }
    }

    fn left(&self, query: &Query) -> Vec<Row> {
        assert!(self.total < 1_000, "too many to go one by one");
        let search = query.search.to_lowercase();
        let mut rows: Vec<Row> = (0..self.total).map(|at| self.row(at)).collect();
        rows.retain(|row| {
            let mut cells = row.cells.iter().flatten();
            query.filters.iter().all(|filter| holds(filter, row))
                && (search.is_empty() || cells.any(|cell| cell.to_lowercase().contains(&search)))
        });
        if let Some(sort) = query.sort {
            rows.sort_by(|a, b| {
                let (a, b) = (&a.cells[sort.column], &b.cells[sort.column]);
                let order = match (number(a), number(b)) {
                    (Some(a), Some(b)) => a.total_cmp(&b),
                    _ => a.cmp(b),
                };
                let order = if sort.descending {
                    order.reverse()
                } else {
                    order
                };
                a.is_none().cmp(&b.is_none()).then(order)
            });
        }
        rows
    }

    pub fn meta(&self) -> Meta {
        self.read.lock().unwrap().clone()
    }

    pub fn tell(&self, progress: Progress) {
        self.told.lock().unwrap().as_ref().expect("opened")(progress);
    }

    /// The first rows, before it is read whole.
    pub fn first(&self) -> Progress {
        Progress::First {
            columns: self.columns.lock().unwrap().clone(),
            rows: (0..self.total.min(200)).map(|at| self.row(at)).collect(),
        }
    }

    fn note(&self, asked: Asked) -> Result<(), Problem> {
        self.asked.lock().unwrap().push(asked);
        self.fails.lock().unwrap().take().map_or(Ok(()), Err)
    }

    /// What was asked since the last time this was.
    pub fn asked(&self) -> Vec<Asked> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }

    /// The rows asked for since then: from which, and how many.
    pub fn rows_asked(&self) -> Vec<(u64, usize)> {
        let rows = |asked| match asked {
            Asked::Rows(_, first, count) => Some((first, count)),
            _ => None,
        };
        self.asked().into_iter().filter_map(rows).collect()
    }
}

impl TableData for Fake {
    fn cancel(&self) {
        let _ = self.note(Asked::Cancel);
    }

    fn resume(&self) {
        let _ = self.note(Asked::Resume);
    }

    fn rows(&self, query: &Query, first: u64, count: usize) -> Result<Vec<Row>, Problem> {
        self.note(Asked::Rows(query.clone(), first, count))?;
        if *query == Query::default() {
            let last = self.total.min(first + count as u64);
            return Ok((first..last).map(|at| self.row(at)).collect());
        }
        let left = self.left(query).into_iter();
        Ok(left.skip(first as usize).take(count).collect())
    }

    fn count(&self, query: &Query) -> Result<u64, Problem> {
        self.note(Asked::Count(query.clone()))?;
        Ok(self.left(query).len() as u64)
    }

    fn summary(&self, query: &Query, column: usize) -> Result<Summary, Problem> {
        self.note(Asked::Summary(query.clone(), column))?;
        let rows = self.left(query);
        let cells: Vec<Cell> = rows.iter().map(|row| row.cells[column].clone()).collect();
        let mut times: BTreeMap<&String, u64> = BTreeMap::new();
        cells
            .iter()
            .flatten()
            .for_each(|cell| *times.entry(cell).or_default() += 1);
        let kind = self.columns.lock().unwrap()[column].kind;
        let mut order: Vec<&String> = times.keys().copied().collect();
        if kind == Kind::Number {
            order.sort_by(|a, b| {
                let of = |cell: &String| number(&Some(cell.clone())).unwrap();
                of(a).total_cmp(&of(b))
            });
        }
        let ends = matches!(kind, Kind::Number | Kind::Date);
        let numbers: Vec<f64> = cells.iter().filter_map(number).collect();
        let shape = if kind == Kind::Date {
            let day = |day: &str| day_number(day).unwrap() as f64;
            let halves = [("2026-01-01", "2026-07-01"), ("2026-07-01", "2026-12-31")];
            let bars = halves.map(|(from, to)| Bar {
                from: day(from),
                to: day(to),
                count: cells
                    .iter()
                    .flatten()
                    .filter(|cell| (from..to).contains(&cell.as_str()))
                    .count() as u64,
            });
            Shape::Bars(bars.into())
        } else if kind == Kind::Number {
            let bars = [(0., 100.), (100., 200.), (200., 300.)];
            let bars = bars.map(|(from, to)| Bar {
                from,
                to,
                count: numbers.iter().filter(|n| (from..to).contains(*n)).count() as u64,
            });
            Shape::Bars(bars.into())
        } else {
            let mut values: Vec<(Cell, u64)> = times
                .iter()
                .map(|(cell, n)| (Some((*cell).clone()), *n))
                .collect();
            values.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            Shape::Values(values)
        };
        Ok(Summary {
            empty: cells.iter().filter(|cell| cell.is_none()).count() as u64,
            different: times.len() as u64,
            least: order.first().filter(|_| ends).map(|cell| (*cell).clone()),
            most: order.last().filter(|_| ends).map(|cell| (*cell).clone()),
            average: (kind == Kind::Number && !numbers.is_empty())
                .then(|| numbers.iter().sum::<f64>() / numbers.len() as f64),
            shape,
        })
    }

    fn groups(
        &self,
        query: &Query,
        by: usize,
        measure: Measure,
        limit: usize,
    ) -> Result<Groups, Problem> {
        self.note(Asked::Groups(query.clone(), by, measure))?;
        let mut groups: BTreeMap<Cell, Vec<Row>> = BTreeMap::new();
        let kind = self.columns.lock().unwrap()[by].kind;
        for row in self.left(query) {
            // Days go by months.
            let cell = row.cells[by].clone();
            let cell = match kind {
                Kind::Date => cell.map(|day| day[..7].to_string()),
                _ => cell,
            };
            groups.entry(cell).or_default().push(row);
        }
        let worked = |rows: Vec<Row>| {
            let of = |column: usize| -> Vec<f64> {
                rows.iter()
                    .filter_map(|row| number(&row.cells[column]))
                    .collect()
            };
            match measure {
                Measure::Count => rows.len() as f64,
                Measure::Sum(column) => of(column).iter().sum(),
                Measure::Average(column) => {
                    of(column).iter().sum::<f64>() / of(column).len().max(1) as f64
                }
            }
        };
        let mut rows: Vec<(Cell, f64)> = groups
            .into_iter()
            .map(|(cell, rows)| (cell, worked(rows)))
            .collect();
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        let total = rows.len() as u64;
        rows.truncate(limit);
        Ok(Groups { rows, total })
    }

    fn values(&self, column: usize, limit: usize) -> Result<Vec<(Cell, u64)>, Problem> {
        self.note(Asked::Values(column))?;
        let mut times: BTreeMap<Cell, u64> = BTreeMap::new();
        for row in self.left(&Query::default()) {
            *times.entry(row.cells[column].clone()).or_default() += 1;
        }
        let mut values: Vec<(Cell, u64)> = times.into_iter().collect();
        values.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        values.truncate(limit);
        Ok(values)
    }

    fn export(&self, query: &Query, to: &Path) -> Result<u64, Problem> {
        self.note(Asked::Export(query.clone(), to.into()))?;
        Ok(self.left(query).len() as u64)
    }

    fn changed(&self) -> bool {
        *self.changed.lock().unwrap()
    }
}

/// What it stands for is never read.
fn file() -> PathBuf {
    let home = dirs::home_dir().expect("a home");
    home.join("tienda").join("pedidos-2026.csv")
}

struct Screen {
    fake: Arc<Fake>,
    view: Entity<TableView>,
    /// What it asked of whoever holds it.
    heard: Arc<Mutex<Vec<TableEvent>>>,
    cx: VisualTestContext,
}

/// A small table, read.
fn screen(cx: &mut TestAppContext) -> Screen {
    read(Fake::new(), cx)
}

fn read(fake: Arc<Fake>, cx: &mut TestAppContext) -> Screen {
    let mut s = opened(fake, cx);
    s.fake.read();
    s.settle();
    s
}

/// One that said nothing yet.
fn opened(fake: Arc<Fake>, cx: &mut TestAppContext) -> Screen {
    opened_from(Source::File(file()), fake, cx)
}

fn opened_from(source: Source, fake: Arc<Fake>, cx: &mut TestAppContext) -> Screen {
    let door = fake.door();
    opened_with(source, door, fake, cx)
}

/// Its rows given by what `open` returns.
fn opened_with(
    source: Source,
    open: impl FnOnce(Source, Told) -> Arc<dyn TableData> + 'static,
    fake: Arc<Fake>,
    cx: &mut TestAppContext,
) -> Screen {
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        crate::shared::themes::init(cx);
        cx.set_reduce_motion(true);
        language::use_for_test("es", cx);
    });
    let opening = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, move |_, cx| {
            cx.new(|cx| TableView::new(source, open, cx))
        })
    });
    let (window, view) = cx.foreground_executor().block_test(opening).unwrap();
    let mut cx = VisualTestContext::from_window(window, cx);
    let heard: Arc<Mutex<Vec<TableEvent>>> = Arc::default();
    let hears = heard.clone();
    cx.update(|window, cx| {
        window.activate_window();
        cx.subscribe(&view, move |_, event: &TableEvent, _| {
            hears.lock().unwrap().push(event.clone())
        })
        .detach();
    });
    let mut screen = Screen {
        fake,
        view,
        heard,
        cx,
    };
    screen.width(1100.);
    screen
}

/// A name that lives as long as the tests: `debug_bounds` asks for it.
fn name(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

impl Screen {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
        self.cx.run_until_parked();
    }

    fn width(&mut self, width: f32) {
        self.cx.simulate_resize(size(px(width), px(800.)));
        self.settle();
    }

    fn zoom(&mut self, percent: u16) {
        let cx = &mut self.cx;
        cx.update(|_, cx| crate::shared::themes::set_interface_size(percent, cx));
        self.settle();
    }

    fn bounds(&mut self, what: &str) -> Option<Bounds<Pixels>> {
        self.settle();
        self.cx.debug_bounds(name(what))
    }

    fn at(&mut self, what: &str) -> Bounds<Pixels> {
        self.bounds(what)
            .unwrap_or_else(|| panic!("{what} isn't drawn"))
    }

    fn shows(&mut self, what: &str) -> bool {
        self.bounds(what).is_some()
    }

    fn click(&mut self, what: &str) {
        self.click_with(what, Modifiers::none());
    }

    fn click_with(&mut self, what: &str, modifiers: Modifiers) {
        let at = self.at(what).center();
        self.cx.simulate_click(at, modifiers);
        self.settle();
    }

    /// Press it and draw once, before anything it asks for is answered.
    fn press(&mut self, what: &str) {
        let last = self.cx.debug_bounds(name(what));
        let position = last.expect("drawn in the last frame").center();
        self.cx.update(|window, cx| {
            let (button, click_count) = (MouseButton::Left, 1);
            let down = MouseDownEvent {
                button,
                position,
                click_count,
                ..Default::default()
            };
            let up = MouseUpEvent {
                button,
                position,
                click_count,
                ..Default::default()
            };
            window.dispatch_event(down.to_platform_input(), cx);
            window.dispatch_event(up.to_platform_input(), cx);
        });
        self.cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        });
    }

    /// Whether the last frame has it, without another one.
    fn drawn(&mut self, what: &str) -> bool {
        self.cx.debug_bounds(name(what)).is_some()
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.settle();
    }

    fn write(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.settle();
    }

    /// What was typed in the search waits for its next letter.
    fn wait(&mut self, millis: u64) {
        let time = std::time::Duration::from_millis(millis);
        self.cx.executor().advance_clock(time);
        self.settle();
    }

    fn wheel(&mut self, x: f32, y: f32) {
        let position = self.at("table-grid").center();
        self.cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            ..Default::default()
        });
        self.settle();
    }

    /// The nodes a screen reader gets whose id has `id`.
    fn nodes(&mut self, id: &str) -> Vec<serde_json::Value> {
        self.settle();
        self.cx.simulate_accessibility_activation();
        self.settle();
        let tree = self.cx.update(|window, _| window.debug_a11y_tree_json());
        let tree: serde_json::Value = serde_json::from_str(&tree.expect("a tree")).unwrap();
        let nodes = tree["nodes"].as_object().expect("nodes").values();
        let named = |node: &&serde_json::Value| {
            let own = node["element_id"].as_str();
            own.is_some_and(|own| own == format!("Name({id:?})"))
        };
        nodes.filter(named).cloned().collect()
    }

    /// What `id` is called, its spaces plain.
    fn says(&mut self, id: &str) -> String {
        let nodes = self.nodes(id);
        let label = nodes.iter().find_map(|node| node["aria"]["label"].as_str());
        label.unwrap_or_default().replace('\u{a0}', " ")
    }

    /// The first column of the rows drawn, from top to bottom.
    fn first_cells(&mut self) -> Vec<String> {
        let mut cells = Vec::new();
        for at in 0..self.fake.total.min(12) {
            if self.shows(&format!("table-cell-{at}-0")) {
                cells.push(self.says(&format!("table-cell-{at}-0")));
            }
        }
        cells
    }

    fn heard(&self) -> Vec<TableEvent> {
        std::mem::take(&mut self.heard.lock().unwrap())
    }

    fn copied(&mut self) -> String {
        let item = self.cx.read_from_clipboard();
        item.and_then(|item| item.text()).unwrap_or_default()
    }

    /// Filter by `values` of the country, as its menu does.
    fn only(&mut self, places: &[usize]) {
        self.click("table-menu-3");
        for at in places {
            self.click(&format!("table-menu-value-{at}"));
        }
        self.click("table-menu-apply");
    }
}
