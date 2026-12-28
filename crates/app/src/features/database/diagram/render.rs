//! The screen drawn: the tools, what shows of the database, the canvas with
//! the list of the search over it, and the panel at the side. It lays itself
//! out by the width it gets, never by the window's.

use std::ops::Range;

use gentle_core::db::graph::schema_tint;
use gentle_core::db::model::Engine;
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Icon, Sizable as _, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::paint::Picture;
use super::*;
use crate::shared::button::ActionButton;
use crate::shared::canvas::motion::TWEEN_FRAME;
use crate::shared::ui::{self, ScrollArea as _};

/// Under this width (px at 100 %) the tools are their icons.
const LABELED: f32 = 960.;
/// Under this one the search has a line of its own, and the panel goes under
/// the canvas.
const NARROW: f32 = 700.;
/// Under this one there is no minimap: it would cover what it is of.
const TINY: f32 = 460.;
/// What the minimap and the controls take at the foot of the canvas.
const FOOT: f32 = 116.;
/// The panel's width, and how much of the height it takes under the canvas.
const PANEL: f32 = 300.;
const UNDER: f32 = 0.46;
/// The rows of the search's list: how tall, and how many before it scrolls.
const ROW: f32 = 30.;
const ROWS: usize = 9;

/// What the width leaves room for.
#[derive(Clone, Copy)]
pub(super) struct Fit {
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
pub(super) fn action(
    id: impl Into<SharedString>,
    icon: IconName,
    label: String,
    labeled: bool,
) -> ActionButton {
    let id = id.into();
    let selector = id.clone();
    let button = ActionButton::new(id)
        .small()
        .icon(Icon::new(icon))
        .debug_selector(move || selector.to_string());
    ui::tab_stop(match labeled {
        true => button.label(label),
        false => button.tooltip(label),
    })
}

/// Text for who sees and for who hears.
fn status(id: &'static str, text: String) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Status)
        .aria_label(text.clone())
        .min_w_0()
        .child(text)
}

impl DiagramView {
    fn layout(
        &mut self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let fit = Fit::of(f32::from(width) / f32::from(window.rem_size()) * 16.);
        let empty = self.catalog.tables.is_empty();
        let panel = (!empty).then(|| self.render_details(cx)).flatten();
        let panel = panel.map(|panel| {
            let panel = div()
                .id("db-diagram-panel")
                .debug_selector(|| "db-diagram-panel".into())
                .flex_none()
                .border_color(ui::border())
                .child(panel);
            match fit.narrow {
                true => panel.w_full().h(relative(UNDER)).border_t_1(),
                false => panel.h_full().w(rems(PANEL / 16.)).border_l_1(),
            }
        });
        // First of all: it says from how far the tables are seen.
        let canvas = match empty {
            true => self.render_empty(cx).into_any_element(),
            false => self.render_canvas(fit, window, cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .text_color(ui::fg())
            .child(self.render_tools(fit, window, cx))
            .children(self.render_only(fit, cx))
            .children(self.render_note(cx))
            .child(
                div()
                    .flex()
                    .when(fit.narrow, |d| d.flex_col())
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(ui::border())
                    .child(canvas)
                    .children(panel),
            )
            .when(!empty, |d| d.child(self.render_foot(fit, cx)))
    }

    // ── Tools ──────────────────────────────────────────────────────────────

    fn render_tools(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let empty = self.catalog.tables.is_empty();
        let input = self.search_field(window, cx);
        let search = ui::field()
            .h(rems(30. / 16.))
            .debug_selector(|| "db-diagram-search".into())
            .capture_key_down(cx.listener(Self::search_key))
            .map(|d| match fit.narrow {
                true => d.w_full(),
                false => d.flex_1().max_w(rems(340. / 16.)).min_w_0(),
            })
            .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
            .child(Input::new(&input).appearance(false).small().disabled(empty));
        let view = cx.entity();
        let whole = self.state.all_whole(&self.catalog);
        let folds = [
            language::text(cx, "database.diagram.fold.keys"),
            language::text(cx, "database.diagram.fold.whole"),
        ];
        // One of them for all, or none when some goes its own way, or when
        // from so far neither is seen.
        let seen = self.state.turned.is_empty() && self.detailed(window.rem_size());
        let now = seen.then_some(usize::from(whole));
        let folds = ui::segmented(
            "db-diagram-folds",
            language::text(cx, "database.diagram.fold"),
            &folds,
            now,
            move |&at, _, cx| view.update(cx, |this, cx| this.fold_all(at == 1, cx)),
        );
        let schemas = self
            .graph
            .several_schemas()
            .then(|| self.render_schemas(fit, cx));
        let label = language::text(cx, "database.diagram.tidy");
        let tidy = action(
            "db-diagram-tidy",
            IconName::WandSparkles,
            label,
            fit.labeled,
        )
        .disabled(!self.untidy())
        .on_click(cx.listener(|this, _, _, cx| this.tidy(cx)));
        let tools = h_flex()
            .flex_none()
            .gap_2()
            .when(empty, |d| d.invisible())
            .child(
                div()
                    .debug_selector(|| "db-diagram-folds".into())
                    .child(folds),
            )
            .children(schemas)
            .child(tidy)
            .child(self.render_out(fit, cx));
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_2()
            .py_2()
            .px(rems(if fit.narrow { 12. } else { 16. } / 16.))
            .child(search)
            .child(div().flex_1())
            .child(tools)
    }

    /// The schemas, each one shown or not.
    fn render_schemas(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let all = self.graph.schemas.len();
        let hidden = self.graph.schemas.iter();
        let hidden = hidden.filter(|name| self.state.hidden.contains(*name));
        let label = match hidden.count() {
            0 => language::text(cx, "database.diagram.schemas"),
            hidden => {
                let (shown, all) = ((all - hidden).to_string(), all.to_string());
                let values = [("n", shown.as_str()), ("all", all.as_str())];
                say(cx, "database.diagram.schemas.some", &values)
            }
        };
        let trigger = action("db-diagram-schemas", IconName::Layers, label, fit.labeled);
        let (toggle, view) = (cx.weak_entity(), cx.weak_entity());
        Popover::new("db-diagram-schemas-pop")
            .trigger(trigger)
            .open(self.schemas_open)
            .appearance(false)
            .anchor(Anchor::TopRight)
            .on_open_change(move |open, _, cx| {
                let _ = toggle.update(cx, |this, cx| {
                    this.schemas_open = *open;
                    cx.notify();
                });
            })
            .content(move |_, _, cx| {
                let inside = view.update(cx, |this, cx| this.schemas_list(cx));
                ui::popover_in("db-diagram-schemas-in", div())
                    .child(inside.unwrap_or_else(|_| div().into_any_element()))
            })
    }

    fn schemas_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let schemas: Vec<AnyElement> = self
            .graph
            .schemas
            .iter()
            .enumerate()
            .map(|(schema, name)| {
                let shown = !self.state.hidden.contains(name);
                let own = self.graph.schema.iter().filter(|own| **own == schema);
                let tables = own.count();
                let (one, many) = (
                    "database.diagram.tables.one",
                    "database.diagram.tables.many",
                );
                let heard = format!("{name}, {}", count(cx, tables, one, many));
                let selector = format!("db-diagram-schema-{name}");
                h_flex()
                    .debug_selector(move || selector)
                    .h(rems(28. / 16.))
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .size(rems(8. / 16.))
                            .rounded_full()
                            .bg(ui::tint(schema_tint(schema))),
                    )
                    .child(
                        div().flex_1().min_w_0().overflow_hidden().child(
                            Checkbox::new(("db-diagram-schema", schema))
                                .small()
                                .label(name.clone())
                                .accessibility_label(heard)
                                .checked(shown)
                                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                    this.show_schema(schema, *on, cx)
                                })),
                        ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(ui::muted())
                            .child(tables.to_string()),
                    )
                    .into_any_element()
            })
            .collect();
        ui::island(cx)
            .w(rems(240. / 16.))
            .p_3()
            .child(
                div()
                    .id("db-diagram-schemas-list")
                    .max_h(rems(320. / 16.))
                    .scroll_y()
                    .child(v_flex().children(schemas)),
            )
            .into_any_element()
    }

    fn render_out(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label = language::text(cx, "database.diagram.export");
        let image = language::text(cx, "database.diagram.image");
        let mermaid = language::text(cx, "database.diagram.mermaid");
        let view = cx.weak_entity();
        action("db-diagram-export", IconName::Download, label, fit.labeled)
            .disabled(self.exporting.is_some() || self.laid.is_none())
            .dropdown_menu(move |menu, _, _| {
                let (save, copy) = (view.clone(), view.clone());
                menu.item(
                    PopupMenuItem::new(image.clone())
                        .icon(Icon::new(IconName::Download))
                        .on_click(move |_, _, cx| {
                            let _ = save.update(cx, |this, cx| this.save_image(cx));
                        }),
                )
                .item(
                    PopupMenuItem::new(mermaid.clone())
                        .icon(Icon::new(IconName::Copy))
                        .on_click(move |_, _, cx| {
                            let _ = copy.update(cx, |this, cx| this.copy_mermaid(cx));
                        }),
                )
            })
    }

    // ── What shows ─────────────────────────────────────────────────────────

    /// Which tables show when they aren't all, or the question of a way.
    fn render_only(&self, fit: Fit, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = |table: usize| self.catalog.tables[table].id.name.as_str();
        let bar = h_flex()
            .flex_none()
            .flex_wrap()
            .gap_2()
            .pb_2()
            .px(rems(if fit.narrow { 12. } else { 16. } / 16.))
            .text_size(rems(13. / 16.));
        if let Some(from) = self.way_from {
            let text = say(cx, "database.diagram.way.ask", &[("from", name(from))]);
            let label = language::text(cx, "database.diagram.cancel");
            return Some(
                bar.child(Icon::new(IconName::Route).small().text_color(ui::accent()))
                    .child(status("db-diagram-way-ask", text).flex_1())
                    .child(
                        action("db-diagram-way-cancel", IconName::X, label, true).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.and_back(window, cx, |this, cx| {
                                    this.way_from = None;
                                    cx.notify();
                                })
                            }),
                        ),
                    )
                    .into_any_element(),
            );
        }
        let (icon, text, steps) = match self.only.as_ref()? {
            Only::Near { table, steps } => {
                let text = say(cx, "database.diagram.near", &[("table", name(*table))]);
                (IconName::Network, text, Some((*table, *steps)))
            }
            Only::Way { from, to, way } => {
                let ends = [("from", name(*from)), ("to", name(*to))];
                let text = match way {
                    Some(way) => {
                        let (one, many) =
                            ("database.diagram.steps.one", "database.diagram.steps.many");
                        let steps = count(cx, way.relations.len(), one, many);
                        let [from, to] = ends;
                        let ends = [from, to, ("steps", steps.as_str())];
                        say(cx, "database.diagram.way", &ends)
                    }
                    None => say(cx, "database.diagram.way.none", &ends),
                };
                (IconName::Route, text, None)
            }
        };
        let steps = steps.map(|(table, steps)| {
            let view = cx.entity();
            let (one, many) = ("database.diagram.steps.one", "database.diagram.steps.many");
            let labels = [1, 2].map(|steps| count(cx, steps, one, many));
            ui::segmented(
                "db-diagram-steps",
                language::text(cx, "database.diagram.steps"),
                &labels,
                Some(steps - 1),
                move |&at, _, cx| view.update(cx, |this, cx| this.only_near(table, at + 1, cx)),
            )
        });
        let label = language::text(cx, "database.diagram.all");
        Some(
            bar.child(Icon::new(icon).small().text_color(ui::accent()))
                .child(status("db-diagram-only", text))
                .children(steps.map(|steps| {
                    div()
                        .debug_selector(|| "db-diagram-steps".into())
                        .child(steps)
                }))
                .child(
                    action("db-diagram-all", IconName::Undo2, label, true).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.and_back(window, cx, |this, cx| this.only(None, cx))
                        },
                    )),
                )
                .into_any_element(),
        )
    }

    /// What has to be known to read it: that there are no relations, or that
    /// they are guesses.
    fn render_note(&self, cx: &App) -> Option<AnyElement> {
        if self.catalog.tables.is_empty() {
            return None;
        }
        let mongo = self.catalog.engine == Engine::Mongo;
        let guessed = self.graph.relations.iter().any(|r| r.guessed);
        let text = match (self.graph.relations.is_empty(), mongo, guessed) {
            (true, true, _) => "database.diagram.none.mongo",
            (true, false, _) => "database.diagram.none",
            (_, true, _) => "database.diagram.guessed.mongo",
            (_, _, true) => "database.diagram.guessed.note",
            _ => return None,
        };
        let note = status("db-diagram-note", language::text(cx, text));
        Some(
            h_flex()
                .flex_none()
                .items_start()
                .gap_2()
                .px_4()
                .py_2()
                .bg(ui::well())
                .text_size(rems(12.5 / 16.))
                .text_color(ui::muted())
                .child(
                    div()
                        .flex_none()
                        .pt(rems(2. / 16.))
                        .child(Icon::new(IconName::Info).small().text_color(ui::info())),
                )
                .child(note.flex_1())
                .into_any_element(),
        )
    }

    fn render_empty(&self, cx: &App) -> impl IntoElement + use<> {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .child(Icon::new(IconName::Inbox).text_color(ui::faint()))
            .child(
                status(
                    "db-diagram-empty",
                    language::text(cx, "database.diagram.empty"),
                )
                .text_sm()
                .text_center()
                .text_color(ui::muted()),
            )
    }

    // ── Canvas ─────────────────────────────────────────────────────────────

    fn render_canvas(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rem = window.rem_size();
        self.rem = rem;
        let content = self.content();
        // The minimap and the controls go over no table when all is seen.
        let tall = self.canvas.bounds.get().size.height;
        let foot = rems(FOOT / 16.).to_pixels(rem);
        self.canvas.foot = match fit.tiny || tall < foot * 3.5 {
            true => 0.,
            false => f32::from(foot),
        };
        // Fitted once there is something to fit.
        let laid = self.laid.is_some();
        let mut moves = laid && self.canvas.prepare(content, rem);
        if laid && std::mem::take(&mut self.fit) {
            self.canvas.fit_animated(rem, cx);
            moves = true;
        }
        // With the panel just opened or closed the canvas isn't measured yet.
        let beside = self.picked.is_some();
        let measured = std::mem::replace(&mut self.beside, beside) == beside;
        if self.go.is_some() && measured {
            self.arrive_at(rem, cx);
            moves = true;
        } else if self.go.is_some() {
            ui::request_animation_frame(window);
        }
        if moves && !cx.reduce_motion() {
            ui::request_frame_in(TWEEN_FRAME, window, cx);
        }
        let hand = match (&self.drag, self.canvas.is_panning(), self.hover) {
            (Some(drag), ..) if drag.moved => CursorStyle::ClosedHand,
            (_, true, _) => CursorStyle::ClosedHand,
            (.., Some(_)) => CursorStyle::PointingHand,
            _ => CursorStyle::OpenHand,
        };
        let drawn = self.laid.clone().map(|laid| self.picture(laid, rem, cx));
        let bounds = self.canvas.bounds.clone();
        let painter = canvas(
            move |now, window, _| {
                // It is fitted once it is known how big it is.
                if bounds.replace(now).size != now.size {
                    ui::request_animation_frame(window);
                }
            },
            move |bounds, _, window, cx| {
                if let Some(picture) = drawn {
                    picture.paint(bounds, window, cx);
                }
            },
        );
        let minimap = self.laid.as_ref().filter(|_| !fit.tiny).map(|laid| {
            let tables = laid.tables.iter().zip(&laid.rects);
            let boxes = tables.filter(|(table, _)| !self.is_hidden(**table));
            let boxes = boxes.map(|(&table, rect)| {
                let tone = ui::tint(self.graph.tint(&self.catalog, table));
                (*rect, tone.opacity(0.6))
            });
            canvas::minimap(&self.canvas, boxes.collect(), rem, cx)
        });
        let working = self.laid.is_none().then(|| {
            h_flex()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .gap_2()
                .text_sm()
                .text_color(ui::muted())
                .child(Spinner::new().small())
                .child(language::text(cx, "database.diagram.working"))
        });
        div()
            .id("db-diagram-canvas")
            .debug_selector(|| "db-diagram-canvas".into())
            .role(Role::Group)
            .aria_label(self.heard(cx))
            .track_focus(&self.focus)
            .tab_index(0)
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(ui::well())
            .cursor(hand)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::down))
            .on_mouse_move(cx.listener(Self::moved_to))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.up(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.up(cx)))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over && this.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(Self::scrolled))
            .on_pinch(cx.listener(Self::pinched))
            .child(painter.absolute().size_full())
            .child(canvas::controls(cx))
            .children(minimap)
            .children(self.render_tip(rem, cx))
            .children(working)
            .children(self.listing.then(|| self.render_list(fit, cx)))
            .test_support()
    }

    fn picture(&self, laid: Arc<Layout>, rem: Pixels, cx: &App) -> Picture {
        let mut more: Vec<usize> = laid.rows.iter().map(|rows| rows.more).collect();
        more.sort_unstable();
        more.dedup();
        let detailed = self.detailed(rem);
        let more = more.into_iter().filter(|n| *n > 0 && detailed);
        let more = more.map(|n| (n, more_said(n, cx).into()));
        let tables = 0..self.catalog.tables.len();
        Picture {
            catalog: self.catalog.clone(),
            graph: self.graph.clone(),
            hidden: tables.map(|table| self.is_hidden(table)).collect(),
            foldable: self.foldable.clone(),
            lit: self.lit(),
            picked: self.picked,
            hover: self.hover,
            detailed,
            scale: self.canvas.scale(rem),
            unit: f32::from(rem) / 16.,
            pan: self.canvas.pan,
            texts: self.texts.clone(),
            more: more.collect(),
            required: language::text(cx, "database.diagram.required").into(),
            laid,
        }
    }

    /// What the canvas is, for who doesn't see it.
    fn heard(&self, cx: &App) -> String {
        let mut heard = self.counted(cx);
        if let Some(table) = self.picked_table() {
            let name = &self.catalog.tables[table].id.name;
            heard = format!(
                "{heard}. {}",
                say(cx, "database.diagram.chosen", &[("table", name)])
            );
        }
        heard
    }

    /// How many tables and relations show.
    fn counted(&self, cx: &App) -> String {
        let shown: HashSet<usize> = self.shown().into_iter().collect();
        let seen = |table: usize| shown.contains(&table) && !self.is_hidden(table);
        let tables = shown.iter().filter(|table| seen(**table)).count();
        let relations = self.graph.relations.iter();
        let relations = relations.filter(|r| seen(r.from) && seen(r.to)).count();
        format!(
            "{} · {}",
            count(
                cx,
                tables,
                "database.diagram.tables.one",
                "database.diagram.tables.many"
            ),
            count(
                cx,
                relations,
                "database.diagram.relations.one",
                "database.diagram.relations.many"
            )
        )
    }

    /// Beside the pointer: a relation's columns, or a table seen from far.
    fn render_tip(&self, rem: Pixels, cx: &App) -> Option<AnyElement> {
        let hover = self.hover.filter(|_| self.drag.is_none())?;
        let lines = match hover {
            Pick::Relation(r) => self.relation_said(r, cx),
            Pick::Table(table) if !self.detailed(rem) => {
                let info = &self.catalog.tables[table];
                let (one, many) = (
                    "database.diagram.columns.one",
                    "database.diagram.columns.many",
                );
                let columns = count(cx, info.fields.len(), one, many);
                let more = match self.graph.several_schemas() {
                    true => format!("{} · {columns}", info.id.schema),
                    false => columns,
                };
                vec![info.id.name.clone(), more]
            }
            _ => return None,
        };
        let size = self.canvas.bounds.get().size;
        // On the side of the pointer that has room.
        let (left, up) = (
            self.pointer.x > size.width / 2.,
            self.pointer.y > size.height / 2.,
        );
        let gap = px(14.);
        let mut lines = lines.into_iter();
        let first = lines.next()?;
        Some(
            div()
                .debug_selector(|| "db-diagram-tip".into())
                .absolute()
                .map(|d| match left {
                    true => d.right(size.width - self.pointer.x + gap),
                    false => d.left(self.pointer.x + gap),
                })
                .map(|d| match up {
                    true => d.bottom(size.height - self.pointer.y + gap),
                    false => d.top(self.pointer.y + gap),
                })
                .max_w((size.width / 2.).min(rems(360. / 16.).to_pixels(rem)))
                .px_2()
                .py_1p5()
                .rounded_lg()
                .bg(ui::popover_bg())
                .border_1()
                .border_color(ui::border_strong())
                .shadow_md()
                .child(
                    div()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(11.5))
                        .child(first),
                )
                .children(lines.map(|line| {
                    div()
                        .text_size(rems(11.5 / 16.))
                        .text_color(ui::muted())
                        .child(line)
                }))
                .into_any_element(),
        )
    }

    // ── The list of the search ─────────────────────────────────────────────

    /// Every table, or what the search finds: the diagram for the keyboard
    /// and for a screen reader.
    fn render_list(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let found = self.hits.len();
        let rows = uniform_list(
            "db-diagram-hits",
            found,
            cx.processor(|this, rows: Range<usize>, _, cx| {
                rows.filter_map(|at| this.render_hit(at, cx)).collect()
            }),
        )
        .track_scroll(&self.list)
        .h(rems(found.min(ROWS) as f32 * ROW / 16.));
        let none = (found == 0).then(|| {
            status(
                "db-diagram-found-none",
                language::text(cx, "database.diagram.search.none"),
            )
            .p_2()
            .text_size(rems(13. / 16.))
            .text_color(ui::muted())
        });
        let width = (fit.width - 24.).min(if fit.narrow { 420. } else { 340. });
        div()
            .id("db-diagram-list")
            .debug_selector(|| "db-diagram-list".into())
            .role(Role::ListBox)
            .aria_label(language::text(cx, "database.diagram.search.list"))
            .absolute()
            .top(rems(6. / 16.))
            .left(rems(if fit.narrow { 12. } else { 16. } / 16.))
            .w(rems(width / 16.))
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                ui::island(cx)
                    .p(rems(6. / 16.))
                    .children(none)
                    .when(found > 0, |d| d.child(rows)),
            )
    }

    fn render_hit(&self, at: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hit = *self.hits.get(at)?;
        let info = &self.catalog.tables[hit.table];
        let field = hit.column.and_then(|column| info.fields.get(column));
        let (icon, name, beside) = match field {
            Some(field) => (IconName::Hash, &field.name, info.id.name.clone()),
            None => {
                let schema = match self.graph.several_schemas() {
                    true => info.id.schema.clone(),
                    false => String::new(),
                };
                (IconName::Table, &info.id.name, schema)
            }
        };
        let heard = match field {
            Some(field) => {
                let values = [("column", field.name.as_str()), ("table", &info.id.name)];
                say(cx, "database.diagram.search.column", &values)
            }
            None => {
                let (one, many) = (
                    "database.diagram.columns.one",
                    "database.diagram.columns.many",
                );
                let columns = count(cx, info.fields.len(), one, many);
                match beside.is_empty() {
                    true => format!("{name}, {columns}"),
                    false => format!("{name}, {beside}, {columns}"),
                }
            }
        };
        let on = at == self.at;
        let tone = ui::tint(self.graph.tint(&self.catalog, hit.table));
        Some(
            h_flex()
                .id(("db-diagram-hit", at))
                .debug_selector(move || format!("db-diagram-hit-{at}"))
                .role(Role::ListBoxOption)
                .aria_label(heard)
                .aria_selected(on)
                .h(rems(ROW / 16.))
                .w_full()
                .min_w_0()
                .gap_2()
                .px_2()
                .rounded(rems(ui::ISLAND_ROW / 16.))
                .cursor_pointer()
                .text_size(rems(13. / 16.))
                .when(on, |d| d.bg(ui::surface_hover()))
                .hover(|d| d.bg(ui::surface_hover()))
                .child(Icon::new(icon).xsmall().text_color(tone))
                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                .child(
                    div()
                        .flex_none()
                        .max_w(rems(150. / 16.))
                        .truncate()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(beside),
                )
                // The field keeps the keyboard, so that the list stays.
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |this, _, window, cx| this.find(hit, window, cx)))
                .test_support()
                .into_any_element(),
        )
    }

    // ── The foot ───────────────────────────────────────────────────────────

    fn render_foot(&self, fit: Fit, cx: &App) -> impl IntoElement + use<> {
        let said = self.said.as_ref().map(|said| {
            let (icon, tone) = match said.failed {
                true => (IconName::CircleAlert, ui::danger()),
                false => (IconName::CircleCheck, ui::success()),
            };
            h_flex()
                .min_w_0()
                .gap_1p5()
                .child(Icon::new(icon).xsmall().text_color(tone))
                .child(status("db-diagram-said", said.text.clone()))
        });
        let exporting = self.exporting.is_some().then(|| {
            h_flex()
                .gap_1p5()
                .child(Spinner::new().xsmall())
                .child(language::text(cx, "database.diagram.image.working"))
        });
        let guessed = self.graph.relations.iter().any(|r| r.guessed).then(|| {
            let dash = || div().w(rems(5. / 16.)).h(px(1.5)).bg(look_line());
            h_flex()
                .flex_none()
                .gap_1p5()
                .child(h_flex().gap(px(3.)).children([dash(), dash(), dash()]))
                .child(language::text(cx, "database.diagram.guessed"))
        });
        let quiet = said.is_none() && exporting.is_none();
        let keys = (fit.labeled && quiet).then(|| {
            div()
                .flex_none()
                .text_color(ui::faint())
                .child(language::text(cx, "database.diagram.keys"))
        });
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .py_1p5()
            .px(rems(if fit.narrow { 12. } else { 16. } / 16.))
            .border_t_1()
            .border_color(ui::border())
            .text_xs()
            .text_color(ui::muted())
            .child(status("db-diagram-count", self.counted(cx)).flex_none())
            .children(guessed)
            .child(div().flex_1())
            .children(exporting)
            .children(said)
            .children(keys)
    }
}

fn look_line() -> Hsla {
    crate::shared::canvas::look::line()
}

/// `n` columns more.
pub(super) fn more_said(n: usize, cx: &App) -> String {
    count(
        cx,
        n,
        "database.diagram.more.one",
        "database.diagram.more.many",
    )
}

impl Render for DiagramView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::shared::diagnostics::render("DiagramView");
        let view = cx.entity();
        div()
            .debug_selector(|| "db-diagram".into())
            .key_context("DatabaseDiagram")
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .child(container_query(move |size, window, cx| {
                view.update(cx, |this, cx| {
                    this.layout(size.width, window, cx).into_any_element()
                })
            }))
    }
}
