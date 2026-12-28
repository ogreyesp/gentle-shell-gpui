//! The list of connections: each with its engine and how it is, and taking
//! one away.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::render::{Fit, action};
use super::words::{engine_name, place_of};
use super::*;
use crate::shared::button::ActionButton;
use crate::shared::ui::ScrollArea as _;

/// How it is, as a word.
pub(super) fn state_said(open: Option<&Open>, cx: &App) -> (String, Hsla) {
    match open.map(|open| &open.state) {
        None | Some(State::Off) => (language::text(cx, "database.state.off"), ui::muted()),
        Some(State::Connecting) => (language::text(cx, "database.state.connecting"), ui::info()),
        Some(State::On) => (language::text(cx, "database.state.on"), ui::success()),
        Some(State::Failed(_)) => (language::text(cx, "database.state.failed"), ui::danger()),
        Some(State::Lost(_)) => (language::text(cx, "database.state.lost"), ui::danger()),
    }
}

impl DatabaseView {
    /// Take a connection away, with what the app keeps of it: its password,
    /// its queries and their history. The database is as it was.
    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        self.removing = None;
        self.open.remove(id);
        self.kept.work.remove(id);
        self.connections.retain(|one| one.id != id);
        self.changed(cx);
        if let Some(data) = &self.data
            && let Err(err) = store::remove_connection(data, id)
        {
            self.said = Some(said(cx, "database.not_saved", &[("why", &err.to_string())]));
        }
        let (forget, id) = (self.doors.forget.clone(), id.to_string());
        let forgotten = cx.background_executor().spawn(async move { forget(&id) });
        cx.spawn(async move |this, cx| {
            if let Err(problem) = forgotten.await {
                let _ = this.update(cx, |this, cx| {
                    this.said = Some(words::said_whole(&problem, cx));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn render_connections(
        &mut self,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let none = self.connections.is_empty().then(|| {
            v_flex()
                .id("database-empty")
                .debug_selector(|| "database-empty".into())
                .items_center()
                .py_8()
                .gap_3()
                .text_center()
                .child(Icon::new(IconName::Database).text_color(ui::faint()))
                .child(
                    div()
                        .text_sm()
                        .text_color(ui::muted())
                        .child(language::text(cx, "database.empty")),
                )
        });
        let rows: Vec<AnyElement> = self
            .connections
            .iter()
            .enumerate()
            .map(|(at, one)| self.render_connection(at, one, fit, cx))
            .collect();
        let list = (!rows.is_empty()).then(|| {
            ui::card()
                .id("database-connections")
                .role(Role::Group)
                .aria_label(language::text(cx, "database.connections"))
                .overflow_hidden()
                .children(rows)
        });
        div().size_full().scroll_y().child(
            v_flex()
                .w_full()
                .max_w(rems(820. / 16.))
                .mx_auto()
                .p(rems(if fit.narrow { 12. } else { 20. } / 16.))
                .gap_3()
                .children(none)
                .children(list),
        )
    }

    fn render_connection(
        &self,
        at: usize,
        one: &Connection,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = one.id.clone();
        let named = |what: &str| SharedString::from(format!("database-{what}-{}", one.id));
        let open = self.open.get(&one.id);
        let (state, color) = state_said(open, cx);
        let engine = one.engine.map(engine_name).unwrap_or_default();
        let place = place_of(one, cx);
        let label = heard([
            one.name.clone(),
            engine.into(),
            place.clone(),
            state.to_lowercase(),
        ]);
        let row = named("connection");
        let selector = row.clone();
        let go = id.clone();
        let about = h_flex()
            .id(row)
            .debug_selector(move || selector.to_string())
            .role(Role::Button)
            .aria_label(label)
            .flex_1()
            .min_w(rems(if fit.narrow { 180. } else { 260. } / 16.))
            .gap_3()
            .px_2()
            .py_1()
            .rounded_lg()
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .hover(|d| d.bg(ui::surface_hover()))
            .child(Icon::new(IconName::Database).text_color(ui::muted()))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(line(one.name.clone()).font_weight(FontWeight::SEMIBOLD))
                            .child(ui::chip(state, color).flex_none()),
                    )
                    .child(
                        line(format!("{engine} · {place}"))
                            .text_xs()
                            .text_color(ui::muted()),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.show_connection(&go, cx)));
        let about = ui::tab_stop(about).test_support();
        let row = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap_2()
            .px_2()
            .py_2()
            .when(at > 0, |d| d.border_t_1().border_color(ui::border()))
            .child(about);
        if self.removing.as_ref() == Some(&one.id) {
            return self.render_removing(row, one, cx).into_any_element();
        }
        let on = open.is_some_and(|open| matches!(open.state, State::On | State::Connecting));
        let button = |what: &str, icon: IconName, label: String| {
            let id = named(what);
            let selector = id.clone();
            ui::tab_stop(
                ActionButton::new(id)
                    .small()
                    .ghost()
                    .icon(Icon::new(icon))
                    .tooltip(label)
                    .debug_selector(move || selector.to_string()),
            )
        };
        let (links, edits, goes) = (id.clone(), id.clone(), id);
        let connect = named("connect");
        let selector = connect.clone();
        let connect = (!on).then(|| {
            ui::tab_stop(
                ActionButton::new(connect)
                    .small()
                    .label(language::text(cx, "database.connect"))
                    .debug_selector(move || selector.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_connection(&links, cx);
                        this.connect(&links, None, cx);
                    })),
            )
        });
        let edit = said(cx, "database.edit", &[("name", &one.name)]);
        let remove = said(cx, "database.remove", &[("name", &one.name)]);
        row.child(
            h_flex()
                .flex_none()
                .gap_1()
                .children(connect)
                .child(button("edit", IconName::Pencil, edit).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.edit_connection(&edits, window, cx)
                    }),
                ))
                .child(
                    button("remove", IconName::Trash, remove).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.removing = Some(goes.clone());
                            cx.notify();
                        },
                    )),
                ),
        )
        .into_any_element()
    }

    /// Whether to take it away, in its own row.
    fn render_removing(
        &self,
        row: Div,
        one: &Connection,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = one.id.clone();
        let asks = said(cx, "database.remove.asks", &[("name", &one.name)]);
        row.child(
            h_flex()
                .id("database-removing")
                .role(Role::Alert)
                .aria_label(asks.clone())
                .w_full()
                .min_w_0()
                .flex_wrap()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(ui::well())
                .text_size(rems(13. / 16.))
                .child(div().flex_1().min_w(rems(180. / 16.)).child(asks))
                .child(
                    action(
                        "database-remove-no",
                        None,
                        language::text(cx, "database.cancel"),
                    )
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.removing = None;
                        cx.notify();
                    })),
                )
                .child(
                    action(
                        "database-remove-yes",
                        None,
                        language::text(cx, "database.remove.yes"),
                    )
                    .danger()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        this.remove(&id, cx);
                    })),
                ),
        )
    }
}
