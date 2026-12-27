//! The panel at the right: how a column is, and the rows by groups. Only
//! what is in sight is worked out, and again when the filters change; what
//! it said stays dimmed until then.

use gentle_core::table_ask::day_of;
use gentle_core::table_query::{Bar, Shape};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::menu::{filter_of_bar, filter_of_group, table_line, values_of};
use super::*;
use crate::shared::button::ActionButton;
use crate::shared::ui::ScrollArea as _;

/// The groups and the repeated values shown, at most.
const GROUPS: usize = 14;
const TOP: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Summary,
    Group,
}

/// What it shows, by what it was worked out from.
#[derive(Clone, Debug, PartialEq)]
enum Key {
    Summary(Query, usize),
    Groups(Query, usize, Measure),
}

/// How a column is, with how it spreads without its own filter: the other
/// bars stay there to choose.
struct Summed {
    figures: Summary,
    shape: Shape,
}

enum Answer {
    Summary(Summed),
    Groups(Groups),
}

pub(super) struct Panel {
    pub open: bool,
    /// It goes over the grid, for want of room beside it.
    pub over: bool,
    tab: Tab,
    column: usize,
    by: usize,
    measure: Measure,
    /// The last answer of each tab.
    summary: Option<(Key, Summed)>,
    groups: Option<(Key, Groups)>,
    problem: Option<Problem>,
    working: Option<(Key, Task<()>)>,
}

impl Panel {
    pub fn new() -> Self {
        Self {
            open: false,
            over: false,
            tab: Tab::Summary,
            column: 0,
            by: 0,
            measure: Measure::Count,
            summary: None,
            groups: None,
            problem: None,
            working: None,
        }
    }

    /// The rows are others: nothing it says is known.
    pub fn forget(&mut self) {
        self.summary = None;
        self.groups = None;
        self.working = None;
        self.problem = None;
    }

    /// For another table: the first column of numbers, and by the first list.
    pub fn choose_for(&mut self, columns: &[Column]) {
        self.forget();
        let first = |kind| columns.iter().position(|column| column.kind == kind);
        self.column = first(Kind::Number).unwrap_or(0);
        self.by = first(Kind::List).unwrap_or(0);
        self.measure = Measure::Count;
    }

    /// Whether it shows the summary of `column`.
    pub fn about(&self, column: usize) -> bool {
        self.open && self.tab == Tab::Summary && self.column == column
    }

    /// Its summary goes with the cell pressed, while it is beside the grid.
    pub fn follow(&mut self, column: usize) {
        if self.open && !self.over && self.tab == Tab::Summary {
            self.column = column;
        }
    }

    /// Let go of what is being worked out: something else asks for summaries.
    pub fn pause(&mut self) {
        self.working = None;
    }

    /// What it should show now.
    fn key(&self, query: &Query) -> Key {
        // The order changes no figure.
        let query = Query {
            sort: None,
            ..query.clone()
        };
        match self.tab {
            Tab::Summary => Key::Summary(query, self.column),
            Tab::Group => Key::Groups(query, self.by, self.measure),
        }
    }

    /// What it has to show.
    fn known(&self) -> Option<&Key> {
        match self.tab {
            Tab::Summary => self.summary.as_ref().map(|(key, _)| key),
            Tab::Group => self.groups.as_ref().map(|(key, _)| key),
        }
    }
}

/// Both steps of a summary: the figures of what is left, and how the column
/// spreads without its own filter.
fn summed(data: &dyn TableData, query: &Query, column: usize) -> Result<Summed, Problem> {
    let mut figures = data.summary(query, column)?;
    let mut others = query.clone();
    others.set_filter(column, None);
    let shape = match others == *query {
        true => std::mem::replace(&mut figures.shape, Shape::Values(Vec::new())),
        false => data.summary(&others, column)?.shape,
    };
    Ok(Summed { figures, shape })
}

impl TableView {
    /// Work out what the panel shows, when it shows and isn't known.
    pub(super) fn read_panel(&mut self, cx: &mut Context<Self>) {
        // A question to the agent asks for summaries of its own.
        if !self.panel.open || self.waits() || self.columns.is_empty() || self.asking() {
            return;
        }
        let key = self.panel.key(&self.query);
        if self.panel.known() == Some(&key) {
            return;
        }
        match &self.panel.working {
            Some((working, _)) if *working == key => return,
            // Nothing stops them: the ones wanted by then go after.
            Some((Key::Groups(..), _)) if matches!(key, Key::Groups(..)) => return,
            _ => {}
        }
        self.panel.problem = None;
        let wanted = key.clone();
        let asked = self.ask(cx, move |data| match &wanted {
            Key::Summary(query, column) => summed(data, query, *column).map(Answer::Summary),
            Key::Groups(query, by, measure) => {
                let groups = data.groups(query, *by, *measure, GROUPS);
                groups.map(Answer::Groups)
            }
        });
        let of = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let answer = asked.await;
            if matches!(answer, Err(Problem::Superseded)) {
                cx.background_executor().timer(AGAIN).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.panel.working = None;
                cx.notify();
                let late = this.panel.key(&this.query) != of;
                match answer {
                    // For what isn't shown any more.
                    _ if late => {}
                    Ok(Answer::Summary(summed)) => this.panel.summary = Some((of, summed)),
                    Ok(Answer::Groups(groups)) => this.panel.groups = Some((of, groups)),
                    Err(Problem::Superseded) => {}
                    Err(problem) => {
                        this.panel.problem = Some(problem);
                        return;
                    }
                }
                this.read_panel(cx);
            });
        });
        self.panel.working = Some((key, task));
    }

    /// Open or close it, as the user asks.
    pub(super) fn turn_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = !self.panel.open;
        self.set_panel(open, cx);
        // Its button may be gone, or under it.
        window.focus(&self.focus, cx);
        cx.emit(TableEvent::Panel(open));
    }

    /// Open it on the summary of `column`.
    pub(super) fn summarize(&mut self, column: usize, cx: &mut Context<Self>) {
        (self.panel.tab, self.panel.column) = (Tab::Summary, column);
        if !self.panel.open {
            cx.emit(TableEvent::Panel(true));
        }
        self.set_panel(true, cx);
    }

    fn change_panel(&mut self, change: impl FnOnce(&mut Panel), cx: &mut Context<Self>) {
        change(&mut self.panel);
        self.read_panel(cx);
        cx.notify();
    }

    /// Escape closes it while it is over the grid.
    pub(super) fn close_over(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let there = self.panel.open && self.panel.over;
        if there {
            self.turn_panel(window, cx);
        }
        there
    }

    pub(super) fn render_panel(
        &self,
        width: Rems,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tabs = [
            ("table-tab-summary", "tables.panel", Tab::Summary),
            ("table-tab-group", "tables.panel.group", Tab::Group),
        ];
        let tabs = tabs.map(|(id, name, tab)| self.render_tab(id, name, tab, cx));
        let body = if self.waits() {
            note(language::text(cx, "tables.panel.waits"))
                .debug_selector(|| "table-panel-waits".into())
                .into_any_element()
        } else if self.columns.is_empty() {
            div().into_any_element()
        } else {
            let former = self.panel.known() != Some(&self.panel.key(&self.query));
            let problem = self.panel.problem.as_ref();
            let problem =
                problem.map(|problem| note(problem_said(problem, cx)).text_color(ui::danger()));
            let (choose, told) = match self.panel.tab {
                Tab::Summary => (self.render_column_choice(cx), self.render_summary(cx)),
                Tab::Group => (self.render_group_choices(cx), self.render_groups(cx)),
            };
            let told = told.map(|told| {
                div()
                    .when(former, |d| {
                        d.opacity(0.5)
                            .debug_selector(|| "table-panel-former".into())
                    })
                    .child(told)
            });
            v_flex()
                .gap_3()
                .child(choose)
                .children(problem)
                .children(told)
                .into_any_element()
        };
        v_flex()
            .id("table-panel")
            .debug_selector(|| "table-panel".into())
            .role(Role::Complementary)
            .aria_label(language::text(cx, "tables.panel"))
            .flex_none()
            .w(width)
            .h_full()
            .border_l_1()
            .border_color(ui::border())
            .text_size(rems(13. / 16.))
            .child(
                h_flex()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(ui::border())
                    .child(
                        h_flex()
                            .id("table-tabs")
                            .role(Role::TabList)
                            .aria_label(language::text(cx, "tables.panel.tabs"))
                            .p(px(2.))
                            .gap(px(2.))
                            .rounded_lg()
                            .bg(ui::well())
                            .border_1()
                            .border_color(ui::border())
                            .children(tabs),
                    )
                    .child(div().flex_1())
                    .child(ui::tab_stop(
                        ActionButton::new("table-panel-close")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::X))
                            .tooltip(language::text(cx, "tables.panel.close"))
                            .debug_selector(|| "table-panel-close".into())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.turn_panel(window, cx)),
                            ),
                    )),
            )
            .child(
                div()
                    .id("table-panel-body")
                    .flex_1()
                    .min_h_0()
                    .scroll_y()
                    .px_4()
                    .py_3()
                    .child(body),
            )
    }

    /// A tab, in the look of the app's segmented choices.
    fn render_tab(
        &self,
        id: &'static str,
        name: &'static str,
        tab: Tab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = self.panel.tab == tab;
        let name = language::text(cx, name);
        div()
            .id(id)
            .debug_selector(move || id.into())
            .role(Role::Tab)
            .aria_label(name.clone())
            .aria_selected(on)
            .px_3()
            .py(px(4.))
            .rounded_md()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .cursor_pointer()
            .text_xs()
            .when(on, |d| {
                d.bg(ui::raised())
                    .border_color(ui::accent().opacity(0.4))
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(!on, |d| {
                d.text_color(ui::muted())
                    .hover(|d| d.bg(ui::surface_hover()))
            })
            .tab_index(0)
            .focus_visible(|d| d.border_color(ui::petal()))
            .on_click(
                cx.listener(move |this, _, _, cx| this.change_panel(|panel| panel.tab = tab, cx)),
            )
            .child(name)
            .into_any_element()
    }

    /// A list to choose one of `options` from, under its name.
    fn choice(
        &self,
        id: &'static str,
        label: String,
        options: Vec<(String, usize)>,
        now: usize,
        choose: impl Fn(&mut Panel, usize) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let chosen = options.iter().find(|(_, option)| *option == now);
        let chosen = chosen.map(|(name, _)| name.clone()).unwrap_or_default();
        let view = cx.weak_entity();
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .text_xs()
            .text_color(ui::muted())
            .child(label.clone())
            .child(
                ui::tab_stop(
                    ActionButton::new(id)
                        .small()
                        .w_full()
                        .label(chosen)
                        .tooltip(label)
                        .dropdown_caret(true)
                        .debug_selector(move || id.into()),
                )
                .dropdown_menu(move |menu, _, _| {
                    let menu = menu.scrollable(true).max_h(px(320.));
                    options.iter().fold(menu, |menu, (name, option)| {
                        let (view, choose, option) = (view.clone(), choose.clone(), *option);
                        menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(option == now)
                                .on_click(move |_, _, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.change_panel(|panel| choose(panel, option), cx)
                                    });
                                }),
                        )
                    })
                }),
            )
    }

    /// The columns to choose from, as `which` allows.
    fn columns_of(&self, which: impl Fn(Kind) -> bool) -> Vec<(String, usize)> {
        let columns = self.columns.iter().enumerate();
        let columns = columns.filter(|(_, column)| which(column.kind));
        columns
            .map(|(at, column)| (table_line(&column.name), at))
            .collect()
    }

    fn render_column_choice(&self, cx: &mut Context<Self>) -> AnyElement {
        self.choice(
            "table-panel-column",
            language::text(cx, "tables.panel.column"),
            self.columns_of(|_| true),
            self.panel.column,
            |panel, column| panel.column = column,
            cx,
        )
        .into_any_element()
    }

    fn render_group_choices(&self, cx: &mut Context<Self>) -> AnyElement {
        let numbers = self.columns_of(|kind| kind == Kind::Number);
        let mut measures = vec![(language::text(cx, "tables.group.count"), 0)];
        if !numbers.is_empty() {
            measures.push((language::text(cx, "tables.group.sum"), 1));
            measures.push((language::text(cx, "tables.group.average"), 2));
        }
        let (now, of) = match self.panel.measure {
            Measure::Count => (0, None),
            Measure::Sum(of) => (1, Some(of)),
            Measure::Average(of) => (2, Some(of)),
        };
        let first = numbers.first().map(|(_, column)| *column);
        let first = of.or(first).unwrap_or(0);
        let by = self.choice(
            "table-group-by",
            language::text(cx, "tables.group.by"),
            self.columns_of(|_| true),
            self.panel.by,
            |panel, column| panel.by = column,
            cx,
        );
        let measure = self.choice(
            "table-group-measure",
            language::text(cx, "tables.group.measure"),
            measures,
            now,
            move |panel, chosen| {
                panel.measure = match chosen {
                    1 => Measure::Sum(first),
                    2 => Measure::Average(first),
                    _ => Measure::Count,
                }
            },
            cx,
        );
        let of = of.map(|of| {
            self.choice(
                "table-group-of",
                language::text(cx, "tables.group.of"),
                numbers,
                of,
                |panel, column| {
                    panel.measure = match panel.measure {
                        Measure::Average(_) => Measure::Average(column),
                        _ => Measure::Sum(column),
                    }
                },
                cx,
            )
        });
        v_flex()
            .gap_2()
            .child(by)
            .child(h_flex().gap_2().child(measure).children(of))
            .into_any_element()
    }

    /// Of which rows the figures are.
    fn of_said(&self, cx: &App) -> String {
        match self.left {
            Some(left) if self.query.narrows() => {
                let rows = rows_said(left, cx);
                said(cx, "tables.panel.of_some", &[("rows", &rows)])
            }
            _ => language::text(cx, "tables.panel.of_all"),
        }
    }

    fn render_summary(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (Key::Summary(_, column), summed) = self.panel.summary.as_ref()? else {
            return None;
        };
        let (column, told) = (*column, &summed.figures);
        let Column { name, kind } = self.columns.get(column)?;
        let (kind, wrote) = (*kind, figures(cx));
        let rows = self.left.unwrap_or(0);
        let empty = match told.empty {
            0 => "0".to_string(),
            n => {
                let percent = n as f64 * 100. / rows.max(1) as f64;
                let percent = wrote.number((percent * 10.).round() / 10.);
                let n = wrote.count(n);
                let share = [("n", n.as_str()), ("percent", percent.as_str())];
                said(cx, "tables.panel.top.share", &share)
            }
        };
        let least = told.least.as_deref().map(table_line);
        let most = told.most.as_deref().map(table_line);
        let average = told.average.map(|average| wrote.number(average));
        let facts = [
            ("tables.panel.type", Some(kind_said(kind, cx))),
            ("tables.panel.empty", Some(empty)),
            ("tables.panel.different", Some(wrote.count(told.different))),
            ("tables.panel.least", least),
            ("tables.panel.most", most),
            ("tables.panel.average", average),
        ];
        let facts: Vec<(&'static str, String)> = facts
            .into_iter()
            .filter_map(|(name, value)| Some((name, value?)))
            .collect();
        let of = self.of_said(cx);
        let mut heard = vec![name.clone(), of.clone()];
        let mut lines = Vec::new();
        for (fact, value) in facts {
            let name = language::text(cx, fact);
            heard.push(format!("{name} {value}"));
            let line = h_flex()
                .justify_between()
                .gap_3()
                .child(div().flex_none().text_color(ui::muted()).child(name));
            let value = code(value).min_w_0().truncate();
            lines.push(if fact == "tables.panel.empty" && told.empty > 0 {
                let see = SharedString::from(language::text(cx, "tables.panel.empty.see"));
                let tip = see.clone();
                line.child(
                    pressable("table-empties".into(), see)
                        .rounded_md()
                        .text_color(ui::accent())
                        .tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.turn_filter(Filter::Empty { column }, cx)
                        }))
                        .child(value),
                )
            } else {
                line.child(value)
            });
        }
        let spread = match &summed.shape {
            Shape::Bars(bars) if !bars.is_empty() => Some(self.render_bars(column, kind, bars, cx)),
            Shape::Values(values) if !values.is_empty() => {
                let kept = values_of(self.query.filter_of(column));
                let unique = told.different > 1 && values.iter().all(|(_, n)| *n < 2);
                Some(match unique && kept.is_empty() {
                    true => note(language::text(cx, "tables.panel.unique")).into_any_element(),
                    false => self.render_top(column, values, cx),
                })
            }
            _ if rows > told.empty => None,
            _ => Some(note(language::text(cx, "tables.panel.no_values")).into_any_element()),
        };
        let told = v_flex()
            .id("table-summary")
            .role(Role::Group)
            .aria_label(heard.join(", "))
            .gap_3()
            .child(note(of))
            .child(v_flex().gap_1().children(lines))
            .children(spread);
        Some(told.into_any_element())
    }

    /// How numbers or days spread: each bar keeps its rows.
    fn render_bars(
        &self,
        column: usize,
        kind: Kind,
        bars: &[Bar],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let wrote = figures(cx);
        let end = |n: f64| match kind {
            Kind::Date => wrote.day(&day_of(n)),
            _ => wrote.exact(n),
        };
        let now = self.query.filter_of(column);
        let last = bars.len() - 1;
        let filters = bars.iter().enumerate();
        let filters = filters.map(|(at, bar)| filter_of_bar(column, kind, bar, at == last));
        let filters: Vec<Filter> = filters.collect();
        let chosen = filters.iter().any(|filter| Some(filter) == now);
        let most = bars.iter().map(|bar| bar.count).max().unwrap_or(0).max(1);
        let ends = [end(bars[0].from), end(bars[last].to)];
        let mut drawn = Vec::new();
        for (at, (bar, filter)) in bars.iter().zip(filters).enumerate() {
            let on = Some(&filter) == now;
            let (from, to, rows) = (end(bar.from), end(bar.to), rows_said(bar.count, cx));
            let values = [
                ("from", from.as_str()),
                ("to", to.as_str()),
                ("rows", rows.as_str()),
            ];
            let label = SharedString::from(said(cx, "tables.panel.bar", &values));
            let tip = label.clone();
            let color = match (on, chosen) {
                (true, _) => ui::accent(),
                (_, true) => ui::faint(),
                _ => ui::info(),
            };
            drawn.push(
                pressable(format!("table-bar-{at}").into(), label)
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .px(px(1.))
                    .rounded_t_md()
                    .tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.turn_filter(filter.clone(), cx)),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(relative(bar.count as f32 / most as f32))
                            .min_h(px(2.))
                            .rounded_t(px(3.))
                            .bg(color),
                    ),
            );
        }
        v_flex()
            .gap_1()
            .child(heading(language::text(cx, "tables.panel.spread")))
            .child(
                h_flex()
                    .items_end()
                    .h(rems(104. / 16.))
                    .border_b_1()
                    .border_color(ui::border_strong())
                    .children(drawn),
            )
            .child(
                h_flex()
                    .justify_between()
                    .children(ends.map(|end| code(end).text_color(ui::muted()))),
            )
            .child(note(language::text(cx, "tables.panel.spread.note")))
            .into_any_element()
    }

    /// The most repeated values: each keeps its rows.
    fn render_top(
        &self,
        column: usize,
        values: &[(Cell, u64)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let own = self.query.filter_of(column);
        let kept = values_of(own);
        let wrote = figures(cx);
        // How many rows there are without this column's filter isn't told: the
        // values are of those, and what they add up to is the nearest.
        let told: u64 = values.iter().map(|(_, n)| n).sum();
        let left = self.left.filter(|_| own.is_none()).unwrap_or(told);
        let whole = left.max(told).max(1);
        let mut rows = Vec::new();
        for (at, (cell, n)) in values.iter().take(TOP).enumerate() {
            let percent = wrote.number((*n as f64 * 100. / whole as f64).round());
            let count = wrote.count(*n);
            let share = [("n", count.as_str()), ("percent", percent.as_str())];
            let share = said(cx, "tables.panel.top.share", &share);
            let part = *n as f32 / whole as f32;
            let (value, on) = (cell.clone(), kept.contains(cell));
            rows.push(
                meter(format!("table-top-{at}"), cell, share, part, on, cx).on_click(
                    cx.listener(move |this, _, _, cx| this.turn_value(column, &value, cx)),
                ),
            );
        }
        v_flex()
            .gap_1()
            .child(heading(language::text(cx, "tables.panel.top")))
            .child(v_flex().mx(rems(-6. / 16.)).children(rows))
            .child(note(language::text(cx, "tables.panel.top.note")))
            .into_any_element()
    }

    /// What the groups are given by, in words.
    fn measure_said(&self, measure: Measure, cx: &App) -> String {
        let of = |text, column: usize| {
            let name = self.columns.get(column).map(|column| column.name.as_str());
            said(cx, text, &[("column", name.unwrap_or_default())])
        };
        match measure {
            Measure::Count => language::text(cx, "tables.group.rows"),
            Measure::Sum(column) => of("tables.group.sum_of", column),
            Measure::Average(column) => of("tables.group.average_of", column),
        }
    }

    fn render_groups(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (Key::Groups(_, by, measure), Groups { rows, total }) = self.panel.groups.as_ref()?
        else {
            return None;
        };
        let (by, measure) = (*by, *measure);
        let Column { name, kind } = self.columns.get(by)?;
        if rows.is_empty() {
            return Some(note(language::text(cx, "tables.group.none")).into_any_element());
        }
        let wrote = figures(cx);
        let now = self.query.filter_of(by);
        let most = rows.iter().map(|(_, n)| n.abs()).fold(1e-9, f64::max);
        let mut groups = Vec::new();
        for (at, (cell, n)) in rows.iter().enumerate() {
            let days = filter_of_group(by, *kind, cell);
            let on = match &days {
                Some(days) => now == Some(days),
                None => values_of(now).contains(cell),
            };
            let value = cell.clone();
            let part = (n.abs() / most) as f32;
            groups.push(
                meter(
                    format!("table-group-{at}"),
                    cell,
                    wrote.number(*n),
                    part,
                    on,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| match &days {
                    Some(days) => this.turn_filter(days.clone(), cx),
                    None => this.turn_value(by, &value, cx),
                })),
            );
        }
        let head = h_flex()
            .justify_between()
            .gap_3()
            .text_xs()
            .text_color(ui::muted())
            .child(div().min_w_0().truncate().child(table_line(name)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(self.measure_said(measure, cx)),
            );
        let more = ((rows.len() as u64) < *total).then(|| {
            let (n, total) = (wrote.count(rows.len() as u64), wrote.count(*total));
            let values = [("n", n.as_str()), ("total", total.as_str())];
            note(said(cx, "tables.group.more", &values))
        });
        let told = v_flex()
            .gap_2()
            .child(note(self.of_said(cx)))
            .child(head)
            .child(v_flex().mx(rems(-6. / 16.)).children(groups))
            .children(more)
            .child(note(language::text(cx, "tables.group.note")))
            .child(
                h_flex().child(ui::tab_stop(
                    ActionButton::new("table-group-copy")
                        .small()
                        .icon(Icon::new(IconName::Copy))
                        .label(language::text(cx, "tables.group.copy"))
                        .debug_selector(|| "table-group-copy".into())
                        .on_click(cx.listener(|this, _, _, cx| this.copy_groups(cx))),
                )),
            );
        Some(told.into_any_element())
    }

    fn copy_groups(&mut self, cx: &mut Context<Self>) {
        let Some((Key::Groups(_, by, measure), groups)) = &self.panel.groups else {
            return;
        };
        let Some(by) = self.columns.get(*by).cloned() else {
            return;
        };
        let wrote = figures(cx);
        let measure = Column {
            name: self.measure_said(*measure, cx),
            kind: Kind::Number,
        };
        let rows = groups.rows.iter().zip(1..);
        let rows = rows.map(|((cell, n), number)| Row {
            number,
            cells: vec![cell.clone(), Some(wrote.plain(*n))],
        });
        let rows: Vec<Row> = rows.collect();
        let text = table_ask::tabbed(&[by, measure], &[0, 1], &rows);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.said = Some(language::text(cx, "tables.copied").into());
        cx.notify();
    }
}

fn note(text: String) -> Div {
    div().text_xs().text_color(ui::muted()).child(text)
}

fn heading(text: String) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ui::champagne())
        .child(text)
}

fn code(text: String) -> Div {
    div()
        .font_family(ui::mono())
        .text_size(ui::code_rems(12.))
        .child(text)
}

/// Something of the panel that filters as it is pressed.
fn pressable(id: SharedString, label: SharedString) -> Stateful<Div> {
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .role(Role::Button)
        .aria_label(label)
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .tab_index(0)
        .focus_visible(|d| d.border_color(ui::petal()))
        .cursor_pointer()
        .hover(|d| d.bg(ui::surface_hover()))
}

/// A value, its figure and a bar of its part of the whole.
fn meter(id: String, cell: &Cell, figure: String, part: f32, on: bool, cx: &App) -> Stateful<Div> {
    let name = cell.as_deref().map(table_line);
    let name = name.unwrap_or_else(|| language::text(cx, "tables.empties"));
    let tip = SharedString::from(name.clone());
    pressable(id.into(), format!("{name}: {figure}").into())
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .flex()
        .flex_col()
        .gap(px(2.))
        .px(rems(6. / 16.))
        .py(rems(4. / 16.))
        .rounded_md()
        .tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
        .child(
            h_flex()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(on, |d| d.text_color(ui::accent()))
                        .child(name),
                )
                .child(code(figure).flex_none().text_color(ui::muted())),
        )
        .child(
            div()
                .w_full()
                .h(px(5.))
                .rounded_full()
                .bg(ui::well())
                .child(
                    div()
                        .h_full()
                        .w(relative(part.clamp(0., 1.)))
                        .min_w(px(2.))
                        .rounded_full()
                        .bg(if on { ui::accent() } else { ui::info() }),
                ),
        )
}
