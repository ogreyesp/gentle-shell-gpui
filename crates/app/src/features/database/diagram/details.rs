//! The panel at the side: all that is known of the table chosen, with its
//! columns, keys and indexes, what it points to and what points to it, each a
//! press away; or a relation in words.

use gentle_core::db::model::{Field, TableInfo, TableKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::render::action;
use super::*;
use crate::shared::button::ActionButton;
use crate::shared::canvas::look;
use crate::shared::ui::{self, ScrollArea as _};

/// The values of an enumerated column shown, at most.
const VALUES: usize = 12;

fn quiet(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(rems(12. / 16.))
        .text_color(ui::muted())
        .child(text.into())
}

fn code(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(ui::mono())
        .text_size(ui::code_rems(11.5))
        .child(text.into())
}

impl DiagramView {
    /// What is chosen, when something is.
    pub(super) fn render_details(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (icon, tone, title, under, rows) = match self.picked? {
            Pick::Table(table) | Pick::Column(table, _) => {
                let info = &self.catalog.tables[table];
                let icon = match info.kind {
                    TableKind::View => IconName::Eye,
                    _ => IconName::Table,
                };
                let tone = ui::tint(self.graph.tint(&self.catalog, table));
                let rows = self.table_rows(table, cx);
                let mut under = vec![language::text(
                    cx,
                    match info.kind {
                        TableKind::Table => "database.diagram.kind.table",
                        TableKind::View => "database.diagram.kind.view",
                        TableKind::Collection => "database.diagram.kind.collection",
                    },
                )];
                if self.graph.several_schemas() {
                    under.push(info.id.schema.clone());
                }
                if let Some(rows) = info.rows {
                    let (one, many) = ("database.diagram.rows.one", "database.diagram.rows.many");
                    under.push(count(cx, rows as usize, one, many));
                }
                (icon, tone, info.id.name.clone(), under.join(" · "), rows)
            }
            Pick::Relation(relation) => {
                let under = language::text(cx, "database.diagram.relation");
                let r = &self.graph.relations[relation];
                let name = |table: usize| self.catalog.tables[table].id.name.as_str();
                let title = format!("{} → {}", name(r.from), name(r.to));
                let rows = self.relation_rows(relation, cx);
                (IconName::Link, ui::info(), title, under, rows)
            }
        };
        let close = language::text(cx, "database.diagram.close");
        let header = h_flex()
            .flex_none()
            .items_start()
            .gap_2()
            .px_3()
            .pt_3()
            .pb_2()
            .child(look::badge(tone, icon, 24., f32::from(self.rem) / 16.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("db-diagram-title")
                            .debug_selector(|| "db-diagram-title".into())
                            .role(Role::Heading)
                            .aria_label(title.clone())
                            .text_size(rems(14. / 16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(quiet(under)),
            )
            .child(
                ui::tab_stop(
                    ActionButton::new("db-diagram-close")
                        .debug_selector(|| "db-diagram-close".into())
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::X))
                        .tooltip(close),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.and_back(window, cx, |this, cx| this.pick(None, cx))
                })),
            );
        Some(
            v_flex()
                .size_full()
                .child(header)
                .child(
                    div()
                        .id("db-diagram-details")
                        .debug_selector(|| "db-diagram-details".into())
                        .flex_1()
                        .min_h_0()
                        .scroll_y()
                        .child(v_flex().px_3().pb_3().gap_3().children(rows)),
                )
                .into_any_element(),
        )
    }

    fn table_rows(&self, table: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let info = &self.catalog.tables[table];
        let text = |key| language::text(cx, key);
        let (open, near, way, fold) = (
            text("database.diagram.open"),
            text("database.diagram.near.do"),
            text("database.diagram.way.do"),
            match self.is_whole(table) {
                true => text("database.diagram.fold.one"),
                false => text("database.diagram.unfold.one"),
            },
        );
        let is_near = matches!(self.only, Some(Only::Near { table: own, .. }) if own == table);
        let actions = h_flex()
            .flex_wrap()
            .gap_1p5()
            .child(
                action("db-diagram-open", IconName::Table, open, true)
                    .primary()
                    .on_click(cx.listener(move |this, _, _, cx| this.open(table, cx))),
            )
            .child(
                action("db-diagram-near", IconName::Network, near, true)
                    .disabled(is_near || self.graph.of[table].is_empty())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.and_back(window, cx, |this, cx| this.only_near(table, 1, cx))
                    })),
            )
            .child(
                action("db-diagram-way", IconName::Route, way, true)
                    .disabled(self.graph.of[table].is_empty())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.and_back(window, cx, |this, cx| this.ask_way(table, cx))
                    })),
            )
            .child(
                action("db-diagram-fold", IconName::ListTree, fold, true)
                    .disabled(!self.foldable[table])
                    .on_click(cx.listener(move |this, _, _, cx| this.fold(table, cx))),
            );
        let mut rows = Vec::new();
        rows.extend(info.comment.clone().map(|comment| {
            div()
                .text_size(rems(13. / 16.))
                .child(comment)
                .into_any_element()
        }));
        rows.push(actions.into_any_element());

        let section = |key: &'static str, inside: Vec<AnyElement>, cx: &App| {
            v_flex()
                .gap_1()
                .child(ui::section_label(language::text(cx, key)))
                .children(inside)
                .into_any_element()
        };
        let (own, others): (Vec<usize>, Vec<usize>) = self.graph.of[table]
            .iter()
            .partition(|&&r| self.graph.relations[r].from == table);
        // One that points to itself is in both.
        let itself = own.iter().copied();
        let itself = itself.filter(|&r| self.graph.relations[r].to == table);
        let others: Vec<usize> = itself.chain(others).collect();

        let fields: Vec<AnyElement> = match info.fields.is_empty() {
            true => {
                vec![quiet(language::text(cx, "database.diagram.no_fields")).into_any_element()]
            }
            false => (0..info.fields.len())
                .map(|column| self.column_row(table, info, column, cx))
                .collect(),
        };
        rows.push(section("database.diagram.columns", fields, cx));
        if !own.is_empty() {
            let own = own.into_iter().map(|r| self.other_row(table, r, true, cx));
            let own = own.collect();
            rows.push(section("database.diagram.points_to", own, cx));
        }
        if !others.is_empty() {
            let others = others.into_iter();
            let others = others
                .map(|r| self.other_row(table, r, false, cx))
                .collect();
            rows.push(section("database.diagram.pointed_by", others, cx));
        }
        if !info.primary.is_empty() {
            let primary = code(info.primary.join(", ")).into_any_element();
            rows.push(section("database.diagram.primary", vec![primary], cx));
        }
        if !info.indexes.is_empty() {
            let indexes = info.indexes.iter().map(|index| {
                let unique = index
                    .unique
                    .then(|| ui::chip(language::text(cx, "database.diagram.unique"), ui::info()));
                v_flex()
                    .py_0p5()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(code(index.name.clone()).min_w_0())
                            .children(unique),
                    )
                    .child(quiet(index.columns.join(", ")))
                    .into_any_element()
            });
            let indexes = indexes.collect();
            rows.push(section("database.diagram.indexes", indexes, cx));
        }
        rows
    }

    /// What is said of a column, and under it what not all of them have.
    fn column_row(
        &self,
        table: usize,
        info: &TableInfo,
        column: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field: &Field = &info.fields[column];
        let key = info.primary.contains(&field.name);
        let points = info.foreign.iter().any(|k| k.columns.contains(&field.name));
        let mark = match (key, points) {
            (true, _) => Some((IconName::KeyRound, ui::warning())),
            (_, true) => Some((IconName::Link, ui::info())),
            _ => None,
        };
        let mut more = Vec::new();
        if let Some(default) = &field.default {
            more.push(say(cx, "database.diagram.default", &[("value", default)]));
        }
        if let Some(presence) = field.presence {
            let percent = format!("{:.0}", presence.clamp(0., 1.) * 100.);
            more.push(say(cx, "database.diagram.presence", &[("n", &percent)]));
        }
        if !field.values.is_empty() {
            let shown = field.values.len().min(VALUES);
            let mut values = field.values[..shown].join(", ");
            if shown < field.values.len() {
                values.push('…');
            }
            more.push(say(cx, "database.diagram.values", &[("values", &values)]));
        }
        let required = !field.nullable && !key;
        let never = required.then(|| language::text(cx, "database.diagram.required.whole"));
        let heard = [&field.name, &field.written].map(String::as_str);
        let heard = heard.into_iter().chain(never.as_deref());
        let heard = heard.chain(more.iter().map(String::as_str));
        let heard = heard.chain(field.comment.as_deref());
        let heard = heard.collect::<Vec<_>>().join(", ");
        let picked = self.picked == Some(Pick::Column(table, column));
        let name = format!("db-diagram-column-{}", field.name);
        v_flex()
            .id(("db-diagram-column", column))
            .debug_selector(move || name)
            .role(Role::Button)
            .aria_label(heard)
            .aria_toggled(if picked {
                Toggled::True
            } else {
                Toggled::False
            })
            .px_1p5()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .map(ui::tab_stop)
            .when(picked, |d| d.bg(ui::accent().opacity(0.12)))
            .hover(|d| d.bg(ui::surface_hover()))
            .child(
                h_flex()
                    .items_start()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_none()
                            .w(rems(13. / 16.))
                            .pt(rems(3. / 16.))
                            .children(mark.map(|(icon, tone)| {
                                Icon::new(icon).size(rems(11. / 16.)).text_color(tone)
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(rems(13. / 16.))
                            .when(key, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(field.name.clone()),
                    )
                    .child(
                        code(field.written.clone())
                            .max_w(rems(140. / 16.))
                            .text_right()
                            .text_color(ui::muted()),
                    )
                    .when(required, |d| {
                        d.child(
                            code(language::text(cx, "database.diagram.required"))
                                .flex_none()
                                .text_size(ui::code_rems(9.))
                                .text_color(ui::faint()),
                        )
                    }),
            )
            .children((!more.is_empty()).then(|| {
                quiet(more.join(" · "))
                    .pl(rems(19. / 16.))
                    .text_size(rems(11.5 / 16.))
            }))
            .children(field.comment.clone().map(|comment| {
                div()
                    .pl(rems(19. / 16.))
                    .text_size(rems(12. / 16.))
                    .child(comment)
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                let pick = Pick::Column(table, column);
                this.pick(Some(if picked { Pick::Table(table) } else { pick }), cx);
            }))
            .test_support()
            .into_any_element()
    }

    /// The table at the other end of a relation, which a press goes to.
    fn other_row(
        &self,
        table: usize,
        relation: usize,
        own: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let r = &self.graph.relations[relation];
        let other = r.other(table);
        let info = &self.catalog.tables[other].id;
        let name = match self.graph.schema[other] == self.graph.schema[table] {
            true => info.name.clone(),
            false => format!("{}.{}", info.schema, info.name),
        };
        let columns: Vec<String> = r
            .columns
            .iter()
            .map(|(from, to)| format!("{from} → {to}"))
            .collect();
        let columns = columns.join(", ");
        let guessed = language::text(cx, "database.diagram.guessed");
        let heard = match r.guessed {
            true => format!("{name}, {columns}, {guessed}"),
            false => format!("{name}, {columns}"),
        };
        let id = match own {
            true => format!("db-diagram-to-{relation}"),
            false => format!("db-diagram-by-{relation}"),
        };
        let selector = match own {
            true => format!("db-diagram-to-{name}"),
            false => format!("db-diagram-by-{name}"),
        };
        let tone = ui::tint(self.graph.tint(&self.catalog, other));
        h_flex()
            .id(SharedString::from(id))
            .debug_selector(move || selector)
            .role(Role::Button)
            .aria_label(heard)
            .items_start()
            .gap_1p5()
            .px_1p5()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .map(ui::tab_stop)
            .hover(|d| d.bg(ui::surface_hover()))
            .child(
                div().flex_none().pt(rems(3. / 16.)).child(
                    Icon::new(IconName::Table)
                        .size(rems(12. / 16.))
                        .text_color(tone),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .text_size(rems(13. / 16.))
                            .child(div().min_w_0().child(name))
                            .when(r.guessed, |d| d.child(ui::chip(guessed, ui::warning()))),
                    )
                    .child(code(columns).text_color(ui::muted())),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.and_back(window, cx, |this, cx| this.go_to(Pick::Table(other), cx))
            }))
            .test_support()
            .into_any_element()
    }

    /// A relation in words: its columns, and then how many of each side.
    pub(super) fn relation_said(&self, relation: usize, cx: &App) -> Vec<String> {
        let r = &self.graph.relations[relation];
        let name = |table: usize| self.catalog.tables[table].id.name.as_str();
        let ends = [("from", name(r.from)), ("to", name(r.to))];
        let columns = r
            .columns
            .iter()
            .map(|(from, to)| format!("{}.{from} → {}.{to}", name(r.from), name(r.to)));
        let mut said = vec![columns.collect::<Vec<_>>().join("\n")];
        said.push(say(
            cx,
            match r.many {
                true => "database.diagram.relation.many",
                false => "database.diagram.relation.one",
            },
            &ends,
        ));
        if r.optional {
            said.push(say(cx, "database.diagram.relation.optional", &ends));
        }
        if r.guessed {
            said.push(language::text(cx, "database.diagram.guessed.whole"));
        }
        said
    }

    fn relation_rows(&self, relation: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let r = &self.graph.relations[relation];
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, line) in self.relation_said(relation, cx).into_iter().enumerate() {
            rows.push(match i {
                0 => v_flex()
                    .children(line.lines().map(|line| code(line.to_string())))
                    .into_any_element(),
                _ => quiet(line).into_any_element(),
            });
        }
        if !r.name.is_empty() {
            rows.push(
                v_flex()
                    .gap_1()
                    .child(ui::section_label(language::text(
                        cx,
                        "database.diagram.relation.name",
                    )))
                    .child(code(r.name.clone()))
                    .into_any_element(),
            );
        }
        rows.push(
            v_flex()
                .gap_1()
                .child(ui::section_label(language::text(
                    cx,
                    "database.diagram.relation.tables",
                )))
                .child(self.other_row(r.from, relation, true, cx))
                .when(r.from != r.to, |d| {
                    d.child(self.other_row(r.to, relation, false, cx))
                })
                .into_any_element(),
        );
        rows
    }
}
