//! What a table is: its columns, its keys, which lead to the other table, its
//! indexes and who points to it. What the catalog knew shows at once, and
//! the rest when the database tells it.

use gentle_core::db::model::{Field as Column, ForeignKey, Index};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::render::{Fit, action, instead};
use super::words::{about_rows, kind_name, problem_card};
use super::*;
use crate::shared::button::ActionButton;
use crate::shared::ui::ScrollArea as _;

/// The columns of a row where there is room, px at 100 %.
const NAME: f32 = 220.;
const TYPE: f32 = 180.;

/// All of a table, asked for as it is chosen.
pub(super) struct Details {
    pub of: TableId,
    pub info: Option<TableInfo>,
    problem: Option<DbProblem>,
    task: Option<Task<()>>,
}

impl Details {
    /// Nobody will tell any more.
    pub fn stop(&mut self) {
        self.task = None;
    }
}

/// `clientes (id, pais)`
fn with_columns(table: &TableId, columns: &[String]) -> String {
    match columns.is_empty() {
        true => table.name.clone(),
        false => format!("{} ({})", table.name, columns.join(", ")),
    }
}

impl DatabaseView {
    /// Ask for all of the table shown, unless it is here already.
    pub(super) fn read_details(&mut self, cx: &mut Context<Self>) {
        let table = self.work().and_then(|work| work.table.clone());
        let (Some(table), Some(id)) = (table, self.id().cloned()) else {
            return;
        };
        let Some(open) = self.now_mut() else { return };
        let known = open.details.as_ref().is_some_and(|it| it.of == table);
        let Some(link) = open.link.as_ref().filter(|_| !known) else {
            return;
        };
        let told = {
            let table = table.clone();
            link.ask(move |database| database.details(&table))
        };
        let of = table.clone();
        let task = cx.spawn(async move |this, cx| {
            let Ok(told) = told.recv().await else { return };
            let _ = this.update(cx, |this, cx| {
                if let Err(problem) = &told {
                    this.heard_of(&id, problem);
                }
                let open = this.open.get_mut(&id);
                let details = open.and_then(|open| open.details.as_mut());
                if let Some(details) = details.filter(|details| details.of == of) {
                    details.task = None;
                    match told {
                        Ok(info) => details.info = Some(info),
                        Err(problem) => details.problem = Some(problem),
                    }
                }
                cx.notify();
            });
        });
        open.details = Some(Details {
            of: table,
            info: None,
            problem: None,
            task: Some(task),
        });
        cx.notify();
    }

    pub(super) fn render_structure(
        &mut self,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Some(info) = self.table().cloned() else {
            let known = self.now().is_some_and(|open| open.catalog.is_some());
            let text = match known {
                true => language::text(cx, "database.structure.choose"),
                false => language::text(cx, "database.structure.off"),
            };
            return instead("database-structure-none", IconName::Table, text).into_any_element();
        };
        let details = self.now().and_then(|open| open.details.as_ref());
        let reading = details.is_some_and(|details| details.task.is_some());
        let problem = details.and_then(|details| details.problem.clone());
        let problem = problem.filter(|problem| !matches!(problem, DbProblem::Lost(_)));
        let problem = problem.map(|problem| problem_card(&problem, None, cx));
        let sampled = info.fields.iter().any(|field| field.presence.is_some());
        let sample = sampled.then(|| {
            div()
                .debug_selector(|| "database-sample".into())
                .text_xs()
                .text_color(ui::muted())
                .child(language::text(cx, "database.structure.sample"))
        });
        let columns = info.fields.iter().enumerate();
        let columns: Vec<AnyElement> = columns
            .map(|(at, one)| self.render_column(at, one, &info, fit, cx))
            .collect();
        let none = (columns.is_empty() && !reading)
            .then(|| language::text(cx, "database.structure.no_columns"));
        let columns_title = language::text(cx, "database.structure.columns");
        let indexes = self.render_indexes(&info.indexes, cx);
        let incoming = self.render_incoming(&info.id, cx);
        div()
            .size_full()
            .scroll_y()
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .p(rems(if fit.narrow { 12. } else { 20. } / 16.))
                    .gap_4()
                    .child(self.render_table_head(&info, reading, fit, cx))
                    .children(problem)
                    .child(
                        v_flex()
                            .gap_2()
                            .child(ui::section_label(columns_title))
                            .children(sample)
                            .children(none.map(|none| {
                                div()
                                    .text_size(rems(13. / 16.))
                                    .text_color(ui::muted())
                                    .child(none)
                            }))
                            .when(!columns.is_empty(), |d| {
                                d.child(ui::card().overflow_hidden().children(columns))
                            }),
                    )
                    .children(indexes)
                    .children(incoming),
            )
            .into_any_element()
    }

    /// Its name, what it is and where to go from it.
    fn render_table_head(
        &self,
        info: &TableInfo,
        reading: bool,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let about = info.rows.map(|rows| about_rows(rows, cx));
        let schema = Some(info.id.schema.clone()).filter(|schema| !schema.is_empty());
        let facts = [schema, Some(kind_name(info.kind, cx)), about];
        let facts: Vec<String> = facts.into_iter().flatten().collect();
        let (data, diagram, query) = (info.id.clone(), info.id.clone(), info.id.clone());
        let on = self.is_on();
        let ways = h_flex()
            .flex_none()
            .flex_wrap()
            .gap_1()
            .child(
                action(
                    "database-see-data",
                    Some(IconName::Table),
                    language::text(cx, "database.see.data"),
                )
                .disabled(!on)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose(data.clone(), cx);
                    this.go(Section::Data, cx);
                })),
            )
            .child(
                action(
                    "database-see-diagram",
                    Some(IconName::Workflow),
                    language::text(cx, "database.see.diagram"),
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.see_in_diagram(&diagram, window, cx)
                    }),
                ),
            )
            .child(
                action(
                    "database-see-query",
                    Some(IconName::Play),
                    language::text(cx, "database.see.query"),
                )
                .disabled(!on)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.query_table(&query, window, cx)),
                ),
            );
        let name = info.id.name.clone();
        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_start()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w(rems(if fit.narrow { 160. } else { 260. } / 16.))
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(
                                line(name.clone())
                                    .id("database-table-name")
                                    .debug_selector(|| "database-table-name".into())
                                    .role(Role::Heading)
                                    .aria_label(name)
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .when(reading, |d| d.child(Spinner::new().xsmall())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(ui::muted())
                            .child(facts.join(" · ")),
                    )
                    .children(info.comment.clone().map(|comment| {
                        div()
                            .text_size(rems(13. / 16.))
                            .text_color(ui::muted())
                            .child(comment)
                    })),
            )
            .child(ways)
    }

    fn render_column(
        &self,
        at: usize,
        one: &Column,
        info: &TableInfo,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let primary = info.primary.contains(&one.name);
        let mut marks: Vec<(String, Hsla)> = Vec::new();
        if primary {
            let key = language::text(cx, "database.column.primary");
            marks.push((key, ui::champagne()));
        }
        if one.nullable && !primary {
            marks.push((language::text(cx, "database.column.nullable"), ui::muted()));
        }
        if let Some(presence) = one.presence {
            let n = (presence.clamp(0., 1.) * 100.).round() as u32;
            let part = said(cx, "database.column.presence", &[("n", &n.to_string())]);
            marks.push((part, ui::info()));
        }
        let mut notes = Vec::new();
        if let Some(default) = &one.default {
            notes.push(said(cx, "database.column.default", &[("value", default)]));
        }
        if !one.values.is_empty() {
            let values = one.values.join(", ");
            notes.push(said(cx, "database.column.values", &[("values", &values)]));
        }
        notes.extend(one.comment.clone());
        let label = heard(
            [one.name.clone(), one.written.clone()]
                .into_iter()
                .chain(marks.iter().map(|(text, _)| text.clone()))
                .chain(notes.iter().cloned()),
        );
        let keys = info.foreign.iter().enumerate();
        let keys = keys.filter(|(_, key)| key.columns.contains(&one.name));
        let keys: Vec<ActionButton> = keys.map(|(n, key)| self.foreign(at, n, key, cx)).collect();
        let icon = match (primary, keys.is_empty()) {
            (true, _) => Some((IconName::KeyRound, ui::champagne())),
            (_, false) => Some((IconName::Link, ui::info())),
            _ => None,
        };
        let name = h_flex()
            .gap_1p5()
            .min_w_0()
            .child(
                div()
                    .size(rems(14. / 16.))
                    .flex_none()
                    .children(icon.map(|(icon, color)| Icon::new(icon).xsmall().text_color(color))),
            )
            .child(code(one.name.clone()).font_weight(FontWeight::SEMIBOLD));
        let written = code(one.written.clone()).text_color(ui::muted());
        let id = SharedString::from(format!("database-column-{at}"));
        let selector = id.clone();
        let row = h_flex()
            .id(id)
            .debug_selector(move || selector.to_string())
            .role(Role::Group)
            .aria_label(label)
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .px_3()
            .py_1p5()
            .min_h(rems(36. / 16.))
            .text_size(rems(13. / 16.))
            .when(at > 0, |d| d.border_t_1().border_color(ui::border()));
        let row = match fit.narrow {
            true => row.child(name).child(written),
            false => row
                .child(name.w(rems(NAME / 16.)).flex_none())
                .child(written.w(rems(TYPE / 16.)).flex_none()),
        };
        row.children(
            marks
                .into_iter()
                .map(|(text, color)| ui::chip(text, color).flex_none()),
        )
        .children(keys)
        .when(!notes.is_empty(), |d| {
            d.child(
                div()
                    .min_w_0()
                    .max_w_full()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(notes.join(" · ")),
            )
        })
        .into_any_element()
    }

    /// The way to the table a key points to.
    fn foreign(
        &self,
        column: usize,
        at: usize,
        key: &ForeignKey,
        cx: &mut Context<Self>,
    ) -> ActionButton {
        let to = with_columns(&key.to, &key.to_columns);
        let label = match key.guessed {
            true => said(cx, "database.foreign.guessed", &[("table", &to)]),
            false => said(cx, "database.foreign", &[("table", &to)]),
        };
        let id = SharedString::from(format!("database-foreign-{column}-{at}"));
        let selector = id.clone();
        let table = key.to.clone();
        ui::tab_stop(
            ActionButton::new(id)
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::ArrowRight))
                .label(label)
                .debug_selector(move || selector.to_string())
                .on_click(cx.listener(move |this, _, _, cx| this.choose(table.clone(), cx))),
        )
        .max_w_full()
        .min_w_0()
    }

    fn render_indexes(&self, all: &[Index], cx: &mut Context<Self>) -> Option<Div> {
        if all.is_empty() {
            return None;
        }
        let rows = all.iter().enumerate().map(|(at, one)| {
            let unique = one
                .unique
                .then(|| language::text(cx, "database.index.unique"));
            let columns = one.columns.join(", ");
            let label = heard([
                one.name.clone(),
                columns.clone(),
                unique.clone().unwrap_or_default(),
            ]);
            h_flex()
                .id(SharedString::from(format!("database-index-{at}")))
                .role(Role::Group)
                .aria_label(label)
                .w_full()
                .min_w_0()
                .flex_wrap()
                .gap_x_3()
                .gap_y_1()
                .px_3()
                .py_1p5()
                .text_size(rems(13. / 16.))
                .when(at > 0, |d| d.border_t_1().border_color(ui::border()))
                .child(code(one.name.clone()))
                .child(code(columns).text_color(ui::muted()))
                .children(unique.map(|unique| ui::chip(unique, ui::accent()).flex_none()))
        });
        Some(
            v_flex()
                .gap_2()
                .child(ui::section_label(language::text(
                    cx,
                    "database.structure.indexes",
                )))
                .child(ui::card().overflow_hidden().children(rows)),
        )
    }

    /// Who points to it, as far as the catalog knows.
    fn render_incoming(&self, to: &TableId, cx: &mut Context<Self>) -> Option<Div> {
        let catalog = self.catalog()?;
        let keys = catalog.tables.iter().flat_map(|table| {
            let own = table.foreign.iter().filter(|key| key.to == *to);
            own.map(|key| (table.id.clone(), key.columns.clone()))
        });
        let ways: Vec<_> = keys
            .enumerate()
            .map(|(at, (from, columns))| {
                let id = SharedString::from(format!("database-incoming-{at}"));
                let selector = id.clone();
                ui::tab_stop(
                    ActionButton::new(id)
                        .small()
                        .label(with_columns(&from, &columns))
                        .debug_selector(move || selector.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| this.choose(from.clone(), cx))),
                )
                .max_w_full()
                .min_w_0()
            })
            .collect();
        (!ways.is_empty()).then(|| {
            v_flex()
                .gap_2()
                .child(ui::section_label(language::text(
                    cx,
                    "database.structure.incoming",
                )))
                .child(h_flex().flex_wrap().gap_1().children(ways))
        })
    }
}
