//! The schemas and the tables at the left, with a filter. Its keys are the
//! app's lists' own: up and down, Home and End, left and right to fold, Enter
//! to show.

use gentle_core::list_nav;
use gentle_core::table_ask::found;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::render::icon_action;
use super::words::{about_rows, figures, kind_icon, kind_name};
use super::*;

/// A row's height, px at 100 %.
const ROW: f32 = 28.;

#[derive(Default)]
pub(super) struct Tree {
    search: Option<Field>,
    query: String,
    /// The row the keys are on.
    cursor: Option<Line>,
    scroll: UniformListScrollHandle,
    focus: Option<FocusHandle>,
}

/// A row, by what it is and not by its place.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Line {
    Schema(String),
    Table(TableId),
}

/// The rows, from top to bottom: without a schema when there is only one.
fn lines(catalog: &Catalog, folded: &[String], query: &str) -> Vec<(Line, Option<usize>)> {
    let query = query.trim();
    let several = catalog.tables.first().is_some_and(|first| {
        catalog
            .tables
            .iter()
            .any(|one| one.id.schema != first.id.schema)
    });
    let mut rows = Vec::new();
    let mut schema: Option<&str> = None;
    for (at, table) in catalog.tables.iter().enumerate() {
        let id = &table.id;
        if !query.is_empty() && found(&id.name, query).is_none() {
            continue;
        }
        if several && schema != Some(&id.schema) {
            schema = Some(&id.schema);
            rows.push((Line::Schema(id.schema.clone()), None));
        }
        // A search looks in the folded ones too.
        if several && query.is_empty() && folded.contains(&id.schema) {
            continue;
        }
        rows.push((Line::Table(id.clone()), Some(at)));
    }
    rows
}

impl DatabaseView {
    fn tree_lines(&self) -> Vec<(Line, Option<usize>)> {
        let Some(open) = self.now() else {
            return Vec::new();
        };
        let folded = self.work().map(|work| work.folded.as_slice());
        let catalog = open.catalog.as_ref();
        catalog.map_or(Vec::new(), |catalog| {
            lines(catalog, folded.unwrap_or_default(), &open.tree.query)
        })
    }

    fn fold(&mut self, schema: &str, cx: &mut Context<Self>) {
        let schema = schema.to_string();
        self.keep(cx, |work| {
            match work.folded.iter().position(|one| *one == schema) {
                Some(at) => drop(work.folded.remove(at)),
                None => work.folded.push(schema),
            }
        });
    }

    /// Enter, or a press: a table shows, a schema folds.
    fn press_line(&mut self, line: Line, cx: &mut Context<Self>) {
        if let Some(open) = self.now_mut() {
            open.tree.cursor = Some(line.clone());
        }
        match line {
            Line::Schema(schema) => self.fold(&schema, cx),
            Line::Table(table) => self.choose(table, cx),
        }
    }

    /// Put the keys on the row at `at`, in sight.
    fn point_at(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        let lines = self.tree_lines();
        let Some((at, (line, _))) = at.and_then(|at| Some((at, lines.get(at)?.clone()))) else {
            return;
        };
        if let Some(open) = self.now_mut() {
            open.tree.cursor = Some(line);
            open.tree.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn tree_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let pressed = &event.keystroke;
        if pressed.modifiers.modified() {
            return;
        }
        let lines = self.tree_lines();
        let cursor = self.now().and_then(|open| open.tree.cursor.clone());
        let at = lines
            .iter()
            .position(|(line, _)| Some(line) == cursor.as_ref());
        let all = vec![true; lines.len()];
        match pressed.key.as_str() {
            "down" => self.point_at(list_nav::next(at, &all), cx),
            "up" => self.point_at(list_nav::prev(at, &all), cx),
            "home" => self.point_at(list_nav::first(&all), cx),
            "end" => self.point_at(list_nav::last(&all), cx),
            "enter" | "space" => {
                if let Some(line) = cursor {
                    self.press_line(line, cx);
                }
            }
            way @ ("left" | "right") => {
                let folded = |schema: &str| {
                    let work = self.work();
                    work.is_some_and(|work| work.folded.iter().any(|one| one == schema))
                };
                match cursor {
                    Some(Line::Schema(schema)) if folded(&schema) == (way == "right") => {
                        self.fold(&schema, cx)
                    }
                    Some(Line::Table(table)) if way == "left" => {
                        let own = Line::Schema(table.schema);
                        let at = lines.iter().position(|(line, _)| *line == own);
                        self.point_at(at, cx);
                    }
                    _ => {}
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The keyboard goes from the filter to the rows.
    fn enter_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self
            .tree_lines()
            .iter()
            .position(|(line, _)| matches!(line, Line::Table(_)));
        self.point_at(first, cx);
        let focus = self.now().and_then(|open| open.tree.focus.clone());
        if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
    }

    fn tree_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let hint = language::text(cx, "database.tree.filter").into();
        let mut known = None;
        let mut now = String::new();
        if let Some(open) = self.now_mut() {
            known = open.tree.search.take();
            now = open.tree.query.clone();
        }
        let typed = |this: &mut Self, value: String, event: &InputEvent, cx: &mut Context<Self>| {
            if matches!(event, InputEvent::Change)
                && let Some(open) = this.now_mut()
            {
                open.tree.query = value;
                open.tree.cursor = None;
                cx.notify();
            }
        };
        let input = Self::field(&mut known, hint, &now, false, typed, window, cx);
        if let Some(open) = self.now_mut() {
            open.tree.search = known;
        }
        input
    }

    pub(super) fn render_tree(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tree = v_flex()
            .debug_selector(|| "database-tree".into())
            .size_full()
            .min_h_0();
        let Some(open) = self.now().filter(|open| open.catalog.is_some()) else {
            let connecting = self
                .now()
                .is_some_and(|open| open.state == State::Connecting);
            let text = match connecting {
                true => language::text(cx, "database.tree.reading"),
                false => language::text(cx, "database.tree.off"),
            };
            return tree.child(
                h_flex()
                    .p_3()
                    .gap_2()
                    .text_size(rems(13. / 16.))
                    .text_color(ui::muted())
                    .when(connecting, |d| d.child(Spinner::new().small()))
                    .child(div().min_w_0().child(text)),
            );
        };
        let (busy, on) = (open.refreshing.is_some(), open.state == State::On);
        let input = self.tree_search(window, cx);
        let label = language::text(cx, "database.tree.filter");
        let top = h_flex()
            .flex_none()
            .gap_1()
            .p_2()
            .child(
                ui::field()
                    .debug_selector(|| "database-filter".into())
                    .h(rems(30. / 16.))
                    .flex_1()
                    .min_w_0()
                    .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        let plain = !event.keystroke.modifiers.modified();
                        if plain && event.keystroke.key == "down" {
                            cx.stop_propagation();
                            this.enter_tree(window, cx);
                        }
                    }))
                    .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .small()
                            .aria_label(label),
                    ),
            )
            .child(
                icon_action(
                    "database-refresh",
                    IconName::RefreshCw,
                    language::text(cx, "database.tree.refresh"),
                )
                .ghost()
                .loading(busy)
                .disabled(!on)
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            );
        let count = self.tree_lines().len();
        let own = self.now_mut().map(|open| &mut open.tree);
        let Some(own) = own else { return tree };
        let scroll = own.scroll.clone();
        let searched = !own.query.trim().is_empty();
        let focus = own.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        if count == 0 {
            let none = match searched {
                true => language::text(cx, "database.tree.none"),
                false => language::text(cx, "database.tree.empty"),
            };
            return tree.child(top).child(
                div()
                    .id("database-tree-none")
                    .debug_selector(|| "database-tree-none".into())
                    .role(Role::Status)
                    .aria_label(none.clone())
                    .px_3()
                    .py_2()
                    .text_size(rems(13. / 16.))
                    .text_color(ui::muted())
                    .child(none),
            );
        }
        let rows = uniform_list(
            "database-tree-rows",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                let lines = this.tree_lines();
                let rows = range.filter_map(|at| Some((at, lines.get(at)?.clone())));
                rows.map(|(at, (line, table))| this.render_line(at, line, table, window, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .px_2()
        .pb_2()
        .track_scroll(&scroll);
        tree.child(top).child(
            div()
                .id("database-tables")
                .role(Role::Tree)
                .aria_label(language::text(cx, "database.tree"))
                .relative()
                .flex_1()
                .min_h_0()
                .track_focus(&focus.tab_stop(true))
                .on_key_down(cx.listener(|this, event, _, cx| this.tree_key(event, cx)))
                .child(rows)
                .vertical_scrollbar(&scroll),
        )
    }

    fn render_line(
        &self,
        at: usize,
        line: Line,
        table: Option<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.now();
        let work = self.work();
        let on_it = open.is_some_and(|open| {
            let here = open.tree.focus.as_ref();
            open.tree.cursor.as_ref() == Some(&line)
                && here.is_some_and(|focus| focus.is_focused(window))
        });
        let catalog = open.and_then(|open| open.catalog.as_ref());
        let info = table.and_then(|at| catalog?.tables.get(at));
        let id = SharedString::from(format!("database-row-{at}"));
        let selector = id.clone();
        let row = h_flex()
            .id(id)
            .debug_selector(move || selector.to_string())
            .role(Role::TreeItem)
            .h(rems(ROW / 16.))
            .w_full()
            .min_w_0()
            .gap_2()
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(match on_it {
                true => ui::petal(),
                false => transparent_black(),
            })
            .cursor_pointer()
            .text_size(rems(13. / 16.))
            .hover(|d| d.bg(ui::surface_hover()));
        let row = match (&line, info) {
            (Line::Table(own), Some(info)) => {
                let current = work.is_some_and(|work| work.table.as_ref() == Some(own));
                let several = catalog.is_some_and(|catalog| {
                    catalog.tables.iter().any(|one| one.id.schema != own.schema)
                });
                let about = info.rows.map(|rows| about_rows(rows, cx));
                let label = heard([
                    own.name.clone(),
                    kind_name(info.kind, cx),
                    about.unwrap_or_default(),
                ]);
                let count = info.rows.map(|rows| short(rows, cx));
                row.aria_label(label)
                    .aria_selected(current)
                    .when(several, |d| d.pl(rems(22. / 16.)))
                    .when(current, |d| d.bg(ui::raised()))
                    .child(
                        Icon::new(kind_icon(info.kind))
                            .xsmall()
                            .text_color(if current { ui::accent() } else { ui::muted() }),
                    )
                    .child(super::line(own.name.clone()).flex_1())
                    .children(count.map(|count| {
                        div()
                            .flex_none()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(11.))
                            .text_color(ui::faint())
                            .child(count)
                    }))
            }
            (Line::Schema(schema), _) => {
                let searched = open.is_some_and(|open| !open.tree.query.trim().is_empty());
                let folded = !searched
                    && work.is_some_and(|work| work.folded.iter().any(|one| one == schema));
                row.aria_label(schema.clone())
                    .aria_expanded(!folded)
                    .text_color(ui::muted())
                    .child(
                        Icon::new(match folded {
                            true => IconName::ChevronRight,
                            false => IconName::ChevronDown,
                        })
                        .xsmall(),
                    )
                    .child(super::line(schema.clone()).font_weight(FontWeight::SEMIBOLD))
            }
            _ => row,
        };
        row.on_click(cx.listener(move |this, _, window, cx| {
            let focus = this.now().and_then(|open| open.tree.focus.clone());
            if let Some(focus) = focus {
                window.focus(&focus, cx);
            }
            this.press_line(line.clone(), cx)
        }))
        .test_support()
        .into_any_element()
    }
}

/// How many, in few digits: "940", "1,2 k", "3,4 M".
fn short(rows: u64, cx: &App) -> String {
    let figures = figures(cx);
    let one = |n: f64, unit: &str| {
        let figure = figures.number((n * 10.).round() / 10.);
        format!("{figure}\u{a0}{unit}")
    };
    match rows {
        0..1_000 => rows.to_string(),
        1_000..999_950 => one(rows as f64 / 1e3, "k"),
        999_950..999_950_000 => one(rows as f64 / 1e6, "M"),
        _ => one(rows as f64 / 1e9, "G"),
    }
}
