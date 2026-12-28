//! The rows: only what is in sight is drawn, in both directions, whatever
//! the table's size. Where it is goes by rows and not by pixels, which past
//! some hundred thousand rows a scroll area can't tell apart. The header
//! stays at the top; the row's number and the fixed columns, at the left.

use std::cell::RefCell;
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;

use gentle_core::table_ask::found;
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::menu::{Pop, Whole};
use super::*;
use crate::shared::button::ActionButton;
use crate::shared::themes;

/// Heights, px at 100 %.
const ROW: f32 = 32.;
const HEAD: f32 = 44.;
/// A column's narrowest and widest on its own, and its widest dragged.
const NARROWEST: f32 = 104.;
const WIDEST: f32 = 280.;
const DRAGGED: f32 = 1_200.;
/// At each side of a cell.
const PAD: f32 = 10.;
/// What the menu and the arrow take of a header.
const TOOLS: f32 = 44.;
/// A letter's, for a first width.
const LETTER: f32 = 7.4;
/// The fixed columns leave the others this share of the width.
const LOOSE: f32 = 0.4;
/// The rows measured for the widths.
const MEASURED: usize = 60;
/// A cell is drawn up to here: past it nothing would be seen.
const DRAWN: usize = 300;
/// The scrollbar's content, at most: its figures are only so fine.
const CONTENT: f64 = 8e6;

/// Where it is, shared with its scrollbars.
#[derive(Default)]
struct Scroll {
    /// The first row in sight, and how much of it is gone.
    top: f64,
    /// How far sideways, in px.
    left: f32,
    /// Toward the end, last time it moved.
    down: bool,
    rows: u64,
    /// px: a row, the rows' room, the columns that move and their room.
    row: f32,
    body: f32,
    wide: f32,
    zone: f32,
}

impl Scroll {
    fn in_sight(&self) -> f64 {
        f64::from(self.body / self.row.max(1.))
    }

    fn last_top(&self) -> f64 {
        (self.rows as f64 - self.in_sight()).max(0.)
    }

    fn last_left(&self) -> f32 {
        (self.wide - self.zone).max(0.)
    }

    fn go(&mut self, top: f64) {
        let top = top.clamp(0., self.last_top());
        if top != self.top {
            self.down = top > self.top;
            self.top = top;
        }
    }

    fn aside(&mut self, left: f32) {
        self.left = left.clamp(0., self.last_left());
    }

    /// The height the scrollbar goes by.
    fn content(&self) -> f64 {
        (self.rows as f64 * f64::from(self.row)).min(CONTENT)
    }
}

#[derive(Clone, Default)]
struct Bars(Rc<RefCell<Scroll>>);

impl ScrollbarHandle for Bars {
    /// Each bar goes by its own place ([`Scrollbar::viewport_from_layout`]).
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        let scroll = self.0.borrow();
        Bounds::new(Point::default(), size(px(scroll.zone), px(scroll.body)))
    }

    fn offset(&self) -> Point<Pixels> {
        let scroll = self.0.borrow();
        let room = scroll.content() - f64::from(scroll.body);
        let share = scroll.top / scroll.last_top().max(1e-9);
        point(px(-scroll.left), px(-(share * room.max(0.)) as f32))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let mut scroll = self.0.borrow_mut();
        let room = scroll.content() - f64::from(scroll.body);
        if room > 0. {
            let share = f64::from(-f32::from(offset.y)) / room;
            let top = share * scroll.last_top();
            scroll.go(top);
        }
        scroll.aside(-f32::from(offset.x));
    }

    fn content_size(&self) -> Size<Pixels> {
        let scroll = self.0.borrow();
        size(px(scroll.wide), px(scroll.content() as f32))
    }
}

/// The rows selected, by their place in the query: runs apart, in order.
#[derive(Default)]
pub(super) struct Picked {
    runs: Vec<Range<u64>>,
    /// Where Shift goes on from.
    from: Option<u64>,
    /// The run Shift makes now.
    run: Option<Range<u64>>,
}

impl Picked {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn has(&self, row: u64) -> bool {
        let mut runs = self.runs.iter().chain(&self.run);
        runs.any(|run| run.contains(&row))
    }

    /// Together, in order, none twice.
    pub fn all(&self) -> Vec<Range<u64>> {
        let mut runs: Vec<_> = self.runs.iter().chain(&self.run).cloned().collect();
        runs.sort_by_key(|run| run.start);
        let mut all: Vec<Range<u64>> = Vec::with_capacity(runs.len());
        for run in runs {
            match all.last_mut() {
                Some(last) if run.start <= last.end => last.end = last.end.max(run.end),
                _ => all.push(run),
            }
        }
        all
    }

    pub fn count(&self) -> u64 {
        self.all().iter().map(|run| run.end - run.start).sum()
    }

    fn turn(&mut self, row: u64) {
        let on = !self.has(row);
        self.runs = self.all();
        self.run = None;
        self.from = Some(row);
        if on {
            self.runs.push(row..row + 1);
            return;
        }
        let runs = std::mem::take(&mut self.runs).into_iter();
        let split = |run: Range<u64>| match run.contains(&row) {
            true => [run.start..row, row + 1..run.end],
            false => [run, 0..0],
        };
        self.runs = runs.flat_map(split).filter(|run| !run.is_empty()).collect();
    }

    /// Up to `row` from the last one, or from `start` without one.
    fn reach(&mut self, start: u64, row: u64) {
        let from = *self.from.get_or_insert(start);
        self.run = Some(from.min(row)..from.max(row) + 1);
    }

    fn every(&mut self, rows: u64) {
        self.clear();
        self.runs.push(0..rows);
    }
}

/// A column in its place, px from the left of its room.
#[derive(Clone, Copy)]
struct Placed {
    column: usize,
    x: f32,
    width: f32,
}

/// What the drawing goes by, worked out from the room it gets.
struct Sight {
    /// px of one at 100 %.
    scale: f32,
    /// The room of the row's number.
    number: f32,
    fixed: Vec<Placed>,
    /// The width of the fixed ones.
    held: f32,
    /// Those that move and are in sight.
    loose: Vec<Placed>,
}

pub(super) struct Grid {
    pub focus: FocusHandle,
    scroll: Bars,
    /// By column, px at 100 %; none until some rows are measured.
    widths: Vec<f32>,
    pub hidden: Vec<bool>,
    /// The fixed columns, in the order they were fixed.
    pub fixed: Vec<usize>,
    /// Those of them that fit, as last drawn: the others move with the rest.
    held: Vec<Placed>,
    /// The first column of a new table is fixed.
    holds_first: bool,
    /// The cell with the keyboard; without a row, the column's name.
    pub row: Option<u64>,
    pub column: usize,
    pub picked: Picked,
    /// It has the keyboard: only then its cell is marked.
    marks: bool,
    /// The cell whose text was open until this press.
    shut: Option<(u64, usize)>,
}

/// The edge of a column on its way.
struct Edge {
    view: EntityId,
    column: usize,
}

/// Nothing follows the pointer while an edge is dragged.
struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl Grid {
    pub fn new(holds_first: bool, cx: &App) -> Self {
        Self {
            focus: cx.focus_handle(),
            scroll: Bars::default(),
            widths: Vec::new(),
            hidden: Vec::new(),
            fixed: Vec::new(),
            held: Vec::new(),
            holds_first,
            row: Some(0),
            column: 0,
            picked: Picked::default(),
            marks: false,
            shut: None,
        }
    }

    /// For another table, of so many columns.
    pub fn lay(&mut self, columns: usize) {
        self.widths.clear();
        self.hidden = vec![false; columns];
        self.fixed = (self.holds_first && columns > 1)
            .then_some(0)
            .into_iter()
            .collect();
        self.column = 0;
        self.row = Some(0);
        self.go_to_top();
        self.scroll.0.borrow_mut().left = 0.;
    }

    pub fn go_to_top(&mut self) {
        let mut scroll = self.scroll.0.borrow_mut();
        (scroll.top, scroll.down) = (0., true);
        self.row = self.row.map(|_| 0);
    }

    /// Give each column the width of what it holds in `rows`, once.
    pub fn measure(&mut self, columns: &[Column], rows: &[Row]) {
        if !self.widths.is_empty() || rows.is_empty() {
            return;
        }
        let letters = |text: &str| text.chars().take(DRAWN).count() as f32 * LETTER;
        let measured = &rows[..rows.len().min(MEASURED)];
        let widths = columns.iter().enumerate().map(|(at, column)| {
            let cells = measured.iter();
            let cells = cells.filter_map(|row| row.cells.get(at)?.as_deref());
            let cells = cells.map(letters).fold(0., f32::max);
            let name = letters(&column.name) + TOOLS;
            (cells.max(name) + 2. * PAD).clamp(NARROWEST, WIDEST)
        });
        self.widths = widths.collect();
    }

    fn width(&self, column: usize) -> f32 {
        self.widths.get(column).copied().unwrap_or(120.)
    }

    /// The columns in sight or that would be, in their order: the fixed ones
    /// first.
    pub fn shown(&self) -> Vec<usize> {
        let there = |column: &usize| !self.hidden.get(*column).copied().unwrap_or(true);
        let fixed = self.fixed.iter().copied().filter(there);
        let loose = (0..self.hidden.len()).filter(|column| !self.fixed.contains(column));
        fixed.chain(loose.filter(there)).collect()
    }

    /// The pages in sight, and the next one the way it goes, when there is.
    pub fn pages(&self, rows: u64) -> (RangeInclusive<u64>, Option<u64>) {
        let scroll = self.scroll.0.borrow();
        let last = rows.saturating_sub(1);
        let first = (scroll.top as u64).min(last);
        let end = ((scroll.top + scroll.in_sight()) as u64).min(last);
        let (first, end) = (first / PAGE, end / PAGE);
        let ahead = match scroll.down {
            true => Some(end + 1).filter(|page| page * PAGE < rows),
            false => first.checked_sub(1),
        };
        (first..=end, ahead)
    }

    /// Work out where everything goes in `room`, with `rows` of `table`.
    fn sight(&mut self, room: Size<Pixels>, scale: f32, rows: u64, table: u64) -> Sight {
        let digits = table.max(1).ilog10() + 1;
        // The box, the digits and the gaps between thousands.
        let number = (44. + (digits + digits / 4) as f32 * LETTER).max(64.) * scale;
        let shown = self.shown();
        let width = f32::from(room.width);
        let wide = |column: usize| self.width(column) * scale;
        // The ones that fit: the others move with the rest.
        let most = (width * (1. - LOOSE) - number).max(0.);
        let (mut held, mut fixed, mut loose) = (0., Vec::new(), Vec::new());
        let mut x = 0.;
        for column in shown {
            let mut width = wide(column);
            let stays = self.fixed.contains(&column) && loose.is_empty();
            // The first one always stays, cut to what it may take.
            if stays && fixed.is_empty() {
                width = width.min(most.max(NARROWEST * scale));
            }
            let fits = stays && (fixed.is_empty() || held + width <= most);
            let at = if fits { &mut held } else { &mut x };
            let placed = Placed {
                column,
                x: *at,
                width,
            };
            *at += width;
            if fits {
                fixed.push(placed);
            } else {
                loose.push(placed);
            }
        }
        self.held = fixed.clone();
        let mut scroll = self.scroll.0.borrow_mut();
        scroll.rows = rows;
        scroll.row = ROW * scale;
        scroll.body = (f32::from(room.height) - HEAD * scale).max(0.);
        scroll.wide = x;
        scroll.zone = (width - number - held).max(0.);
        let (top, left) = (scroll.top, scroll.left);
        // It may have less to go through than before.
        scroll.top = top.clamp(0., scroll.last_top());
        scroll.aside(left);
        let (from, to) = (scroll.left, scroll.left + scroll.zone);
        loose.retain(|placed| placed.x + placed.width > from && placed.x < to);
        for placed in &mut loose {
            placed.x -= from;
        }
        Sight {
            scale,
            number,
            fixed,
            held,
            loose,
        }
    }

    /// Bring the cell with the keyboard in sight.
    fn reveal(&mut self, scale: f32) {
        let mut scroll = self.scroll.0.borrow_mut();
        if let Some(row) = self.row {
            let row = row as f64;
            if row < scroll.top {
                scroll.go(row);
            } else if row + 1. > scroll.top + scroll.in_sight() {
                let top = row + 1. - scroll.in_sight();
                scroll.go(top);
            }
        }
        let shown = self.shown();
        let mut x = 0.;
        let held = |column: &usize| self.held.iter().any(|placed| placed.column == *column);
        let loose = shown.iter().filter(|column| !held(column));
        for column in loose {
            let width = self.width(*column) * scale;
            if *column == self.column {
                if x < scroll.left {
                    scroll.aside(x);
                } else if x + width > scroll.left + scroll.zone {
                    let left = x + width - scroll.zone;
                    scroll.aside(left);
                }
                break;
            }
            x += width;
        }
    }
}

/// `cell` in one line, up to what could be seen of it.
fn one_line(cell: &str) -> String {
    let letters = cell.chars().take(DRAWN);
    letters
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn icon_of(sort: Sort) -> IconName {
    if sort.descending {
        IconName::ArrowDown
    } else {
        IconName::ArrowUp
    }
}

impl TableView {
    /// The cell in words, for a screen reader.
    fn cursor_said(&self, cx: &App) -> Option<String> {
        let name = &self.columns.get(self.grid.column)?.name;
        let Some(at) = self.grid.row else {
            return Some(name.clone());
        };
        let (row, _) = self.row(at)?;
        let number = figures(cx).count(row.number);
        let place = said(cx, "tables.cell.row", &[("n", &number)]);
        let cell = self.cell_said(row, self.grid.column, cx);
        Some(format!("{name}, {place}: {cell}"))
    }

    fn cell_said(&self, row: &Row, column: usize, cx: &App) -> String {
        let cell = row.cells.get(column).and_then(Option::as_deref);
        cell.map_or_else(|| self.nothing(cx), one_line)
    }

    /// What a cell without a value says: a database also has empty texts.
    fn nothing(&self, cx: &App) -> String {
        let key = match self.result {
            true => "tables.null",
            false => "tables.empty",
        };
        language::text(cx, key)
    }

    pub(super) fn render_grid(
        &mut self,
        room: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scale = f32::from(window.rem_size()) / 16.;
        let rows = self.total();
        let table = self.meta.as_ref().map_or(rows, |meta| meta.rows);
        let sight = self.grid.sight(room, scale, rows, table);
        self.grid.marks = self.grid.focus.is_focused(window);
        self.read_rows(cx);
        let (top, end) = {
            let scroll = self.grid.scroll.0.borrow();
            (scroll.top, (scroll.top + scroll.in_sight()).ceil() as u64)
        };
        let (row, head) = (ROW * scale, HEAD * scale);
        let body = (top as u64..end.min(rows)).map(|at| {
            let y = ((at as f64 - top) * f64::from(row)) as f32;
            self.render_row(at, y, &sight, cx)
        });
        let body: Vec<_> = body.collect();
        let header = self.render_head(&sight, cx);
        let whole = self.render_whole(cx).map(|whole| {
            let at = self.whole.as_ref().map_or(0, |whole| whole.row);
            let y = head + ((at as f64 - top + 1.) * f64::from(row)) as f32;
            let column = self.whole.as_ref().map(|whole| whole.column);
            let place = |placed: &&Placed| Some(placed.column) == column;
            let fixed = sight.fixed.iter().find(place).map(|placed| placed.x);
            let loose = sight.loose.iter().find(place);
            let loose = loose.map(|placed| sight.held + placed.x.max(0.));
            let x = sight.number + fixed.or(loose).unwrap_or(0.);
            div().absolute().left(px(x)).top(px(y)).child(deferred(
                anchored().snap_to_window_with_margin(px(8.)).child(whole),
            ))
        });
        let mut grid = div()
            .id("table-grid")
            .debug_selector(|| "table-grid".into())
            .key_context("Table")
            .track_focus(&self.grid.focus)
            .tab_index(0)
            .role(Role::Grid)
            .aria_label(self.title.clone())
            .aria_row_count(rows as usize + 1)
            .aria_column_count(self.grid.shown().len());
        if let Some(cursor) = self.cursor_said(cx) {
            grid = grid.aria_value(cursor);
        }
        let bar = |bar: Scrollbar| bar.viewport_from_layout();
        grid.relative()
            .size_full()
            .overflow_hidden()
            .text_size(rems(13. / 16.))
            .on_key_down(cx.listener(Self::grid_key))
            .on_scroll(cx.listener(Self::grid_scrolled))
            .child(
                div()
                    .absolute()
                    .top(px(head))
                    .left_0()
                    .w_full()
                    .h(px((f32::from(room.height) - head).max(0.)))
                    .overflow_hidden()
                    .children(body),
            )
            .child(header)
            .child(
                div()
                    .absolute()
                    .top(px(head))
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .child(bar(
                        Scrollbar::vertical(&self.grid.scroll).id("table-scroll-down")
                    )),
            )
            .child(
                div()
                    .absolute()
                    .top(px(head))
                    .bottom_0()
                    .left(px(sight.number + sight.held))
                    .right_0()
                    .child(bar(
                        Scrollbar::horizontal(&self.grid.scroll).id("table-scroll-aside")
                    )),
            )
            .children(whole)
            .into_any_element()
    }

    fn grid_scrolled(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mut delta = event.delta.pixel_delta(window.line_height());
        if event.modifiers.shift && delta.x == px(0.) {
            delta = point(delta.y, px(0.));
        }
        // One way at a time, as the app's other areas.
        let aside = delta.x.abs() > delta.y.abs();
        {
            let mut scroll = self.grid.scroll.0.borrow_mut();
            let before = (scroll.top, scroll.left);
            if aside {
                let left = scroll.left - f32::from(delta.x);
                scroll.aside(left);
            } else {
                let rows = f64::from(f32::from(delta.y)) / f64::from(scroll.row.max(1.));
                let top = scroll.top - rows;
                scroll.go(top);
            }
            if before == (scroll.top, scroll.left) {
                return;
            }
        }
        cx.stop_propagation();
        self.close_whole(false, window, cx);
        self.close(cx);
    }

    fn render_head(&self, sight: &Sight, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let height = HEAD * sight.scale;
        let fixed: Vec<_> = sight
            .fixed
            .iter()
            .map(|at| self.render_name(at, height, cx))
            .collect();
        let loose: Vec<_> = sight
            .loose
            .iter()
            .map(|at| self.render_name(at, height, cx))
            .collect();
        let held = sight.number + sight.held;
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(height))
            .bg(ui::surface())
            .border_b_1()
            .border_color(ui::border())
            .child(
                div()
                    .absolute()
                    .left(px(held))
                    .right_0()
                    .h_full()
                    .overflow_hidden()
                    .children(loose),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .w(px(held))
                    .h_full()
                    .border_r_1()
                    .border_color(ui::border_strong())
                    .child(
                        h_flex()
                            .absolute()
                            .left_0()
                            .w(px(sight.number))
                            .h_full()
                            .justify_end()
                            .px(px(PAD * sight.scale))
                            .text_size(rems(11. / 16.))
                            .text_color(ui::muted())
                            .child(language::text(cx, "tables.row")),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(sight.number))
                            .right_0()
                            .h_full()
                            .children(fixed),
                    ),
            )
    }

    /// A column's name, its kind and its menu.
    fn render_name(&self, at: &Placed, height: f32, cx: &mut Context<Self>) -> AnyElement {
        let column = at.column;
        let Column { name, kind } = &self.columns[column];
        let sort = self.query.sort.filter(|sort| sort.column == column);
        let waits = self.waits();
        let right = *kind == Kind::Number;
        let here = self.grid.row.is_none() && self.grid.column == column;
        let summed = self.panel.about(column);
        let mut about = kind_said(*kind, cx);
        if let Some(sort) = sort {
            let way = |key| language::text(cx, key);
            about = format!(
                "{about}, {}",
                table_ask::way_said(*kind, sort.descending, &way)
            );
        }
        if waits {
            about = format!("{about}. {}", language::text(cx, "tables.waits"));
        }
        let id = SharedString::from(format!("table-head-{column}"));
        let selector = id.clone();
        let edge = SharedString::from(format!("table-resize-{column}"));
        let (grabbed, view) = (edge.clone(), cx.entity_id());
        let tip = SharedString::from(match waits {
            true => language::text(cx, "tables.waits"),
            false => name.clone(),
        });
        div()
            .id(id)
            .debug_selector(move || selector.to_string())
            .role(Role::ColumnHeader)
            .aria_label(name.clone())
            .aria_description(about)
            .when(here, |d| d.aria_active_descendant())
            .absolute()
            .left(px(at.x))
            .w(px(at.width))
            .h(px(height))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .pl(rems(PAD / 16.))
            .pr(rems(6. / 16.))
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .when(here && self.grid.marks, |d| d.border_color(ui::petal()))
            .when(!waits, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(ui::surface_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.grid.column = column;
                        window.focus(&this.grid.focus, cx);
                        this.turn_sort(column, cx);
                    }))
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(right, |d| d.items_end())
                    .child(
                        h_flex()
                            .max_w_full()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .id(SharedString::from(format!("table-name-{column}")))
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(summed, |d| d.text_color(ui::accent()))
                                    .tooltip(move |window, cx| {
                                        ui::tooltip(tip.clone()).build(window, cx)
                                    })
                                    .child(one_line(name)),
                            )
                            .children(sort.map(|sort| {
                                Icon::new(icon_of(sort)).xsmall().text_color(ui::accent())
                            })),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("table-kind-{column}"))
                            .max_w_full()
                            .truncate()
                            .text_size(rems(11. / 16.))
                            .text_color(ui::muted())
                            .child(kind_said(*kind, cx)),
                    ),
            )
            .child(self.render_menu_button(column, cx))
            .child(
                div()
                    .id(edge)
                    .debug_selector(move || grabbed.to_string())
                    .absolute()
                    .right_0()
                    .top_0()
                    .h_full()
                    .w(px(7.))
                    .cursor_col_resize()
                    .hover(|d| d.bg(ui::petal().opacity(0.4)))
                    // Its press isn't the name's.
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .on_drag(Edge { view, column }, |_, _, _, cx| cx.new(|_| Nothing)),
            )
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Edge>, window, cx| {
                    let edge = event.drag(cx);
                    if edge.view != cx.entity_id() || edge.column != column {
                        return;
                    }
                    let scale = window.rem_size() / px(16.);
                    let width = event.event.position.x - event.bounds.left() + px(3.);
                    let width = (width / px(scale)).clamp(NARROWEST / 2., DRAGGED);
                    if let Some(now) = this.grid.widths.get_mut(column) {
                        *now = width;
                        cx.notify();
                    }
                }),
            )
            .into_any_element()
    }

    fn render_menu_button(&self, column: usize, cx: &mut Context<Self>) -> AnyElement {
        let filtered = self.query.filter_of(column).is_some();
        let (key, icon) = match filtered {
            true => ("tables.menu.filtered", IconName::Funnel),
            false => ("tables.menu", IconName::ChevronDown),
        };
        let name = said(cx, key, &[("column", &self.columns[column].name)]);
        let pop = Pop::Column {
            column,
            chip: false,
        };
        // Open, its own title says it: the tooltip would go over it.
        let open = self.open.as_ref() == Some(&pop);
        let id = SharedString::from(format!("table-menu-{column}"));
        let selector = id.clone();
        let button = ActionButton::new(id.clone())
            .ghost()
            .xsmall()
            .icon(Icon::new(icon))
            .aria_label(name.clone())
            .when(!open, |button| button.tooltip(name))
            .disabled(self.waits())
            .debug_selector(move || selector.to_string());
        if self.waits() {
            return button.into_any_element();
        }
        div()
            .flex_none()
            // A press on it doesn't sort.
            .id(("table-menu-area", column))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(self.popover(id, pop, button, cx))
            .into_any_element()
    }

    /// A key pressed while the screen has the keyboard, and nothing in it: it
    /// is for the rows.
    pub(super) fn key_for_grid(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let moves = [
            "up", "down", "left", "right", "home", "end", "pageup", "pagedown",
        ];
        let there = self.focus.is_focused(window) && !self.columns.is_empty();
        if there && moves.contains(&event.keystroke.key.as_str()) {
            window.focus(&self.grid.focus, cx);
            self.grid_key(event, window, cx);
        }
    }

    fn render_row(&self, at: u64, y: f32, sight: &Sight, cx: &mut Context<Self>) -> AnyElement {
        let row = self.row(at);
        let picked = self.grid.picked.has(at);
        let former = row.is_some_and(|(_, former)| former);
        let id = SharedString::from(format!("table-row-{at}"));
        let held = sight.number + sight.held;
        let cells = |places: &[Placed], cx: &mut Context<Self>| -> Vec<AnyElement> {
            let places = places.iter();
            places
                .map(|place| self.render_cell(at, row, place, sight, cx))
                .collect()
        };
        div()
            .id(id)
            .role(Role::Row)
            .aria_row_index(at as usize + 2)
            .aria_selected(picked)
            .absolute()
            .top(px(y))
            .left_0()
            .w_full()
            .h(px(ROW * sight.scale))
            .border_b_1()
            .border_color(ui::border().opacity(0.5))
            .when(picked, |d| d.bg(ui::raised()))
            .when(!picked, |d| d.hover(|d| d.bg(ui::surface_hover())))
            .when(former, |d| d.opacity(0.5))
            .child(
                div()
                    .absolute()
                    .left(px(held))
                    .right_0()
                    .h_full()
                    .overflow_hidden()
                    .children(cells(&sight.loose, cx)),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .w(px(held))
                    .h_full()
                    .border_r_1()
                    .border_color(ui::border_strong())
                    .child(self.render_number(at, row, picked, sight, cx))
                    .child(
                        div()
                            .absolute()
                            .left(px(sight.number))
                            .right_0()
                            .h_full()
                            .children(cells(&sight.fixed, cx)),
                    ),
            )
            .into_any_element()
    }

    /// The row's place in the file, which selects it.
    fn render_number(
        &self,
        at: u64,
        row: Option<(&Row, bool)>,
        picked: bool,
        sight: &Sight,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = SharedString::from(format!("table-number-{at}"));
        let selector = id.clone();
        let number = row.map(|(row, _)| figures(cx).count(row.number));
        let (key, said_as) = match &number {
            Some(number) => ("tables.row.select", number.clone()),
            None => ("tables.row.loading", figures(cx).count(at + 1)),
        };
        let can = row.is_some_and(|(_, former)| !former) && !self.waits();
        let on_accent = themes::palette(|p| p.on_accent);
        h_flex()
            .id(id)
            .debug_selector(move || selector.to_string())
            .role(Role::CheckBox)
            .aria_label(said(cx, key, &[("n", &said_as)]))
            .aria_toggled(if picked {
                Toggled::True
            } else {
                Toggled::False
            })
            .absolute()
            .left_0()
            .w(px(sight.number))
            .h_full()
            .justify_between()
            .px(px(PAD * sight.scale))
            .child(
                div()
                    .size(rems(14. / 16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(rems(4. / 16.))
                    .border_1()
                    .border_color(if picked { ui::accent() } else { ui::input() })
                    .when(!can, |d| d.opacity(0.4))
                    .when(picked, |d| {
                        d.bg(ui::accent()).child(
                            Icon::new(IconName::Check)
                                .size(rems(10. / 16.))
                                .text_color(on_accent),
                        )
                    }),
            )
            .child(
                div()
                    .font_family(ui::mono())
                    .text_size(ui::code_rems(12.))
                    .text_color(ui::muted())
                    .children(number),
            )
            .when(can, |d| {
                d.cursor_pointer().on_click(cx.listener(
                    move |this, event: &ClickEvent, window, cx| {
                        window.focus(&this.grid.focus, cx);
                        this.grid.row = Some(at);
                        match event.modifiers().shift {
                            true => this.grid.picked.reach(at, at),
                            false => this.grid.picked.turn(at),
                        }
                        this.said = None;
                        cx.notify();
                    },
                ))
            })
    }

    fn render_cell(
        &self,
        at: u64,
        row: Option<(&Row, bool)>,
        place: &Placed,
        sight: &Sight,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column = place.column;
        let kind = self.columns[column].kind;
        let here = self.grid.row == Some(at) && self.grid.column == column;
        let id = SharedString::from(format!("table-cell-{at}-{column}"));
        let (selector, inner) = (id.clone(), format!("table-text-{at}-{column}"));
        let cell = row.map(|(row, _)| row.cells.get(column).and_then(Option::as_deref));
        let label = match row {
            Some((row, _)) => self.cell_said(row, column, cx),
            None => said(cx, "tables.row.loading", &[("n", &(at + 1).to_string())]),
        };
        let code = matches!(kind, Kind::Number | Kind::Date);
        let text = match cell {
            // Its place, until it comes.
            None => div()
                .w(relative(0.6))
                .h(rems(8. / 16.))
                .rounded_full()
                .bg(ui::well())
                .into_any_element(),
            Some(None) => div()
                .debug_selector(move || inner)
                .text_size(rems(11. / 16.))
                .italic()
                .text_color(ui::muted())
                .child(self.nothing(cx))
                .into_any_element(),
            Some(Some(cell)) => div()
                .debug_selector(move || inner)
                .min_w_0()
                .truncate()
                .when(code, |d| {
                    d.font_family(ui::mono()).text_size(ui::code_rems(12.))
                })
                .child(self.marked(cell))
                .into_any_element(),
        };
        let can = row.is_some_and(|(_, former)| !former);
        div()
            .id(id)
            .debug_selector(move || selector.to_string())
            .role(Role::GridCell)
            .aria_label(label)
            .when(here, |d| d.aria_active_descendant())
            .absolute()
            .left(px(place.x))
            .w(px(place.width))
            .h(px(ROW * sight.scale))
            .flex()
            .flex_row()
            .items_center()
            .px(px(PAD * sight.scale))
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .when(here && self.grid.marks, |d| {
                d.border_color(ui::petal().opacity(0.7))
            })
            .when(kind == Kind::Number, |d| d.justify_end())
            .child(text)
            .when(can, |d| {
                d.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.press_cell(at, column, event.modifiers(), window, cx)
                }))
            })
            .into_any_element()
    }

    /// A cell's text, with what is searched marked.
    fn marked(&self, cell: &str) -> AnyElement {
        let line = one_line(cell);
        let Some(there) = found(&line, &self.query.search) else {
            return line.into_any_element();
        };
        let mark = HighlightStyle {
            background_color: Some(ui::champagne().opacity(0.35)),
            ..Default::default()
        };
        StyledText::new(line)
            .with_highlights([(there, mark)])
            .into_any_element()
    }

    fn press_cell(
        &mut self,
        at: u64,
        column: usize,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shut = self.grid.shut.take();
        window.focus(&self.grid.focus, cx);
        let from = self.grid.row.unwrap_or(at);
        (self.grid.row, self.grid.column) = (Some(at), column);
        self.said = None;
        if !self.waits() && modifiers.shift {
            self.grid.picked.reach(from, at);
        } else if !self.waits() && modifiers.secondary(cx) {
            self.grid.picked.turn(at);
        } else {
            self.panel.follow(column);
            self.read_panel(cx);
            if shut != Some((at, column)) && self.is_cut(at, column, window, cx) {
                self.open_whole(window, cx);
            }
        }
        cx.notify();
    }

    /// Whether a cell has more than its column shows.
    fn is_cut(&self, at: u64, column: usize, window: &Window, cx: &App) -> bool {
        let cell = self
            .row(at)
            .and_then(|(row, _)| row.cells.get(column)?.as_deref());
        let Some(cell) = cell else {
            return false;
        };
        let line = one_line(cell);
        if line.len() < cell.len() || cell.contains(['\n', '\r', '\t']) {
            return true;
        }
        let code = matches!(self.columns[column].kind, Kind::Number | Kind::Date);
        let rem = window.rem_size();
        let (family, size) = match code {
            true => (ui::mono(), ui::code_rems(12.).to_pixels(rem)),
            false => {
                use gpui_kit::component::ActiveTheme as _;
                (
                    cx.theme().font_family.clone(),
                    rems(13. / 16.).to_pixels(rem),
                )
            }
        };
        let run = TextRun {
            len: line.len(),
            font: font(family),
            color: ui::fg(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = window
            .text_system()
            .shape_line(line.into(), size, &[run], None);
        let scale = f32::from(rem) / 16.;
        let mut held = self.grid.held.iter();
        let held = held.find(|placed| placed.column == column);
        let width = held.map_or(self.grid.width(column) * scale, |placed| placed.width);
        text.width() > px(width - 2. * PAD * scale)
    }

    /// Open the text of the cell with the keyboard.
    fn open_whole(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(at), column) = (self.grid.row, self.grid.column) else {
            return;
        };
        let Some((row, false)) = self.row(at) else {
            return;
        };
        let Some(text) = row.cells.get(column).cloned().flatten() else {
            return;
        };
        let whole = Whole::new(at, column, row.number, text, cx);
        window.focus(&whole.focus, cx);
        self.whole = Some(whole);
        cx.notify();
    }

    /// Close the text of a cell; `pressed` tells a press out of it, which on
    /// its own cell doesn't open it again.
    pub(super) fn close_whole(
        &mut self,
        pressed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(whole) = self.whole.take() {
            self.grid.shut = pressed.then_some((whole.row, whole.column));
            window.focus(&self.grid.focus, cx);
            cx.notify();
        }
    }

    fn grid_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // What opens over the grid has its own keys.
        if !self.grid.focus.is_focused(window) || self.columns.is_empty() {
            return;
        }
        let key = &event.keystroke;
        let modifiers = key.modifiers;
        let command = modifiers.control || modifiers.platform;
        if modifiers.alt || modifiers.function {
            return;
        }
        let shown = self.grid.shown();
        let last = self.total().saturating_sub(1);
        let column = shown.iter().position(|column| *column == self.grid.column);
        let column = column.unwrap_or(0);
        let page = self.grid.scroll.0.borrow().in_sight();
        let page = (page as u64).saturating_sub(1).max(1);
        let row = self.grid.row;
        // Where it goes: a row, or the names over them.
        let up = |by: u64| match row {
            Some(row) if row >= by => Some(row - by),
            Some(row) if row > 0 => Some(0),
            _ => None,
        };
        let down = |by: u64| Some(row.map_or(0, |row| (row + by).min(last)));
        let (row, column) = match key.key.as_str() {
            "up" if command => (Some(0), column),
            "down" if command => (Some(last), column),
            "up" => (up(1), column),
            "down" => (down(1), column),
            "pageup" => (row.map(|row| row.saturating_sub(page)), column),
            "pagedown" => (down(page), column),
            "left" if !command => (row, column.saturating_sub(1)),
            "right" if !command => (row, (column + 1).min(shown.len().saturating_sub(1))),
            "home" if command => (Some(0), column),
            "end" if command => (Some(last), column),
            "home" => (row, 0),
            "end" => (row, shown.len().saturating_sub(1)),
            "space" if !command && self.waits() => return,
            "space" if !command => {
                match (row, modifiers.shift) {
                    (Some(row), true) => self.grid.picked.reach(row, row),
                    (Some(row), false) => self.grid.picked.turn(row),
                    (None, _) => self.turn_sort(self.grid.column, cx),
                }
                return self.key_done(cx);
            }
            "enter" if !modifiers.modified() => {
                match row {
                    Some(_) => self.open_whole(window, cx),
                    None if self.waits() => return,
                    None => {
                        let column = self.grid.column;
                        let pop = Pop::Column {
                            column,
                            chip: false,
                        };
                        self.open_pop(pop, window, cx);
                    }
                }
                return self.key_done(cx);
            }
            "a" if command && !modifiers.shift && !self.waits() => {
                self.grid.picked.every(self.total());
                return self.key_done(cx);
            }
            "c" if command && !modifiers.shift && !self.waits() => {
                self.copy(cx);
                return self.key_done(cx);
            }
            "escape" if !self.grid.picked.runs.is_empty() || self.grid.picked.run.is_some() => {
                self.grid.picked.clear();
                return self.key_done(cx);
            }
            _ => return,
        };
        if modifiers.shift && !self.waits() {
            match (self.grid.row, row) {
                (Some(from), Some(to)) if from != to => self.grid.picked.reach(from, to),
                _ => {}
            }
        }
        self.grid.row = row;
        self.grid.column = shown.get(column).copied().unwrap_or(0);
        self.grid.reveal(f32::from(window.rem_size()) / 16.);
        self.key_done(cx);
    }

    fn key_done(&mut self, cx: &mut Context<Self>) {
        cx.stop_propagation();
        cx.notify();
    }
}
