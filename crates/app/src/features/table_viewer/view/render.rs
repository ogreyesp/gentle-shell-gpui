//! The screen drawn: header, the bar of what is in use, the notes, the grid
//! with the panel, and the bar of what is done with the rows. It lays itself
//! out by the width it gets, never by the window's.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::ask::Work;
use super::menu::{Pop, table_line};
use super::*;
use crate::shared::button::ActionButton;
use crate::shared::pane::close_button;
use crate::shared::ui::ScrollArea as _;

/// Under this width (px at 100 %) the header's buttons are their icons.
const LABELED: f32 = 900.;
/// Under this one the least used of them is already.
const ROOMY: f32 = 1060.;
/// Under this one the search has a line of its own, and the panel goes over
/// the grid.
const NARROW: f32 = 680.;
/// Under this one the bars' buttons are their icons too.
const TINY: f32 = 420.;
/// The panel's width, and what it leaves in sight of the grid under it.
const PANEL: f32 = 320.;
const PANEL_OVER: f32 = 340.;
const IN_SIGHT: f32 = 48.;
/// The title of the conversation asked, at most.
const TO: f32 = 220.;
/// The chips take this much of the height, at most.
const CHIPS: f32 = 92.;

/// What the width leaves room for.
#[derive(Clone, Copy)]
struct Fit {
    width: f32,
    labeled: bool,
    narrow: bool,
    tiny: bool,
}

impl Fit {
    /// For `width`, px at 100 %.
    fn of(width: f32) -> Self {
        Self {
            width,
            labeled: width >= LABELED,
            narrow: width < NARROW,
            tiny: width < TINY,
        }
    }
}

/// A button that is its icon where its label has no room.
fn action(id: &'static str, icon: IconName, label: String, labeled: bool) -> ActionButton {
    let button = ActionButton::new(id)
        .small()
        .icon(Icon::new(icon))
        .debug_selector(move || id.into());
    ui::tab_stop(match labeled {
        true => button.label(label),
        false => button.tooltip(label),
    })
}

/// The two halves of a chip: what it says and its ×.
fn chip() -> Div {
    h_flex()
        .flex_none()
        .max_w_full()
        .min_w_0()
        .rounded_lg()
        .bg(ui::surface_hover())
}

impl TableView {
    fn layout(
        &mut self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let fit = Fit::of(f32::from(width) / f32::from(window.rem_size()) * 16.);
        self.panel.over = fit.narrow;
        let work = match self.render_no_grid(cx) {
            Some(instead) => instead,
            None => self.render_work(fit, cx).into_any_element(),
        };
        let there = !matches!(self.stage, Stage::Failed(_)) && !self.columns.is_empty();
        v_flex()
            .size_full()
            .text_color(ui::fg())
            .child(self.render_header(fit, window, cx))
            .when(there, |d| {
                d.child(self.render_bar(fit, cx)).child(
                    v_flex()
                        .flex_none()
                        .gap_2()
                        .px(rems(if fit.narrow { 12. } else { 16. } / 16.))
                        .children(
                            self.render_notes(cx)
                                .into_iter()
                                .map(|note| div().pb(rems(8. / 16.)).child(note)),
                        ),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(ui::border())
                    .child(work),
            )
            .when(there, |d| d.child(self.render_foot(fit, cx)))
    }

    fn render_header(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let place = match &self.path {
            Some(path) => {
                let (folder, name) = ui::split_path(path);
                format!("{folder}{name}")
            }
            None if self.result => language::text(cx, "database.result"),
            None => language::text(cx, "tables.conversation"),
        };
        let text = |key| language::text(cx, key);
        let rows = match &self.meta {
            Some(meta) if !self.waits() => rows_said(meta.rows, cx),
            _ => text("tables.counting"),
        };
        let columns = table_ask::columns_said(self.columns.len() as u64, &text);
        let size = self.meta.as_ref().and_then(|meta| meta.size);
        let size = size.map(|size| figures(cx).size(size));
        let known = !self.columns.is_empty();
        let mut facts = Vec::new();
        if known {
            facts.extend([rows, columns]);
            facts.extend(size);
        }
        let heard = [self.title.to_string(), place.clone()].into_iter();
        let heard: Vec<String> = heard.chain(facts.iter().cloned()).collect();
        // The least of them go first.
        facts.truncate(match fit {
            Fit { tiny: true, .. } => 1,
            Fit { narrow: true, .. } => 2,
            _ => 3,
        });
        let facts = facts.iter().map(|fact| format!(" · {fact}"));
        let facts: String = facts.collect();
        // Its name is the title already: its folder is what is left to say.
        let shown = match &self.path {
            Some(path) => ui::split_path(path).0.trim_end_matches('/').to_string(),
            None => place,
        };
        let about = v_flex()
            .id("table-about")
            .debug_selector(|| "table-about".into())
            .role(Role::Group)
            .aria_label(heard.join(", "))
            .min_w_0()
            .map(|d| if fit.narrow { d.w_full() } else { d.flex_1() })
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(self.title.clone()),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(
                        div()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis_start()
                            .when(self.path.is_some(), |d| {
                                d.font_family(ui::mono()).text_size(ui::code_rems(12.))
                            })
                            .child(shown),
                    )
                    .child(div().flex_none().whitespace_nowrap().child(facts)),
            );
        let waits = self.waits();
        let input = self.search_field(window, cx);
        let search = ui::field()
            .h(rems(30. / 16.))
            .debug_selector(|| "table-search".into())
            .map(|d| match fit.narrow {
                true => d.flex_1().min_w_0(),
                false => d.w(rems(240. / 16.)).flex_none(),
            })
            .when(waits, |d| d.opacity(0.5))
            .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
            .child(Input::new(&input).appearance(false).small().disabled(waits));
        let label = language::text(cx, "tables.export");
        let export = action("table-export", IconName::Download, label, fit.labeled);
        let busy = waits || self.doing.is_some();
        let export = match busy {
            true => export.disabled(true).into_any_element(),
            false => self
                .popover("table-export".into(), Pop::Export, export, cx)
                .anchor(Anchor::TopRight)
                .into_any_element(),
        };
        let (go, label, icon, event) = match self.place {
            Place::Pane => (
                "table-to-window",
                language::text(cx, "tables.open_window"),
                IconName::PictureInPicture2,
                TableEvent::ToWindow,
            ),
            Place::Window => (
                "table-to-pane",
                language::text(cx, "tables.back_to_pane"),
                IconName::Columns2,
                TableEvent::ToPane,
            ),
        };
        let as_text = self.path.is_some().then(|| {
            let label = language::text(cx, "tables.as_text");
            let labeled = fit.width >= ROOMY;
            action("table-as-text", IconName::FileText, label, labeled)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(TableEvent::AsText)))
        });
        ui::screen_header()
            .flex_none()
            .when(fit.narrow, |d| d.px_3().flex_wrap().gap_2())
            .child(about)
            .child(search)
            .child(export)
            .children(as_text)
            .child(
                action(go, icon, label, fit.labeled)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone()))),
            )
            .children(close_button(cx.entity_id(), cx))
    }

    /// How many rows of how many.
    fn count_said(&self, cx: &App) -> String {
        if self.waits() {
            return language::text(cx, "tables.bar.first");
        }
        let all = self.meta.as_ref().map_or(0, |meta| meta.rows);
        let all = rows_said(all, cx);
        if !self.query.narrows() {
            return said(cx, "tables.bar.all", &[("rows", &all)]);
        }
        let left = self.left.map(|left| figures(cx).count(left));
        let left = left.unwrap_or_else(|| "\u{2026}".into());
        said(cx, "tables.bar.some", &[("n", &left), ("rows", &all)])
    }

    fn render_bar(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = SharedString::from(self.count_said(cx));
        let hidden = self.grid.hidden.iter().filter(|hidden| **hidden).count() as u64;
        let columns = match hidden {
            0 => language::text(cx, "tables.show.columns"),
            n => {
                let (one, many) = (
                    "tables.show.columns.hidden.one",
                    "tables.show.columns.hidden.many",
                );
                table_ask::counted(n, one, many, &|key| language::text(cx, key))
            }
        };
        let columns = action("table-columns", IconName::Eye, columns, !fit.tiny);
        let columns = self
            .popover("table-columns".into(), Pop::Columns, columns, cx)
            .anchor(Anchor::TopRight);
        let summary = action(
            "table-panel-toggle",
            IconName::ChartColumn,
            language::text(cx, "tables.panel"),
            !fit.tiny,
        );
        let summary = summary
            .selected(self.panel.open)
            .on_click(cx.listener(|this, _, window, cx| this.turn_panel(window, cx)));
        let chips = self.render_chips(cx);
        let chips = (!chips.is_empty()).then(|| {
            div()
                .id("table-chips")
                .role(Role::Group)
                .aria_label(language::text(cx, "tables.bar.filters"))
                .max_h(rems(CHIPS / 16.))
                .scroll_y()
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1p5()
                        .when(self.waits(), |d| d.opacity(0.5))
                        .children(chips),
                )
        });
        let count = div()
            .id("table-count")
            .role(Role::Status)
            .aria_label(count.clone())
            .flex_none()
            .py(rems(4. / 16.))
            .text_size(rems(13. / 16.))
            .child(count);
        let bar = v_flex()
            .flex_none()
            .gap_2()
            .py_2()
            .px(rems(if fit.narrow { 12. } else { 16. } / 16.));
        if fit.narrow {
            return bar
                .child(
                    h_flex()
                        .gap_2()
                        .child(count.flex_1().min_w_0())
                        .child(columns)
                        .child(summary),
                )
                .children(chips);
        }
        bar.child(
            h_flex()
                .items_start()
                .gap_3()
                .child(count)
                .child(div().flex_1().min_w_0().children(chips))
                .child(h_flex().flex_none().gap_2().child(columns).child(summary)),
        )
    }

    /// One for the search, for each filter and for the order.
    fn render_chips(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let waits = self.waits();
        let mut chips = Vec::new();
        let says = |id: SharedString, text: &str| {
            let selector = id.clone();
            ui::tab_stop(
                ActionButton::new(id)
                    .ghost()
                    .xsmall()
                    .label(table_line(text))
                    .text_color(ui::fg())
                    .debug_selector(move || selector.to_string()),
            )
            .max_w(rems(260. / 16.))
            .min_w_0()
        };
        let cross = |id: SharedString, text: &str, cx: &App| {
            let selector = id.clone();
            ui::tab_stop(
                ActionButton::new(id)
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::X))
                    .tooltip(said(cx, "tables.remove", &[("what", text)]))
                    .disabled(waits)
                    .debug_selector(move || selector.to_string()),
            )
        };
        if !self.query.search.is_empty() {
            let search = [("text", self.query.search.as_str())];
            let text = said(cx, "tables.filter.search", &search);
            // Its field is right over it.
            let edit = says("table-chip-search".into(), &text).on_click(cx.listener(
                |this, _, window, cx| {
                    let input = this.search_field(window, cx);
                    input.update(cx, |input, cx| input.focus(window, cx));
                },
            ));
            let away = cross("table-unchip-search".into(), &text, cx)
                .on_click(cx.listener(|this, _, _, cx| this.clear_search(cx)));
            chips.push(chip().child(edit).child(away).into_any_element());
        }
        for filter in &self.query.filters {
            let column = filter.column();
            let words = |key| language::text(cx, key);
            let text = table_ask::filter_said(filter, &self.columns, &words);
            let id = SharedString::from(format!("table-chip-{column}"));
            let edit = says(id.clone(), &text);
            let edit = match waits {
                true => edit.into_any_element(),
                false => {
                    let pop = Pop::Column { column, chip: true };
                    self.popover(id, pop, edit, cx).into_any_element()
                }
            };
            let away = cross(format!("table-unchip-{column}").into(), &text, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.set_filter(column, None, cx)));
            chips.push(chip().child(edit).child(away).into_any_element());
        }
        if let Some(sort) = self.query.sort {
            let words = |key| language::text(cx, key);
            let text = table_ask::order_said(sort, &self.columns, &words);
            let away = cross("table-unchip-order".into(), &text, cx)
                .on_click(cx.listener(|this, _, _, cx| this.set_sort(None, cx)));
            let said = div()
                .id("table-order")
                .debug_selector(|| "table-order".into())
                .role(Role::Status)
                .aria_label(text.clone())
                .min_w_0()
                .truncate()
                .max_w(rems(320. / 16.))
                .pl(rems(10. / 16.))
                .text_xs()
                .text_color(ui::muted())
                .child(table_line(&text));
            chips.push(chip().child(said).child(away).into_any_element());
        }
        let narrows = self.query.filters.len() + usize::from(!self.query.search.is_empty());
        if narrows > 1 {
            chips.push(
                ui::tab_stop(
                    ActionButton::new("table-clear")
                        .ghost()
                        .xsmall()
                        .label(language::text(cx, "tables.clear"))
                        .text_color(ui::accent())
                        .disabled(waits)
                        .debug_selector(|| "table-clear".into())
                        .on_click(cx.listener(|this, _, _, cx| this.clear_filters(cx))),
                )
                .into_any_element(),
            );
        }
        chips
    }

    /// The grid, and the panel beside it or over it.
    fn render_work(&mut self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        let over = self.panel.over;
        let panel = self.panel.open.then(|| {
            let width = match over {
                true => PANEL_OVER.min(fit.width - IN_SIGHT),
                false => PANEL,
            };
            let panel = self.render_panel(rems(width / 16.), cx);
            match over {
                true => div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .h_full()
                    .bg(ui::popover_bg())
                    .shadow_lg()
                    .occlude()
                    .child(panel)
                    .into_any_element(),
                false => panel.into_any_element(),
            }
        });
        let grid = container_query(move |size, window, cx| {
            view.update(cx, |this, cx| this.render_grid(size, window, cx))
        });
        let none = self.render_no_rows(cx);
        div()
            .size_full()
            .relative()
            .flex()
            .flex_row()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(grid)
                    .children(none),
            )
            .children(panel)
    }

    /// What is done with the rows selected, or with all of them.
    fn render_foot(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let picked = self.grid.picked.count();
        let busy = self.waits() || self.doing.is_some();
        let bar = h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .py_1p5()
            .px(rems(if fit.narrow { 12. } else { 16. } / 16.))
            .border_t_1()
            .border_color(ui::border())
            .text_size(rems(13. / 16.));
        let quiet = |id: &'static str, text: String| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Status)
                .aria_label(text.clone())
                .min_w_0()
                .text_xs()
                .text_color(ui::muted())
                .child(text)
        };
        let selected = (picked > 0).then(|| {
            let (one, many) = ("tables.selected.one", "tables.selected.many");
            let text = table_ask::counted(picked, one, many, &|key| language::text(cx, key));
            div()
                .id("table-selected")
                .debug_selector(|| "table-selected".into())
                .role(Role::Status)
                .aria_label(text.clone())
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        });
        let copy = (picked > 0).then(|| {
            let label = language::text(cx, "tables.copy");
            action("table-copy", IconName::Copy, label, !fit.tiny)
                .disabled(busy)
                .on_click(cx.listener(|this, _, _, cx| this.copy(cx)))
        });
        let ask = action(
            "table-ask",
            IconName::MessageSquare,
            language::text(cx, "tables.ask"),
            true,
        )
        .disabled(busy || self.ask_to == AskTo::Nobody || self.ask_goes(cx).is_none())
        .on_click(cx.listener(|this, _, _, cx| this.ask_agent(cx)));
        let to = match &self.ask_to {
            AskTo::Unsaid => None,
            AskTo::Nobody => Some(language::text(cx, "tables.ask.to.nobody")),
            AskTo::Conversation(title) => Some(said(cx, "tables.ask.to", &[("title", title)])),
        };
        let to = to.map(|to| {
            let whole = SharedString::from(to.clone());
            quiet("table-ask-to", to)
                .max_w(rems(TO / 16.))
                .truncate()
                .tooltip(move |window, cx| ui::tooltip(whole.clone()).build(window, cx))
        });
        let unselect = (picked > 0).then(|| {
            ui::tab_stop(
                ActionButton::new("table-unselect")
                    .ghost()
                    .small()
                    .label(language::text(cx, "tables.unselect"))
                    .debug_selector(|| "table-unselect".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.grid.picked.clear();
                        cx.notify();
                    })),
            )
        });
        let doing = self.doing.as_ref().map(|doing| {
            let text = match doing.what {
                Work::Copy => language::text(cx, "tables.copying"),
                Work::Ask => language::text(cx, "tables.ask.getting"),
                Work::Export => language::text(cx, "tables.exporting"),
            };
            h_flex()
                .gap_2()
                .child(Spinner::new().xsmall())
                .child(quiet("table-doing", text))
                // What is written goes on to its end.
                .when(doing.what != Work::Export, |d| {
                    d.child(ui::tab_stop(
                        ActionButton::new("table-leave")
                            .ghost()
                            .xsmall()
                            .label(language::text(cx, "tables.cancel"))
                            .debug_selector(|| "table-leave".into())
                            .on_click(cx.listener(|this, _, _, cx| this.leave(cx))),
                    ))
                })
        });
        let told = self
            .said
            .as_ref()
            .map(|said| quiet("table-said", said.to_string()));
        let goes = (!busy).then(|| self.ask_goes(cx)).flatten();
        let goes = goes.map(|goes| quiet("table-ask-goes", goes));
        let keys = (picked == 0 && fit.labeled && told.is_none() && doing.is_none())
            .then(|| quiet("table-keys", language::text(cx, "tables.keys")));
        bar.children(selected)
            .children(copy)
            .child(ask)
            .children(to)
            .children(unselect)
            .children(goes)
            .child(div().flex_1())
            .children(doing)
            .children(told)
            .children(keys)
    }
}

impl Render for TableView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::shared::diagnostics::render("TableView");
        let view = cx.entity();
        div()
            .debug_selector(|| "table".into())
            .key_context("TableViewer")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let pressed = &event.keystroke;
                let escape = pressed.key == "escape" && !pressed.modifiers.modified();
                if escape && this.close_over(window, cx) {
                    return cx.stop_propagation();
                }
                this.key_for_grid(event, window, cx);
            }))
            .size_full()
            .child(container_query(move |size, window, cx| {
                view.update(cx, |this, cx| {
                    this.layout(size.width, window, cx).into_any_element()
                })
            }))
    }
}
