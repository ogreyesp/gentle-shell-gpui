//! What it says of the table over its rows, and in their place when there
//! are none.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::menu::Pop;
use super::*;
use crate::shared::button::ActionButton;

/// A line over the rows, which says `text`.
fn line(id: &'static str, role: Role, text: String, edge: Hsla) -> Stateful<Div> {
    h_flex()
        .id(id)
        .debug_selector(move || id.into())
        .role(role)
        .aria_label(text.clone())
        .flex_none()
        .flex_wrap()
        .gap_x_3()
        .gap_y_1()
        .px_3()
        .py_1p5()
        .rounded_lg()
        .bg(ui::well())
        .border_1()
        .border_color(edge)
        .text_size(rems(13. / 16.))
        .child(div().min_w_0().child(text))
}

fn button(id: &'static str, label: String) -> ActionButton {
    ui::tab_stop(
        ActionButton::new(id)
            .small()
            .label(label)
            .debug_selector(move || id.into()),
    )
}

/// What goes in the place of the rows.
fn instead(id: &'static str, title: String, note: Option<String>) -> Stateful<Div> {
    let said = [Some(title.as_str()), note.as_deref()];
    let said: Vec<&str> = said.into_iter().flatten().collect();
    v_flex()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Status)
        .aria_label(said.join(". "))
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .gap_3()
        .p_4()
        .text_center()
        .text_sm()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .children(note.map(|note| div().text_color(ui::muted()).child(note)))
}

impl TableView {
    pub(super) fn render_notes(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut notes = Vec::new();
        let quiet = ui::border();
        let warns = ui::warning().opacity(0.35);
        match &self.stage {
            Stage::Reading => notes.push(self.render_reading(quiet, cx)),
            Stage::Stopped if !self.changed => {
                let rows = self.meta.as_ref().map_or(0, |meta| meta.rows);
                let stopped = said(cx, "tables.stopped", &[("rows", &rows_said(rows, cx))]);
                // A query never runs again by itself: who ran it says so.
                let resume = (!self.result).then(|| {
                    button("table-resume", language::text(cx, "tables.resume"))
                        .on_click(cx.listener(|this, _, _, cx| this.read_again(cx)))
                });
                notes.push(
                    line("table-stopped", Role::Status, stopped, warns)
                        .child(div().flex_1())
                        .children(resume)
                        .into_any_element(),
                );
            }
            _ => {}
        }
        if self.changed {
            // Read to its end, or only what there was before it changed.
            let changed = match (&self.stage, &self.meta) {
                (Stage::Stopped, Some(meta)) => {
                    let rows = rows_said(meta.rows, cx);
                    said(cx, "tables.changed_reading", &[("rows", &rows)])
                }
                _ => language::text(cx, "tables.changed"),
            };
            notes.push(
                line("table-changed", Role::Status, changed, warns)
                    .child(div().flex_1())
                    .child(
                        button("table-read-again", language::text(cx, "tables.read_again"))
                            .on_click(cx.listener(|this, _, _, cx| this.read_again(cx))),
                    )
                    .into_any_element(),
            );
        }
        let unread = self.meta.as_ref().map_or(0, |meta| meta.unread_total);
        if unread > 0 && !self.waits() {
            let (one, many) = ("tables.unread.one", "tables.unread.many");
            let told = table_ask::counted(unread, one, many, &|key| language::text(cx, key));
            let see = button("table-unread-see", language::text(cx, "tables.unread.see"));
            let see = self.popover("table-unread-see".into(), Pop::Unread, see, cx);
            notes.push(
                line("table-unread", Role::Status, told, warns)
                    .child(see)
                    .into_any_element(),
            );
        }
        if let Some(problem) = &self.problem {
            let edge = ui::danger().opacity(0.35);
            notes.push(
                line(
                    "table-problem",
                    Role::Alert,
                    problem_said(problem, cx),
                    edge,
                )
                .child(div().flex_1())
                .child(
                    button("table-problem-again", language::text(cx, "tables.again"))
                        .on_click(cx.listener(|this, _, _, cx| this.try_again(cx))),
                )
                .into_any_element(),
            );
        }
        notes
    }

    /// How far the reading is, and the way to stop it.
    fn render_reading(&self, edge: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let reading = match self.percent {
            Some(n) => said(cx, "tables.reading.percent", &[("n", &n.to_string())]),
            None => language::text(cx, "tables.reading"),
        };
        let part = f32::from(self.percent.unwrap_or(0)) / 100.;
        let note = match self.query == Query::default() {
            true => language::text(cx, "tables.reading.note"),
            false => language::text(cx, "tables.reading.kept"),
        };
        let bar = div()
            .flex_1()
            .min_w(rems(120. / 16.))
            .h(px(6.))
            .rounded_full()
            .bg(ui::surface_hover())
            .child(
                div()
                    .h_full()
                    .w(relative(part.min(1.)))
                    .rounded_full()
                    .bg(ui::accent()),
            );
        line("table-reading", Role::ProgressIndicator, reading, edge)
            .when_some(self.percent, |d, n| {
                d.aria_numeric_value(n.into())
                    .aria_min_numeric_value(0.)
                    .aria_max_numeric_value(100.)
            })
            .child(bar)
            .child(
                button("table-cancel", language::text(cx, "tables.cancel")).on_click(cx.listener(
                    |this, _, _, _| {
                        this.halted = true;
                        this.data.cancel();
                    },
                )),
            )
            .child(div().w_full().text_xs().text_color(ui::muted()).child(note))
            .into_any_element()
    }

    /// What there is instead of the whole grid.
    pub(super) fn render_no_grid(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Stage::Failed(problem) = &self.stage {
            let again = (!self.result).then(|| {
                button("table-read-again", language::text(cx, "tables.read_again"))
                    .on_click(cx.listener(|this, _, _, cx| this.read_again(cx)))
            });
            let failed = instead("table-failed", problem_said(problem, cx), None)
                .child(Icon::new(IconName::CircleAlert).text_color(ui::danger()))
                .children(again);
            return Some(failed.into_any_element());
        }
        self.columns.is_empty().then(|| {
            instead("table-opening", language::text(cx, "tables.opening"), None)
                .child(Spinner::new().small())
                .into_any_element()
        })
    }

    /// What goes under the names of the columns when no row does.
    pub(super) fn render_no_rows(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.waits() || self.left != Some(0) {
            return None;
        }
        if !self.query.narrows() {
            let none = language::text(cx, "tables.no_rows");
            return Some(instead("table-no-rows", none, None).into_any_element());
        }
        let rows = self.meta.as_ref().map_or(0, |meta| meta.rows);
        let title = language::text(cx, "tables.none.title");
        let note = said(cx, "tables.none.note", &[("rows", &rows_said(rows, cx))]);
        let search = (!self.query.search.is_empty()).then(|| {
            button(
                "table-none-search",
                language::text(cx, "tables.clear.search"),
            )
            .on_click(cx.listener(|this, _, _, cx| this.clear_search(cx)))
        });
        let ways = h_flex()
            .flex_wrap()
            .justify_center()
            .gap_2()
            .children(search)
            .child(
                button("table-none-all", language::text(cx, "tables.clear.all"))
                    .on_click(cx.listener(|this, _, _, cx| this.clear_filters(cx))),
            );
        let none = instead("table-none", title, Some(note)).child(ways);
        Some(none.into_any_element())
    }
}
