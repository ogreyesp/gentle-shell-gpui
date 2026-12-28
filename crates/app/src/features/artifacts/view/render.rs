//! The screen drawn: header, filters with their counts, search and the list,
//! as the project's screen (`project/view/render.rs`). It lays itself out by
//! the width it gets, never by the window's.

use std::time::{SystemTime, UNIX_EPOCH};

use gentle_core::sessions::relative_time;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, MoveDown};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::list::{Preview, kind};
use super::*;
use crate::features::artifacts;
use crate::shared::button::ActionButton;

/// Under this width (px at 100 %) the kind and the conversation go under the
/// name.
const NARROW: f32 = 680.;
/// Under this one the conversation does.
const NO_CONVERSATION: f32 = 860.;
/// Under this one the filters are a menu, and there are no looks.
const TINY: f32 = 300.;

/// The columns' widths, px at 100 %; the name has the rest.
const KIND: f32 = 124.;
const CONVERSATION: f32 = 190.;
const UPDATED: f32 = 100.;
const MENU: f32 = 28.;

/// What the width leaves room for.
#[derive(Clone, Copy)]
struct Fit {
    tiny: bool,
    narrow: bool,
    conversation: bool,
}

impl Fit {
    /// For `width`, px at 100 %.
    fn of(width: f32) -> Self {
        Self {
            tiny: width < TINY,
            narrow: width < NARROW,
            conversation: width >= NO_CONVERSATION,
        }
    }
}

fn cell(width: f32) -> Div {
    div().w(rems(width / 16.)).flex_none()
}

fn now_ms() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_millis() as i64)
}

/// What a row offers, by its button and by the right one.
fn row_menu(
    view: WeakEntity<ArtifactsView>,
    listed: Arc<Listed>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + Clone + 'static {
    move |menu, _, cx| {
        let which = listed.artifact.key();
        let asks = |text: &'static str, icon: IconName, event: ArtifactsEvent, cx: &App| {
            let view = view.clone();
            PopupMenuItem::new(language::text(cx, text))
                .icon(Icon::new(icon))
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |_, cx| cx.emit(event.clone()));
                })
        };
        let menu = menu
            .item(asks(
                "artifacts.menu.pane",
                IconName::Columns2,
                ArtifactsEvent::Open(which.clone(), Some(Where::Pane)),
                cx,
            ))
            .item(asks(
                "artifacts.menu.window",
                IconName::PictureInPicture2,
                ArtifactsEvent::Open(which.clone(), Some(Where::Window)),
                cx,
            ));
        let menu = match listed.conversation == Conversation::Here {
            true => menu.item(asks(
                "artifacts.menu.conversation",
                IconName::MessageSquare,
                ArtifactsEvent::Conversation(which),
                cx,
            )),
            false => menu,
        };
        let (view, listed) = (view.clone(), listed.clone());
        menu.separator().item(
            PopupMenuItem::new(language::text(cx, "artifacts.menu.remove"))
                .icon(Icon::new(IconName::Trash))
                .danger()
                .on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.ask_to_remove(&listed, window, cx));
                }),
        )
    }
}

/// A still look at what one holds, under its name.
fn look(preview: &Preview, id: &str, cx: &App) -> AnyElement {
    let selector = format!("artifacts-look-{id}");
    let line = h_flex()
        .debug_selector(move || selector)
        .min_w_0()
        .overflow_hidden()
        .text_xs()
        .text_color(ui::muted());
    match preview {
        Preview::Columns(columns) => line
            .gap_1()
            .children(columns.iter().map(|(name, cards)| {
                h_flex()
                    .flex_none()
                    .gap_1()
                    .px_1p5()
                    .rounded_md()
                    .bg(ui::well())
                    .child(name.clone())
                    .child(
                        div()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(11.))
                            .text_color(ui::fg())
                            .child(cards.to_string()),
                    )
            }))
            .into_any_element(),
        Preview::Rows(rows) => {
            // By columns, so that each is as wide as its widest cell.
            let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
            line.gap_3()
                .font_family(ui::mono())
                .text_size(ui::code_rems(11.))
                .children((0..columns).map(|at| {
                    v_flex()
                        .flex_none()
                        .whitespace_nowrap()
                        .children(rows.iter().enumerate().map(|(row, cells)| {
                            let text = cells.get(at).cloned().unwrap_or_default();
                            // A line of its own, also when there is nothing in it.
                            let text = if text.is_empty() {
                                "\u{a0}".into()
                            } else {
                                text
                            };
                            div().when(row == 0, |d| d.text_color(ui::fg())).child(text)
                        }))
                }))
                .into_any_element()
        }
        Preview::Done(done, all) => {
            let said = language::text(cx, "artifacts.done")
                .replace("{done}", &done.to_string())
                .replace("{all}", &all.to_string());
            line.gap_2()
                .child(
                    div()
                        .flex_none()
                        .w(rems(72. / 16.))
                        .h(rems(4. / 16.))
                        .rounded_full()
                        .bg(ui::well())
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(ui::success())
                                .w(relative(*done as f32 / (*all).max(1) as f32)),
                        ),
                )
                .child(said)
                .into_any_element()
        }
        Preview::Bars(bars) => line
            .items_end()
            .gap(px(2.))
            .h(rems(18. / 16.))
            .children(bars.iter().map(|part| {
                div()
                    .flex_none()
                    .w(rems(6. / 16.))
                    .h(relative(part.clamp(0.06, 1.)))
                    .rounded_t_sm()
                    .bg(ui::info().opacity(0.7))
            }))
            .into_any_element(),
    }
}

impl ArtifactsView {
    fn layout(
        &mut self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let fit = Fit::of(f32::from(width) / f32::from(window.rem_size()) * 16.);
        let body = match &self.read {
            None => h_flex()
                .debug_selector(|| "artifacts-loading".into())
                .flex_1()
                .justify_center()
                .gap_2()
                .text_sm()
                .text_color(ui::muted())
                .child(Spinner::new().small())
                .child(language::text(cx, "artifacts.loading"))
                .into_any_element(),
            Some(all) if all.is_empty() => self.render_none(cx).into_any_element(),
            Some(_) => self.render_body(fit, window, cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .text_color(ui::fg())
            .child(self.render_header(fit, cx))
            .child(body)
    }

    fn render_header(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (go, label, icon, event) = match self.place {
            Place::Pane => (
                "artifacts-to-window",
                "artifacts.open_window",
                IconName::PictureInPicture2,
                ArtifactsEvent::ToWindow,
            ),
            Place::Window => (
                "artifacts-to-pane",
                "artifacts.back_to_pane",
                IconName::Columns2,
                ArtifactsEvent::ToPane,
            ),
        };
        let (folder, name) = ui::split_path(&self.folder);
        ui::screen_header()
            .debug_selector(|| "artifacts-header".into())
            .flex_none()
            .when(fit.narrow, |d| d.px_3().flex_wrap().gap_2())
            .child(
                v_flex()
                    .min_w_0()
                    .map(|d| if fit.narrow { d.w_full() } else { d.flex_1() })
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(language::text(cx, "workspace.pane_kind.artifacts")),
                    )
                    .child(
                        div()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(12.))
                            .text_color(ui::muted())
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis_start()
                            .child(format!("{folder}{name}")),
                    ),
            )
            .child(ui::tab_stop(
                ActionButton::new(go)
                    .small()
                    .icon(Icon::new(icon))
                    .label(language::text(cx, label))
                    .debug_selector(move || go.into())
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone()))),
            ))
            .children(crate::shared::pane::close_button(cx.entity_id(), cx))
    }

    /// Nothing is kept: how things get in.
    fn render_none(&self, cx: &App) -> impl IntoElement + use<> {
        let said = |text: &'static str| {
            div()
                .max_w(rems(420. / 16.))
                .child(language::text(cx, text))
        };
        v_flex()
            .debug_selector(|| "artifacts-none".into())
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_3()
            .p_4()
            .text_center()
            .text_sm()
            .text_color(ui::muted())
            .child(Icon::new(IconName::Library).text_color(ui::faint()))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui::fg())
                    .child(language::text(cx, "artifacts.none.title")),
            )
            .child(said("artifacts.none.note"))
            .child(said("artifacts.none.why"))
    }

    fn render_body(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let filters = self.render_filters(fit, window, cx);
        let list = self.render_list(fit, window, cx);
        let note = language::text(cx, "artifacts.note");
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                v_flex()
                    .id("artifacts-scroll")
                    .size_full()
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .flex_none()
                            .map(|d| match fit {
                                Fit { tiny: true, .. } => d.p_2(),
                                Fit { narrow: true, .. } => d.p_3(),
                                _ => d.px_5().py_4(),
                            })
                            .gap_3()
                            .child(filters)
                            .child(list)
                            .child(div().text_xs().text_color(ui::muted()).child(note)),
                    ),
            )
            .vertical_scrollbar(&self.scroll)
    }

    fn render_filters(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let search = self.search_field(window, cx);
        let all = (None, "artifacts.filter.all", self.all().len());
        let kinds = counts(self.all()).into_iter();
        let filters: Vec<(Option<&'static str>, &'static str, usize)> = std::iter::once(all)
            .chain(kinds.map(|(kind, count)| (Some(kind.id), kind.many, count)))
            .collect();
        let group = h_flex()
            .id("artifacts-filters")
            .debug_selector(|| "artifacts-filters".into())
            .role(Role::Group)
            .aria_label(language::text(cx, "artifacts.filter"))
            .min_w_0()
            .map(|d| if fit.narrow { d.w_full() } else { d.flex_1() })
            .flex_wrap()
            .gap_1();
        let group = if fit.tiny {
            group.child(self.filter_menu(filters, cx))
        } else {
            group.children(filters.into_iter().map(|(filter, name, count)| {
                let on = self.filter == filter;
                ui::tab_stop(
                    ActionButton::new(name)
                        .small()
                        .selected(on)
                        .muted(!on)
                        .label(format!("{} {count}", language::text(cx, name)))
                        .debug_selector(move || name.into())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.filter = filter;
                            cx.notify();
                        })),
                )
            }))
        };
        h_flex()
            .w_full()
            .gap_2()
            .when(fit.narrow, |d| d.flex_wrap())
            .child(group)
            .child(
                ui::field()
                    .debug_selector(|| "artifacts-search".into())
                    .map(|d| {
                        if fit.narrow {
                            d.w_full()
                        } else {
                            d.w(rems(190. / 16.)).flex_none()
                        }
                    })
                    // From the field down to the rows.
                    .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                        this.go_to_row(0, window, cx);
                        cx.stop_propagation();
                    }))
                    .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
                    .child(
                        Input::new(&search)
                            .appearance(false)
                            .cleanable(true)
                            .small(),
                    ),
            )
    }

    /// The filters, where there is no room for them.
    fn filter_menu(
        &self,
        filters: Vec<(Option<&'static str>, &'static str, usize)>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let entries: Vec<_> = filters
            .into_iter()
            .map(|(filter, name, count)| (filter, format!("{} {count}", language::text(cx, name))))
            .collect();
        let now = self.filter;
        let mut labels = entries.iter();
        let label = labels.find(|(filter, _)| *filter == now);
        let label = label.map(|(_, label)| label.clone()).unwrap_or_default();
        ui::tab_stop(
            ActionButton::new("artifacts-filter-menu")
                .small()
                .label(label)
                .tooltip(language::text(cx, "artifacts.filter"))
                .dropdown_caret(true)
                .debug_selector(|| "artifacts-filter-menu".into()),
        )
        .dropdown_menu(move |menu, _, _| {
            entries.iter().fold(menu, |menu, (filter, label)| {
                let (view, filter) = (view.clone(), *filter);
                menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(filter == now)
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.filter = filter;
                                cx.notify();
                            });
                        }),
                )
            })
        })
    }

    fn render_list(&mut self, fit: Fit, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.shown(cx);
        if rows.is_empty() {
            return self.render_empty(cx);
        }
        self.follow_keyboard(&rows, window, cx);
        let head = self.render_columns(fit, cx);
        let now = now_ms();
        ui::card()
            .id("artifacts-list")
            .debug_selector(|| "artifacts-list".into())
            .role(Role::List)
            .aria_label(language::text(cx, "artifacts.list"))
            .map(|d| if fit.tiny { d.px_1() } else { d.px_2() })
            .py_1p5()
            .on_key_down(cx.listener(Self::on_row_key))
            .child(head)
            .children(
                rows.iter()
                    .map(|listed| self.render_row(listed, now, fit, cx)),
            )
            .into_any_element()
    }

    /// The filter and the search leave nothing.
    fn render_empty(&self, cx: &App) -> AnyElement {
        let query = self.query.trim();
        let (icon, text) = if query.is_empty() {
            let text = language::text(cx, "artifacts.empty.filter");
            (IconName::Inbox, text)
        } else {
            let text = language::text(cx, "artifacts.empty.search").replace("{query}", query);
            (IconName::Search, text)
        };
        v_flex()
            .debug_selector(|| "artifacts-empty".into())
            .items_center()
            .py_8()
            .gap_2()
            .text_sm()
            .text_color(ui::muted())
            .child(Icon::new(icon).text_color(ui::faint()))
            .child(text)
            .into_any_element()
    }

    /// The name of a column that orders the list by it.
    fn order_button(
        &self,
        id: &'static str,
        (name, tip): (&'static str, &'static str),
        order: Order,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let on = self.order == order;
        let (name, tip) = (language::text(cx, name), language::text(cx, tip));
        let arrow = match order {
            Order::Updated => IconName::ArrowDown,
            Order::Title => IconName::ArrowUp,
        };
        let shown = tip.clone();
        ui::tab_stop(
            h_flex()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .aria_label(tip)
                .aria_toggled(on.into())
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .hover(|d| d.text_color(ui::fg()))
                .when(on, |d| d.text_color(ui::fg()))
                .tooltip(move |window, cx| ui::tooltip(shown.clone()).build(window, cx)),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.order = order;
            cx.notify();
        }))
        .child(name)
        .when(on, |d| d.child(Icon::new(arrow).xsmall()))
        .test_support()
    }

    fn render_columns(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let head = |id: &'static str, width: f32, text: &'static str| {
            cell(width)
                .debug_selector(move || id.into())
                .child(language::text(cx, text))
        };
        let kind = (!fit.narrow).then(|| {
            let name = "artifacts.column.kind";
            head("artifacts-column-kind", KIND, name)
        });
        let whose = fit.conversation.then(|| {
            let name = "artifacts.column.conversation";
            head("artifacts-column-conversation", CONVERSATION, name)
        });
        let title = ("artifacts.column.title", "artifacts.order.title");
        let updated = ("artifacts.column.updated", "artifacts.order.updated");
        h_flex()
            .map(|d| if fit.narrow { d.gap_2() } else { d.gap_3() })
            .px_2()
            .min_h(rems(34. / 16.))
            .text_xs()
            .text_color(ui::muted())
            .child(h_flex().flex_1().min_w_0().child(self.order_button(
                "artifacts-order-title",
                title,
                Order::Title,
                cx,
            )))
            .children(kind)
            .children(whose)
            .child(cell(UPDATED).flex().justify_end().child(self.order_button(
                "artifacts-order-updated",
                updated,
                Order::Updated,
                cx,
            )))
            .child(cell(MENU))
    }

    fn render_row(
        &mut self,
        listed: &Arc<Listed>,
        now: i64,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let artifact = &listed.artifact;
        let which = artifact.key();
        let title = SharedString::from(artifacts::title(artifact, cx));
        let kind = kind(&artifact.kind);
        let name = language::text(cx, kind.name);
        let whose = artifact.conversation.trim().to_string();
        let ago = relative_time(now, artifact.updated as i64 * 1000, &|text| {
            language::text(cx, text)
        });
        let day = artifacts::written_on(artifact.updated, cx);
        let said = [title.to_string(), name.clone(), whose.clone(), ago.clone()];
        let said: Vec<String> = said.into_iter().filter(|part| !part.is_empty()).collect();
        // What has no column of its own goes under the name.
        let under = match fit {
            Fit { narrow: true, .. } => [name.as_str(), whose.as_str()].join(" · "),
            Fit {
                conversation: false,
                ..
            } => whose.clone(),
            _ => String::new(),
        };
        let under = under.trim_end_matches(" · ").to_string();
        let id = SharedString::from(format!("artifacts-row-{}", artifact.id));
        let menu_id = SharedString::from(format!("artifacts-menu-{}", artifact.id));
        let (selector, menu_selector) = (id.clone(), menu_id.clone());
        let menu = row_menu(cx.weak_entity(), listed.clone());
        let what = language::text(cx, "artifacts.menu").replace("{name}", &title);
        let bring = self.bring_in_sight(&which, cx);
        let open = which.clone();
        let row = ui::tab_stop(
            h_flex()
                .id(id)
                .debug_selector(move || selector.to_string())
                .role(Role::Button)
                .aria_label(said.join(", "))
                .when_some(self.rows.get(&which), |d, focus| d.track_focus(focus))
                .relative()
                .map(|d| if fit.narrow { d.gap_2() } else { d.gap_3() })
                .px_2()
                .py_1p5()
                .min_h(rems(38. / 16.))
                .rounded_lg()
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .hover(|d| d.bg(ui::surface_hover())),
        )
        .on_click(cx.listener(move |_, _, _, cx| {
            cx.emit(ArtifactsEvent::Open(open.clone(), None));
        }))
        .children(bring)
        .child(
            Icon::new(kind.icon)
                .small()
                .flex_none()
                .text_color(ui::info()),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .truncate()
                        .text_size(rems(13. / 16.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .when(!under.is_empty(), |d| {
                    d.child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(ui::muted())
                            .child(under),
                    )
                })
                .children(
                    (listed.preview.as_ref())
                        .filter(|_| !fit.tiny)
                        .map(|preview| look(preview, &artifact.id, cx)),
                ),
        )
        .when(!fit.narrow, |d| {
            d.child(
                cell(KIND)
                    .truncate()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(name),
            )
        })
        .when(fit.conversation, |d| {
            d.child(
                cell(CONVERSATION)
                    .truncate()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(whose),
            )
        })
        .child(
            cell(UPDATED)
                .id("artifacts-updated")
                .truncate()
                .text_right()
                .text_xs()
                .text_color(ui::muted())
                .tooltip(move |window, cx| ui::tooltip(day.clone()).build(window, cx))
                .child(ago),
        )
        .child(
            cell(MENU)
                // A press on it isn't one on the row.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    ui::tab_stop(
                        ActionButton::new(menu_id)
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Ellipsis))
                            .tooltip(what)
                            .debug_selector(move || menu_selector.to_string()),
                    )
                    .dropdown_menu(menu.clone()),
                ),
        )
        .test_support()
        .context_menu(menu);
        div()
            .border_t_1()
            .border_color(ui::border())
            .py(px(1.))
            .child(row)
            .into_any_element()
    }

    // ── Keyboard ────────────────────────────────────────────────────────────

    /// Give the keyboard to the row `at` of those shown.
    fn go_to_row(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.shown(cx);
        let row = rows.get(at.min(rows.len().saturating_sub(1)));
        let focus = row.and_then(|listed| self.rows.get(&listed.artifact.key()));
        if let Some(focus) = focus.cloned() {
            window.focus(&focus, cx);
            cx.notify();
        }
    }

    fn on_row_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let rows = self.shown(cx);
        let at = rows.iter().position(|listed| {
            let focus = self.rows.get(&listed.artifact.key());
            focus.is_some_and(|focus| focus.is_focused(window))
        });
        let Some(at) = at else { return };
        match event.keystroke.key.as_str() {
            "down" => self.go_to_row(at + 1, window, cx),
            "up" if at > 0 => self.go_to_row(at - 1, window, cx),
            // Over the first row is the search.
            "up" => {
                let search = self.search_field(window, cx);
                search.update(cx, |search, cx| search.focus(window, cx));
            }
            "home" => self.go_to_row(0, window, cx),
            "end" => self.go_to_row(rows.len(), window, cx),
            "delete" | "backspace" => self.ask_to_remove(&rows[at], window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Bring the row the keyboard came to in sight, once each time.
    fn follow_keyboard(&mut self, rows: &[Arc<Listed>], window: &Window, cx: &App) {
        let own: Vec<Key> = rows.iter().map(|listed| listed.artifact.key()).collect();
        for which in &own {
            if !self.rows.contains_key(which) {
                self.rows.insert(which.clone(), cx.focus_handle());
            }
        }
        let at = own.into_iter().find(|which| {
            let focus = self.rows.get(which);
            focus.is_some_and(|focus| focus.contains_focused(window, cx))
        });
        let at = at.filter(|_| window.last_input_was_keyboard());
        if self.followed != at {
            self.followed = at.clone();
            self.bring = at;
        }
    }

    /// What scrolls to the row of `which` as it is laid out, once, when the
    /// keyboard came to it. For a row that is `relative()`.
    fn bring_in_sight(
        &mut self,
        which: &Key,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        self.bring.take_if(|bring| bring == which)?;
        let (scroll, view) = (self.scroll.clone(), cx.entity_id());
        let look = move |row: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            let sight = scroll.bounds();
            let past =
                (row.bottom() - sight.bottom()).max(px(0.)) - (sight.top() - row.top()).max(px(0.));
            if past != px(0.) {
                let at = scroll.offset();
                scroll.set_offset(point(at.x, at.y - past));
                window.on_next_frame(move |_, cx| cx.notify(view));
            }
        };
        Some(canvas(look, |_, _, _, _| {}).absolute().inset_0())
    }
}

impl Render for ArtifactsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::shared::diagnostics::render("ArtifactsView");
        let view = cx.entity();
        div()
            .debug_selector(|| "artifacts".into())
            .key_context("Artifacts")
            .track_focus(&self.focus)
            .size_full()
            .child(container_query(move |size, window, cx| {
                view.update(cx, |this, cx| {
                    this.layout(size.width, window, cx).into_any_element()
                })
            }))
    }
}
