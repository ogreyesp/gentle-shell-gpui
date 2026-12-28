//! What opens over the screen: a column's menu with its filter, the columns
//! in sight, what to export, the rows that couldn't be read, and the whole
//! text of a cell.

use std::ops::Range;

use gentle_core::table_ask::{day_of, days_of, tabbed};
use gentle_core::table_query::csv::OPEN_QUOTE;
use gentle_core::table_query::{Bar, Unread, Why};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::*;
use crate::shared::button::ActionButton;
use crate::shared::ui::ScrollArea as _;

/// The values a list offers to filter by: those that repeat the most.
const VALUES: usize = 200;
/// A row of a list and its most height, px at 100 %.
const LINE: f32 = 28.;
const LIST: f32 = 224.;
/// The letters of a cell shown at once: a file may be all in one.
const WHOLE: usize = 20_000;

/// What is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Pop {
    /// A column's menu, from its name or from its filter's chip.
    Column {
        column: usize,
        chip: bool,
    },
    Columns,
    Export,
    Unread,
}

/// The filter being written in a column's menu.
pub(super) struct Form {
    /// What it contains, or from which value; and up to which.
    first: Option<Entity<InputState>>,
    second: Option<Entity<InputState>>,
    /// The filter it opened with, and what the fields said of it.
    was: Option<Filter>,
    wrote: (String, String),
    values: Vec<Cell>,
    only_empty: bool,
    /// Why it can't be applied.
    bad: Option<&'static str>,
    /// The keyboard goes to its field once it is drawn.
    fresh: bool,
    scroll: UniformListScrollHandle,
    _heard: Vec<Subscription>,
}

/// The text of a cell, whole.
pub(super) struct Whole {
    pub row: u64,
    pub column: usize,
    pub focus: FocusHandle,
    /// Its place in the file.
    number: u64,
    text: String,
}

impl Whole {
    pub fn new(row: u64, column: usize, number: u64, text: String, cx: &App) -> Self {
        Self {
            row,
            column,
            focus: cx.focus_handle(),
            number,
            text,
        }
    }
}

/// The filter that keeps the rows of a bar; the bar after it has its end.
pub(super) fn filter_of_bar(column: usize, kind: Kind, bar: &Bar, last: bool) -> Filter {
    let whole = last || bar.from == bar.to;
    if kind == Kind::Date {
        // Its end is a day no value has, the last one's too, and it may be
        // past the calendar's.
        let to = if bar.from == bar.to {
            bar.to
        } else {
            bar.to - 1.
        };
        return Filter::Dates {
            column,
            from: Some(day_of(bar.from)),
            to: Some(day_of(to.max(bar.from))),
        };
    }
    Filter::Numbers {
        column,
        from: Some(bar.from),
        to: Some(if whole { bar.to } else { bar.to.next_down() }),
    }
}

/// The values a filter keeps, when it keeps some one by one.
pub(super) fn values_of(filter: Option<&Filter>) -> &[Cell] {
    match filter {
        Some(Filter::OneOf { values, .. }) => values,
        Some(Filter::Empty { .. }) => &[None],
        _ => &[],
    }
}

/// The filter that keeps `values`.
pub(super) fn filter_of_values(column: usize, values: Vec<Cell>) -> Option<Filter> {
    match &values[..] {
        [] => None,
        [None] => Some(Filter::Empty { column }),
        _ => Some(Filter::OneOf { column, values }),
    }
}

/// The filter that keeps a group: the days of a month, else its value.
pub(super) fn filter_of_group(column: usize, kind: Kind, group: &Cell) -> Option<Filter> {
    let days = group.as_deref().filter(|_| kind == Kind::Date);
    let (from, to) = days.and_then(days_of)?;
    let (from, to) = (Some(from), Some(to));
    Some(Filter::Dates { column, from, to })
}

fn toggled(mut values: Vec<Cell>, value: &Cell) -> Vec<Cell> {
    match values.iter().position(|one| one == value) {
        Some(at) => drop(values.remove(at)),
        None => values.push(value.clone()),
    }
    values
}

/// The box of a list of so many lines.
fn list_height(lines: usize) -> Rems {
    rems((lines as f32 * LINE).min(LIST) / 16.)
}

impl TableView {
    /// Keep only the rows with `value` in `column`, besides the values kept
    /// already; or let it go.
    pub(super) fn turn_value(&mut self, column: usize, value: &Cell, cx: &mut Context<Self>) {
        let now = values_of(self.query.filter_of(column)).to_vec();
        self.set_filter(column, filter_of_values(column, toggled(now, value)), cx);
    }

    /// Filter by `filter`, or stop when it does already.
    pub(super) fn turn_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        let column = filter.column();
        let now = self.query.filter_of(column) == Some(&filter);
        self.set_filter(column, (!now).then_some(filter), cx);
    }

    /// `trigger` with what it opens.
    pub(super) fn popover(
        &self,
        id: SharedString,
        pop: Pop,
        trigger: ActionButton,
        cx: &mut Context<Self>,
    ) -> Popover {
        let open = self.open.as_ref() == Some(&pop);
        let (toggle, view) = (cx.weak_entity(), cx.weak_entity());
        let opened = pop.clone();
        Popover::new(SharedString::from(format!("{id}-pop")))
            .trigger(trigger)
            .open(open)
            .appearance(false)
            .on_open_change(move |open, window, cx| {
                let _ = toggle.update(cx, |this, cx| match open {
                    true => this.open_pop(opened.clone(), window, cx),
                    false => this.close(cx),
                });
            })
            .content(move |_, window, cx| {
                let inside = view.update(cx, |this, cx| this.render_pop(&pop, window, cx));
                ui::popover_in("table-pop", div())
                    .child(inside.unwrap_or_else(|_| div().into_any_element()))
            })
    }

    pub(super) fn open_pop(&mut self, pop: Pop, window: &mut Window, cx: &mut Context<Self>) {
        self.whole = None;
        self.form = None;
        if let Pop::Column { column, .. } = pop {
            self.grid.column = column;
            self.form = Some(self.form(column, window, cx));
            if self.columns[column].kind == Kind::List {
                self.read_values(column, cx);
            }
        }
        self.open = Some(pop);
        cx.notify();
    }

    /// Close what is open.
    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.form = None;
        self.whole = None;
        cx.notify();
    }

    /// The filter of `column` as its fields say it.
    fn form(&self, column: usize, window: &mut Window, cx: &mut Context<Self>) -> Form {
        let kind = self.columns[column].kind;
        let was = self.query.filter_of(column).cloned();
        let figures = figures(cx);
        let exact = |n: &Option<f64>| n.map(|n| figures.exact(n)).unwrap_or_default();
        let day = |day: &Option<String>| day.as_deref().map(|day| figures.day(day));
        let wrote = match &was {
            Some(Filter::Contains { text, .. }) => (text.clone(), String::new()),
            Some(Filter::Numbers { from, to, .. }) => (exact(from), exact(to)),
            Some(Filter::Dates { from, to, .. }) => {
                (day(from).unwrap_or_default(), day(to).unwrap_or_default())
            }
            _ => Default::default(),
        };
        let hint = (kind == Kind::Date).then(|| language::text(cx, "tables.days.hint"));
        let mut _heard = Vec::new();
        let mut field = |value: &str, cx: &mut Context<Self>| {
            let (hint, value) = (hint.clone(), value.to_string());
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint.unwrap_or_default())
                    .default_value(value)
            });
            _heard.push(
                cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.apply(column, cx),
                        // Writing says it isn't about the empty ones.
                        InputEvent::Change => {
                            if let Some(form) = &mut this.form {
                                (form.only_empty, form.bad) = (false, None);
                                cx.notify();
                            }
                        }
                        _ => {}
                    }
                }),
            );
            input
        };
        let first = (kind != Kind::List).then(|| field(&wrote.0, cx));
        let second = matches!(kind, Kind::Number | Kind::Date).then(|| field(&wrote.1, cx));
        Form {
            first,
            second,
            values: values_of(was.as_ref()).to_vec(),
            only_empty: matches!(was, Some(Filter::Empty { .. })),
            was,
            wrote,
            bad: None,
            fresh: true,
            scroll: UniformListScrollHandle::new(),
            _heard,
        }
    }

    fn read_values(&mut self, column: usize, cx: &mut Context<Self>) {
        if self.values.contains_key(&column) {
            return;
        }
        let asked = self.ask(cx, move |data| data.values(column, VALUES));
        self._values = cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(values) => drop(this.values.insert(column, values)),
                    Err(problem) => {
                        this.close(cx);
                        this.said = Some(problem_said(&problem, cx).into());
                    }
                }
                cx.notify();
            });
        });
    }

    /// Filter `column` by what its menu says.
    fn apply(&mut self, column: usize, cx: &mut Context<Self>) {
        let Some(form) = &self.form else {
            return;
        };
        match self.formed(form, column, cx) {
            Ok(filter) => {
                self.close(cx);
                self.set_filter(column, filter, cx);
            }
            Err(bad) => {
                if let Some(form) = &mut self.form {
                    form.bad = Some(bad);
                }
                cx.notify();
            }
        }
    }

    fn formed(&self, form: &Form, column: usize, cx: &App) -> Result<Option<Filter>, &'static str> {
        if form.only_empty {
            return Ok(Some(Filter::Empty { column }));
        }
        let kind = self.columns[column].kind;
        if kind == Kind::List {
            return Ok(filter_of_values(column, form.values.clone()));
        }
        let written = |field: &Option<Entity<InputState>>| {
            let value = field
                .as_ref()
                .map(|field| field.read(cx).value().trim().to_string());
            value.unwrap_or_default()
        };
        let (first, second) = (written(&form.first), written(&form.second));
        // As it was: a bar's end isn't what its field can say, and the values
        // pressed in the summary have no field.
        let empty = matches!(form.was, Some(Filter::Empty { .. }));
        if !empty && (&first, &second) == (&form.wrote.0, &form.wrote.1) {
            return Ok(form.was.clone());
        }
        let figures = figures(cx);
        let end = |typed: &str| (!typed.is_empty()).then(|| typed.to_string());
        match kind {
            Kind::Number => {
                const BAD: &str = "tables.menu.bad_number";
                let read = |typed: String| figures.read_number(&typed).ok_or(BAD);
                let from = end(&first).map(read).transpose()?;
                let to = end(&second).map(read).transpose()?;
                if from.zip(to).is_some_and(|(from, to)| from > to) {
                    return Err("tables.menu.bad_range");
                }
                let some = from.or(to).is_some();
                Ok(some.then_some(Filter::Numbers { column, from, to }))
            }
            Kind::Date => {
                const BAD: &str = "tables.menu.bad_day";
                let read = |typed: String| figures.read_day(&typed).ok_or(BAD);
                let from = end(&first).map(read).transpose()?;
                let to = end(&second).map(read).transpose()?;
                if from
                    .as_ref()
                    .zip(to.as_ref())
                    .is_some_and(|(from, to)| from > to)
                {
                    return Err("tables.menu.bad_range");
                }
                let some = from.is_some() || to.is_some();
                Ok(some.then_some(Filter::Dates { column, from, to }))
            }
            Kind::Text | Kind::List => {
                Ok(end(&first).map(|text| Filter::Contains { column, text }))
            }
        }
    }

    fn render_pop(&mut self, pop: &Pop, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (width, inside) = match pop {
            Pop::Column { column, .. } if self.form.is_some() => {
                (264., self.render_column_menu(*column, window, cx))
            }
            Pop::Column { .. } => return div().into_any_element(),
            Pop::Columns => (264., self.render_columns(cx)),
            Pop::Export => (264., self.render_export(cx)),
            Pop::Unread => (440., self.render_unread(cx)),
        };
        let most = window.viewport_size() - size(px(16.), px(16.));
        ui::island(cx)
            .w(rems(width / 16.))
            .max_w(most.width)
            .max_h(most.height)
            .p(rems(8. / 16.))
            .text_size(rems(13. / 16.))
            .child(inside)
            .into_any_element()
    }

    fn render_column_menu(
        &mut self,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Column { name, kind } = self.columns[column].clone();
        let filtered = self.query.filter_of(column).is_some();
        let sort = self.query.sort.filter(|sort| sort.column == column);
        let fixed = self.grid.fixed.contains(&column);
        let only = self.grid.shown().len() < 2;
        let Some(form) = &mut self.form else {
            return div().into_any_element();
        };
        if std::mem::take(&mut form.fresh)
            && let Some(first) = form.first.clone()
        {
            // The popover takes the keyboard as it opens: after it.
            window.defer(cx, move |window, cx| {
                first.update(cx, |first, cx| first.focus(window, cx))
            });
        }
        let field =
            |label: &'static str, id: &'static str, input: &Entity<InputState>, cx: &App| {
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, label))
                    .child(
                        ui::field()
                            .h(rems(30. / 16.))
                            .px_2()
                            .debug_selector(move || id.into())
                            .child(Input::new(input).appearance(false).small()),
                    )
            };
        let fields = match (&form.first, &form.second) {
            (Some(from), Some(to)) => h_flex()
                .gap_2()
                .child(field("tables.menu.from", "table-menu-from", from, cx))
                .child(field("tables.menu.to", "table-menu-to", to, cx))
                .into_any_element(),
            (Some(text), None) => {
                field("tables.menu.contains", "table-menu-text", text, cx).into_any_element()
            }
            _ => self.render_values(column, cx),
        };
        let form = self.form.as_ref();
        let (only_empty, bad) = form.map_or((false, None), |form| (form.only_empty, form.bad));
        let empty = (kind != Kind::List).then(|| {
            div().debug_selector(|| "table-menu-empty".into()).child(
                Checkbox::new("table-menu-empty")
                    .small()
                    .label(language::text(cx, "tables.menu.only_empty"))
                    .checked(only_empty)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        if let Some(form) = &mut this.form {
                            (form.only_empty, form.bad) = (*on, None);
                        }
                        cx.notify();
                    })),
            )
        });
        let bad = bad.map(|bad| {
            let bad = language::text(cx, bad);
            div()
                .id("table-menu-bad")
                .role(Role::Alert)
                .aria_label(bad.clone())
                .text_xs()
                .text_color(ui::danger())
                .child(bad)
        });
        let filter = v_flex()
            .gap_2()
            .p_2()
            .rounded_lg()
            .bg(ui::well())
            .child(fields)
            .children(empty)
            .children(bad)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        ActionButton::new("table-menu-apply")
                            .primary()
                            .small()
                            .label(language::text(cx, "tables.menu.apply"))
                            .debug_selector(|| "table-menu-apply".into())
                            .on_click(cx.listener(move |this, _, _, cx| this.apply(column, cx))),
                    )
                    .when(filtered, |d| {
                        d.child(
                            ActionButton::new("table-menu-drop")
                                .ghost()
                                .small()
                                .label(language::text(cx, "tables.menu.drop"))
                                .debug_selector(|| "table-menu-drop".into())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close(cx);
                                    this.set_filter(column, None, cx);
                                })),
                        )
                    }),
            );
        let way = |descending: bool, cx: &App| {
            let text = |key| language::text(cx, key);
            let way = table_ask::way_said(kind, descending, &text);
            said(cx, "tables.menu.sort", &[("way", &way)])
        };
        let item = |id: &'static str, icon: IconName, label: String, on: bool| {
            ActionButton::new(id)
                .ghost()
                .small()
                .w_full()
                .icon(Icon::new(icon))
                .label(label)
                .when(on, |button| button.text_color(ui::accent()))
                .debug_selector(move || id.into())
        };
        let is = |descending: bool| sort.is_some_and(|sort| sort.descending == descending);
        let order = |descending: bool| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.close(cx);
                this.set_sort(Some(Sort { column, descending }), cx);
            })
        };
        let (fix, pin) = match fixed {
            true => ("tables.menu.unfix", IconName::PinOff),
            false => ("tables.menu.fix", IconName::Pin),
        };
        v_flex()
            .id("table-menu")
            .max_h(window.viewport_size().height - px(32.))
            .overflow_y_scroll()
            .gap_1()
            .child(
                h_flex()
                    .px_2()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(ui::muted())
                            .child(kind_said(kind, cx)),
                    ),
            )
            .child(filter)
            .child(
                item(
                    "table-menu-up",
                    IconName::ArrowUp,
                    way(false, cx),
                    is(false),
                )
                .on_click(order(false)),
            )
            .child(
                item(
                    "table-menu-down",
                    IconName::ArrowDown,
                    way(true, cx),
                    is(true),
                )
                .on_click(order(true)),
            )
            .child(
                item(
                    "table-menu-summary",
                    IconName::ChartColumn,
                    language::text(cx, "tables.menu.summary"),
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close(cx);
                    this.summarize(column, cx);
                })),
            )
            .child(
                item("table-menu-fix", pin, language::text(cx, fix), false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.close(cx);
                        match this.grid.fixed.iter().position(|one| *one == column) {
                            Some(at) => drop(this.grid.fixed.remove(at)),
                            None => this.grid.fixed.push(column),
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                item(
                    "table-menu-hide",
                    IconName::EyeOff,
                    language::text(cx, "tables.menu.hide"),
                    false,
                )
                .disabled(only)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close(cx);
                    this.show_column(column, false, cx);
                })),
            )
            .into_any_element()
    }

    /// The values of a list with how many of each, to choose from.
    fn render_values(&self, column: usize, cx: &mut Context<Self>) -> AnyElement {
        let note = |text: String| div().px_1().text_xs().text_color(ui::muted()).child(text);
        let Some(values) = self.values.get(&column) else {
            return note(language::text(cx, "tables.menu.values.loading")).into_any_element();
        };
        let scroll = self.form.as_ref().map(|form| form.scroll.clone());
        let scroll = scroll.unwrap_or_default();
        let list = uniform_list(
            "table-menu-values",
            values.len(),
            cx.processor(move |this, lines: Range<usize>, _, cx| {
                let values = this.values.get(&column);
                let (Some(values), Some(form)) = (values, &this.form) else {
                    return Vec::new();
                };
                let lines = lines.filter_map(|at| Some((at, values.get(at)?)));
                let line = |(at, (cell, n)): (usize, &(Cell, u64))| {
                    let none = cell.is_none();
                    let name = cell.as_deref().map(table_line);
                    let name = name.unwrap_or_else(|| language::text(cx, "tables.empties"));
                    let n = figures(cx).count(*n);
                    let id = SharedString::from(format!("table-menu-value-{at}"));
                    let (selector, value) = (id.clone(), cell.clone());
                    let on = form.values.contains(cell);
                    h_flex()
                        .debug_selector(move || selector.to_string())
                        .h(rems(LINE / 16.))
                        .w_full()
                        .gap_2()
                        .child(
                            div().flex_1().min_w_0().overflow_hidden().child(
                                Checkbox::new(id)
                                    .small()
                                    .label(name.clone())
                                    .accessibility_label(format!("{name}, {n}"))
                                    .checked(on)
                                    .when(none, |d| d.italic())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(form) = &mut this.form {
                                            let now = std::mem::take(&mut form.values);
                                            form.values = toggled(now, &value);
                                        }
                                        cx.notify();
                                    })),
                            ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .pr_2()
                                .font_family(ui::mono())
                                .text_size(ui::code_rems(12.))
                                .text_color(ui::muted())
                                .child(n),
                        )
                        .into_any_element()
                };
                lines.map(line).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&scroll)
        .size_full();
        let many = values.len() >= VALUES;
        let most = figures(cx).count(values.len() as u64);
        v_flex()
            .gap_1()
            .child(
                div()
                    .relative()
                    .h(list_height(values.len()))
                    .child(list)
                    .vertical_scrollbar(&scroll),
            )
            .when(many, |d| {
                d.child(note(said(cx, "tables.menu.values.most", &[("n", &most)])))
            })
            .into_any_element()
    }

    pub(super) fn show_column(&mut self, column: usize, show: bool, cx: &mut Context<Self>) {
        // One has to stay.
        if !show && self.grid.shown().len() < 2 {
            return;
        }
        if let Some(hidden) = self.grid.hidden.get_mut(column) {
            *hidden = !show;
        }
        let shown = self.grid.shown();
        if !shown.contains(&self.grid.column) {
            self.grid.column = shown.first().copied().unwrap_or(0);
        }
        cx.notify();
    }

    fn render_columns(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let last = self.grid.shown().len() < 2;
        let any = self.grid.hidden.contains(&true);
        let list = uniform_list(
            "table-columns-list",
            self.columns.len(),
            cx.processor(move |this, lines: Range<usize>, _, cx| {
                let line = |column: usize| {
                    let Column { name, kind } = &this.columns[column];
                    let shown = !this.grid.hidden[column];
                    let id = SharedString::from(format!("table-show-{column}"));
                    let selector = id.clone();
                    h_flex()
                        .debug_selector(move || selector.to_string())
                        .h(rems(LINE / 16.))
                        .w_full()
                        .px_2()
                        .gap_2()
                        .child(
                            div().flex_1().min_w_0().overflow_hidden().child(
                                Checkbox::new(id)
                                    .small()
                                    .label(table_line(name))
                                    .checked(shown)
                                    .when(shown && last, |d| {
                                        d.tooltip(language::text(cx, "tables.show.columns.last"))
                                    })
                                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                        this.show_column(column, *on, cx)
                                    })),
                            ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(kind_said(*kind, cx)),
                        )
                        .into_any_element()
                };
                lines.map(line).collect::<Vec<_>>()
            }),
        )
        .size_full();
        v_flex()
            .gap_1()
            .child(title(language::text(cx, "tables.show.columns.title")))
            .child(div().h(list_height(self.columns.len())).child(list))
            .when(any, |d| {
                d.child(
                    ActionButton::new("table-show-all")
                        .ghost()
                        .small()
                        .label(language::text(cx, "tables.show.columns.all"))
                        .debug_selector(|| "table-show-all".into())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.grid.hidden.fill(false);
                            cx.notify();
                        })),
                )
            })
            .into_any_element()
    }

    fn render_export(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let row = |id: &'static str, key: &'static str, n: Option<u64>, cx: &App| {
            let n = n.map_or_else(|| "\u{2026}".into(), |n| figures(cx).count(n));
            ActionButton::new(id)
                .ghost()
                .small()
                .w_full()
                .label(format!("{} · {n}", language::text(cx, key)))
                .debug_selector(move || id.into())
        };
        let all = self.meta.as_ref().map(|meta| meta.rows);
        let some = self.query.narrows().then(|| {
            row("table-export-some", "tables.export.some", self.left, cx)
                .on_click(cx.listener(|this, _, _, cx| this.export(true, cx)))
        });
        v_flex()
            .gap_1()
            .child(title(language::text(cx, "tables.export.title")))
            .children(some)
            .child(
                row("table-export-all", "tables.export.all", all, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.export(false, cx))),
            )
            .child(
                div()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "tables.export.note")),
            )
            .into_any_element()
    }

    fn render_unread(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(meta) = &self.meta else {
            return div().into_any_element();
        };
        let count = |n: u64| figures(cx).count(n);
        let text = |key| language::text(cx, key);
        let why = |why: &Why| match why {
            Why::Cells(n) => {
                let columns = table_ask::columns_said(meta.columns.len() as u64, &text);
                let values = [("n", &*count(*n as u64)), ("columns", &columns)];
                said(cx, "tables.unread.cells", &values)
            }
            Why::Kind(column) => said(cx, "tables.unread.kind", &[("column", column)]),
            Why::Other(why) if why == OPEN_QUOTE => text("tables.unread.open_quote"),
            Why::Other(why) => why.clone(),
        };
        let rows = meta.unread.iter().enumerate().map(|(at, unread)| {
            let Unread {
                line,
                text,
                why: of,
            } = unread;
            let place = said(cx, "tables.unread.line", &[("n", &count(*line))]);
            let (why, text) = (why(of), table_line(text));
            ui::well_box()
                .id(SharedString::from(format!("table-unread-{at}")))
                .role(Role::ListItem)
                .aria_label(format!("{place}, {why}, {text}"))
                .flex_none()
                .p_2()
                .gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(place))
                .child(div().text_color(ui::muted()).child(why))
                .child(div().text_color(ui::info()).child(text))
        });
        let more = (meta.unread.len() as u64) < meta.unread_total;
        let (n, total) = (count(meta.unread.len() as u64), count(meta.unread_total));
        let more = more.then(|| {
            let values = [("n", n.as_str()), ("total", total.as_str())];
            div()
                .debug_selector(|| "table-unread-more".into())
                .child(said(cx, "tables.unread.more", &values))
        });
        v_flex()
            .gap_2()
            .child(title(table_ask::counted(
                meta.unread_total,
                "tables.unread.one",
                "tables.unread.many",
                &text,
            )))
            .child(
                v_flex()
                    .px_2()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(text("tables.unread.note"))
                    .children(more),
            )
            .child(
                v_flex()
                    .id("table-unread-list")
                    .max_h(rems(360. / 16.))
                    .gap_2()
                    .scroll_y()
                    .children(rows),
            )
            .into_any_element()
    }

    /// The whole text of a cell.
    pub(super) fn render_whole(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let whole = self.whole.as_ref()?;
        let name = self.columns.get(whole.column)?.name.clone();
        let number = figures(cx).count(whole.number);
        let long = whole.text.chars().nth(WHOLE).is_some();
        let text: String = whole.text.chars().take(WHOLE).collect();
        let note = long.then(|| {
            let n = figures(cx).count(WHOLE as u64);
            div().px_2().text_xs().text_color(ui::muted()).child(said(
                cx,
                "tables.cell.long",
                &[("n", &n)],
            ))
        });
        let wide = text.chars().count() > 60;
        let whole = ui::island(cx)
            .id("table-whole")
            .debug_selector(|| "table-whole".into())
            .role(Role::Dialog)
            .aria_label(text.clone())
            .track_focus(&whole.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "escape" | "enter" | "space") {
                    this.close_whole(false, window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.close_whole(true, window, cx);
            }))
            .occlude()
            .w(rems(if wide { 440. } else { 264. } / 16.))
            .p(rems(8. / 16.))
            .text_size(rems(13. / 16.))
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .px_2()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(table_line(&name)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(ui::muted())
                                    .child(said(cx, "tables.cell.row", &[("n", &number)])),
                            ),
                    )
                    .child(
                        div()
                            .id("table-whole-text")
                            .max_h(rems(280. / 16.))
                            .px_2()
                            .scroll_y()
                            .child(text),
                    )
                    .children(note)
                    .child(
                        h_flex().px_1().child(
                            ActionButton::new("table-whole-copy")
                                .small()
                                .icon(Icon::new(IconName::Copy))
                                .label(language::text(cx, "tables.copy"))
                                .debug_selector(|| "table-whole-copy".into())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(whole) = &this.whole {
                                        let text = whole.text.clone();
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                        this.said =
                                            Some(language::text(cx, "tables.copied").into());
                                    }
                                    this.close_whole(false, window, cx);
                                })),
                        ),
                    ),
            );
        Some(whole.into_any_element())
    }

    /// The rows as a spreadsheet takes them, with the columns in sight.
    pub(super) fn tabbed(&self, rows: &[Row]) -> String {
        tabbed(&self.columns, &self.grid.shown(), rows)
    }
}

/// A text of the table in one line of a list.
pub(super) fn table_line(text: &str) -> String {
    gentle_core::text::first_line(text, 200)
}

fn title(text: String) -> Div {
    div()
        .px_2()
        .pt_1()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}
