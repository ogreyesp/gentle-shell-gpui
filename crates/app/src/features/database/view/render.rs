//! The screen put together: its header, what it says of the connection, the
//! tables beside or over the rest, and what is open at the right. It lays
//! itself out by the width it gets, never by the window's.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, Sizable as _, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::words::{engine_name, place_of, problem_card, refused_said};
use super::*;
use crate::shared::button::ActionButton;

/// Under this width (px at 100 %) the tables go to a drawer.
const NARROW: f32 = 760.;
/// Under this one the header's buttons are their icons.
const LABELED: f32 = 980.;
/// Under this one the bars' are too.
const TINY: f32 = 420.;
/// The tables' width, beside and over the rest, and what they leave of it in
/// sight then.
const TREE: f32 = 248.;
const DRAWER: f32 = 300.;
const IN_SIGHT: f32 = 48.;

/// What the width leaves room for.
#[derive(Clone, Copy)]
pub(super) struct Fit {
    width: f32,
    labeled: bool,
    pub narrow: bool,
    pub tiny: bool,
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

/// A button of a bar, by its words.
pub(super) fn action(id: &'static str, icon: Option<IconName>, label: String) -> ActionButton {
    let button = ActionButton::new(id)
        .small()
        .label(label)
        .debug_selector(move || id.into());
    ui::tab_stop(match icon {
        Some(icon) => button.icon(Icon::new(icon)),
        None => button,
    })
}

/// The same by its icon, with its words over it.
pub(super) fn icon_action(id: &'static str, icon: IconName, label: String) -> ActionButton {
    ui::tab_stop(
        ActionButton::new(id)
            .small()
            .icon(Icon::new(icon))
            .tooltip(label)
            .debug_selector(move || id.into()),
    )
}

/// What there is where there is nothing yet, and what to do about it.
pub(super) fn instead(id: &'static str, icon: IconName, text: String) -> Stateful<Div> {
    v_flex()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Status)
        .aria_label(text.clone())
        .size_full()
        .items_center()
        .justify_center()
        .gap_3()
        .p_4()
        .text_center()
        .text_sm()
        .text_color(ui::muted())
        .child(Icon::new(icon).text_color(ui::faint()))
        .child(text)
}

impl DatabaseView {
    fn layout(
        &mut self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let fit = Fit::of(f32::from(width) / f32::from(window.rem_size()) * 16.);
        let body = match self.shown {
            Shown::List => self.render_connections(fit, cx).into_any_element(),
            Shown::Form(_) => self.render_form(fit, window, cx).into_any_element(),
            Shown::Work => self.render_work(fit, window, cx).into_any_element(),
        };
        let notes = self.render_notes(fit, window, cx);
        v_flex()
            .size_full()
            .text_color(ui::fg())
            .child(self.render_header(fit, cx))
            .when(!notes.is_empty(), |d| {
                d.child(
                    v_flex()
                        .flex_none()
                        .gap_2()
                        .px(rems(if fit.narrow { 12. } else { 16. } / 16.))
                        .py_2()
                        .border_b_1()
                        .border_color(ui::border())
                        .children(notes),
                )
            })
            .child(div().flex_1().min_h_0().relative().child(body))
    }

    fn render_header(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let at_work = matches!(self.shown, Shown::Work);
        let one = self.connection().filter(|_| at_work);
        let catalog = self.catalog().filter(|_| at_work);
        let (title, about) = match one {
            Some(one) => {
                let engine = one.engine.map(engine_name).unwrap_or_default();
                let version = catalog.map(|catalog| catalog.version.clone());
                let version = version.filter(|version| !version.is_empty());
                (one.name.clone(), version.unwrap_or(engine.into()))
            }
            None => {
                let title = match &self.shown {
                    Shown::Form(form) => form.title(cx),
                    _ => language::text(cx, "database.title"),
                };
                (title, language::text(cx, "database.about"))
            }
        };
        let place = one.map(|one| place_of(one, cx));
        let under = place.map_or(about.clone(), |place| format!("{about} · {place}"));
        let name = v_flex()
            .id("database-about")
            .role(Role::Group)
            .aria_label(heard([title.clone(), about]))
            .min_w_0()
            .map(|d| match fit.narrow {
                true => d.w_full(),
                false => d.flex_1(),
            })
            .child(line(title).text_base().font_weight(FontWeight::SEMIBOLD))
            .child(line(under).text_xs().text_color(ui::muted()));
        let reads = language::text(cx, "database.readonly");
        let reads = h_flex()
            .id("database-readonly")
            .debug_selector(|| "database-readonly".into())
            .role(Role::Note)
            .aria_label(reads.clone())
            .flex_none()
            .gap_1()
            .px_1p5()
            .py(px(1.))
            .rounded_md()
            .border_1()
            .border_color(ui::info().opacity(0.22))
            .bg(ui::info().opacity(0.12))
            .text_size(rems(10.5 / 16.))
            .text_color(ui::info())
            .child(Icon::new(IconName::Lock).xsmall())
            .child(reads)
            .tooltip({
                let why = match one.is_some() && self.could_write() {
                    true => language::text(cx, "database.could_write"),
                    false => language::text(cx, "database.readonly.why"),
                };
                move |window, cx| ui::tooltip(why.clone()).build(window, cx)
            });
        let button = |id, icon, label: String| match fit.labeled {
            true => action(id, Some(icon), label),
            false => icon_action(id, icon, label),
        };
        let mut ways: Vec<ActionButton> = Vec::new();
        match self.shown {
            Shown::List => ways.push(
                action(
                    "database-new",
                    Some(IconName::Plus),
                    language::text(cx, "database.new"),
                )
                .primary()
                .on_click(cx.listener(|this, _, _, cx| this.new_connection(cx))),
            ),
            Shown::Form(_) => {}
            Shown::Work => {
                if fit.narrow {
                    let tables = language::text(cx, "database.tree");
                    ways.push(
                        icon_action("database-tree-toggle", IconName::PanelLeft, tables).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.drawer = !this.drawer;
                                window.focus(&this.focus, cx);
                                cx.notify();
                            }),
                        ),
                    );
                }
                let list = language::text(cx, "database.connections");
                ways.push(
                    button("database-list", IconName::Database, list)
                        .on_click(cx.listener(|this, _, _, cx| this.show_list(cx))),
                );
                ways.extend(self.render_connecting(fit, cx));
            }
        }
        let (go, icon, event) = match self.place {
            Place::Pane => (
                "database-to-window",
                IconName::PictureInPicture2,
                DatabaseEvent::ToWindow,
            ),
            Place::Window => (
                "database-to-pane",
                IconName::Columns2,
                DatabaseEvent::ToPane,
            ),
        };
        let label = match self.place {
            Place::Pane => language::text(cx, "tables.open_window"),
            Place::Window => language::text(cx, "tables.back_to_pane"),
        };
        ways.push(
            button(go, icon, label)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event.clone()))),
        );
        ways.extend(crate::shared::pane::close_button(cx.entity_id(), cx));
        ui::screen_header()
            .flex_none()
            .when(fit.narrow, |d| d.px_3().py_2().flex_wrap().gap_2())
            .child(name)
            .child(reads)
            .when(fit.narrow, |d| d.child(div().flex_1()))
            .child(
                h_flex()
                    .flex_none()
                    .max_w_full()
                    .flex_wrap()
                    .gap_1()
                    .children(ways),
            )
    }

    /// Whether the user that entered could write if the app let it.
    fn could_write(&self) -> bool {
        let catalog = self.now().and_then(|open| open.catalog.as_ref());
        catalog.is_some_and(|catalog| catalog.could_write)
    }

    /// The way to connect, or to leave.
    fn render_connecting(&self, fit: Fit, cx: &mut Context<Self>) -> Option<ActionButton> {
        let id = self.id()?.clone();
        let state = self.now().map(|open| &open.state);
        let leave = |label: String| match fit.labeled {
            true => action("database-disconnect", Some(IconName::Unplug), label),
            false => icon_action("database-disconnect", IconName::Unplug, label),
        };
        Some(match state {
            Some(State::On) => leave(language::text(cx, "database.disconnect"))
                .on_click(cx.listener(move |this, _, _, cx| this.disconnect(&id, cx))),
            Some(State::Connecting) => leave(language::text(cx, "database.cancel"))
                .on_click(cx.listener(move |this, _, _, cx| this.disconnect(&id, cx))),
            _ => action(
                "database-connect",
                Some(IconName::Plug),
                language::text(cx, "database.connect"),
            )
            .primary()
            .on_click(cx.listener(move |this, _, _, cx| this.connect(&id, None, cx))),
        })
    }

    /// What it says over all the rest.
    fn render_notes(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut notes = Vec::new();
        if let Some(text) = self.said.clone() {
            notes.push(
                self.render_note("database-said", "database-said-ok", text, cx)
                    .into_any_element(),
            );
        }
        if !matches!(self.shown, Shown::Work) {
            return notes;
        }
        let Some(open) = self.now() else {
            return notes;
        };
        if open.state == State::Connecting {
            let text = language::text(cx, "database.connecting");
            notes.push(
                h_flex()
                    .id("database-connecting")
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .gap_2()
                    .text_size(rems(13. / 16.))
                    .text_color(ui::muted())
                    .child(Spinner::new().small())
                    .child(text)
                    .into_any_element(),
            );
        }
        if let State::Failed(problem) | State::Lost(problem) = &open.state {
            let more = self.connection();
            let more = more.and_then(|to| refused_said(problem, to, cx));
            notes.push(problem_card(problem, more, cx).into_any_element());
        }
        if self.could_write() && !open.advised && open.state == State::On {
            let text = language::text(cx, "database.could_write");
            notes.push(
                self.render_note("database-could-write", "database-could-write-ok", text, cx)
                    .into_any_element(),
            );
        }
        if self.now().is_some_and(|open| open.asks.is_some()) {
            notes.push(self.render_ask(fit, window, cx).into_any_element());
        }
        notes
    }

    /// A line that goes once it is read.
    fn render_note(
        &self,
        id: &'static str,
        ok: &'static str,
        text: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let warns = id == "database-could-write";
        let (icon, color) = match warns {
            true => (IconName::TriangleAlert, ui::warning()),
            false => (IconName::Info, ui::muted()),
        };
        h_flex()
            .id(id)
            .debug_selector(move || id.into())
            .role(Role::Status)
            .aria_label(text.clone())
            .w_full()
            .min_w_0()
            .items_start()
            .gap_2()
            .text_size(rems(13. / 16.))
            .text_color(if warns { ui::fg() } else { color })
            .child(Icon::new(icon).small().flex_none().text_color(color))
            .child(div().flex_1().min_w_0().child(text))
            .child(
                icon_action(ok, IconName::X, language::text(cx, "database.note.ok"))
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if ok == "database-said-ok" {
                            this.said = None;
                        } else if let Some(open) = this.now_mut() {
                            open.advised = true;
                        }
                        cx.notify();
                    })),
            )
    }

    fn send_password(&mut self, cx: &mut Context<Self>) {
        let open = self.now().and_then(|open| open.asks.as_ref()?.as_ref());
        let typed = open.map(|field| field.input.read(cx).value().to_string());
        let (Some(typed), Some(id)) = (typed, self.id().cloned()) else {
            return;
        };
        if !typed.is_empty() {
            self.connect(&id, Some(Secret::new(typed)), cx);
        }
    }

    /// The password for this time: it isn't kept.
    fn render_ask(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut known = self.now_mut().and_then(|open| open.asks.take()).flatten();
        let typed = |this: &mut Self, _: String, event: &InputEvent, cx: &mut Context<Self>| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.send_password(cx);
            }
        };
        let label = language::text(cx, "database.form.password");
        let hint = label.clone().into();
        let input = Self::field(&mut known, hint, "", true, typed, window, cx);
        if let Some(open) = self.now_mut() {
            open.asks = Some(known);
        }
        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap_2()
            .child(
                ui::field()
                    .debug_selector(|| "database-field-ask".into())
                    .min_w_0()
                    .w(rems(if fit.tiny { 160. } else { 260. } / 16.))
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .small()
                            .aria_label(label),
                    ),
            )
            .child(
                action(
                    "database-password-go",
                    None,
                    language::text(cx, "database.password.go"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.send_password(cx))),
            )
            .child(
                div()
                    .min_w_0()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(cx, "database.password.once")),
            )
    }

    /// The tables, and what is open.
    fn render_work(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let section = self.section();
        let own = match section {
            Section::Structure => self.render_structure(fit, cx).into_any_element(),
            Section::Data => self.render_data(cx).into_any_element(),
            Section::Diagram => match self.diagram(cx) {
                Some(view) => view.into_any_element(),
                None => {
                    let text = language::text(cx, "database.tree.off");
                    instead("database-diagram-off", IconName::Workflow, text).into_any_element()
                }
            },
            Section::Query(number) => self
                .render_query(number, fit, window, cx)
                .into_any_element(),
        };
        let beside = !fit.narrow;
        let tree = (beside || self.drawer).then(|| self.render_tree(window, cx));
        let right = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .child(self.render_tabs(cx))
            .child(div().flex_1().min_h_0().w_full().child(own));
        let all = div().size_full().relative().flex().flex_row();
        match tree {
            Some(tree) if beside => all
                .child(
                    div()
                        .w(rems(TREE / 16.))
                        .flex_none()
                        .h_full()
                        .border_r_1()
                        .border_color(ui::border())
                        .child(tree),
                )
                .child(right),
            Some(tree) => {
                let width = DRAWER.min(fit.width - IN_SIGHT);
                all.child(right)
                    .child(
                        div()
                            .id("database-drawer-out")
                            .absolute()
                            .inset_0()
                            .bg(ui::backdrop().opacity(0.4))
                            .occlude()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.drawer = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(rems(width / 16.))
                            .bg(ui::popover_bg())
                            .border_r_1()
                            .border_color(ui::border())
                            .shadow_lg()
                            .occlude()
                            .child(tree),
                    )
            }
            None => all.child(right),
        }
    }
}

impl Render for DatabaseView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::shared::diagnostics::render("DatabaseView");
        let view = cx.entity();
        div()
            .debug_selector(|| "database".into())
            .key_context("Database")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let pressed = &event.keystroke;
                let escape = pressed.key == "escape" && !pressed.modifiers.modified();
                if escape && std::mem::take(&mut this.drawer) {
                    window.focus(&this.focus, cx);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .child(container_query(move |size, window, cx| {
                view.update(cx, |this, cx| {
                    this.layout(size.width, window, cx).into_any_element()
                })
            }))
    }
}
