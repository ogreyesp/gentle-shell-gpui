//! The screen drawn: header, what the context takes, the list with its
//! switches, and the footer of the changes. It lays itself out by the width
//! it gets, never by the window's.

use gentle_core::project_inventory::{Fixed, Item, Kind, Origin, Part, PartKind, State};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, spinner::Spinner, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;

use super::list::{self, tokens};
use super::reasons;
use super::*;
use crate::shared::button::ActionButton;

/// Under this width (px at 100 %) only the name, "Always" and the switch stay.
const NARROW: f32 = 680.;
/// Under this one the name needs the room of "Where it comes from".
const NO_ORIGIN: f32 = 800.;
/// Under this one a choice of two is a menu.
const TINY: f32 = 300.;

/// The hover group of a row.
const ROW: &str = "project-row";

/// The columns' widths, px at 100 %; the name has the rest.
const KIND: f32 = 92.;
const ORIGIN: f32 = 148.;
const ALWAYS: f32 = 76.;
const ALWAYS_NARROW: f32 = 64.;
const ON_USE: f32 = 84.;
const USES: f32 = 60.;
const SWITCH: f32 = 44.;

/// What the width leaves room for.
#[derive(Clone, Copy)]
pub(super) struct Fit {
    /// A pane at its smallest, at a big interface size.
    pub tiny: bool,
    narrow: bool,
    origin: bool,
}

impl Fit {
    /// For `width`, px at 100 %.
    fn of(width: f32) -> Self {
        Self {
            tiny: width < TINY,
            narrow: width < NARROW,
            origin: width >= NO_ORIGIN,
        }
    }

    /// The width of "Always".
    fn always(self) -> f32 {
        if self.narrow { ALWAYS_NARROW } else { ALWAYS }
    }
}

/// The key of a kind, in the list and its accessible names.
pub(super) fn kind_key(kind: Kind) -> &'static str {
    match kind {
        Kind::Skill => "project.kind.skill",
        Kind::Mcp => "project.kind.mcp",
        Kind::Package => "project.kind.package",
        Kind::Instructions => "project.kind.instructions",
    }
}

fn filter_key(filter: Filter) -> &'static str {
    match filter {
        Filter::All => "project.filter.all",
        Filter::Of(Kind::Skill) => "project.filter.skills",
        Filter::Of(Kind::Mcp) => "project.filter.mcp",
        Filter::Of(Kind::Package) => "project.filter.packages",
        Filter::Of(Kind::Instructions) => "project.kind.instructions",
        Filter::Hooks => "project.filter.hooks",
        Filter::Twins => "project.filter.twins",
    }
}

/// What its row says: Gentle Shell brings instructions and a package, both by
/// that name.
pub(super) fn named(item: &Item, cx: &App) -> String {
    match (item.kind, &item.origin) {
        (Kind::Instructions, Origin::GentleShell) => {
            language::text(cx, "project.part.gentle_shell")
        }
        _ => item.name.clone(),
    }
}

fn part_look(kind: PartKind) -> (&'static str, Hsla) {
    match kind {
        PartKind::Conversation => ("project.part.conversation", ui::purple()),
        // Not `info`: in some themes it is the accent, as the skills.
        PartKind::Tools => ("project.part.tools", ui::fg().opacity(0.72)),
        PartKind::GentleShell => ("project.part.gentle_shell", ui::faint()),
        PartKind::Skills => ("project.part.skills", ui::accent()),
        PartKind::Instructions => ("project.part.instructions", ui::champagne()),
    }
}

/// The bar's order, whatever order the parts were read in.
const PARTS: [PartKind; 5] = [
    PartKind::Conversation,
    PartKind::Tools,
    PartKind::GentleShell,
    PartKind::Skills,
    PartKind::Instructions,
];

pub(super) fn origin(item: &Item, cx: &App) -> String {
    let key = match (&item.origin, item.kind) {
        (Origin::Package(name), _) => return name.clone(),
        (Origin::Project, _) => "project.origin.project",
        (Origin::App, _) => "project.origin.app",
        (Origin::GentleShell, _) => "project.origin.gentle_shell",
        (Origin::User, Kind::Package) => "project.origin.user.package",
        (Origin::User, _) => "project.origin.user",
    };
    language::text(cx, key)
}

/// The state of a row, as a word; none for one that is just on.
pub(super) fn state(item: &Item, cx: &App) -> Option<(String, Hsla)> {
    let (key, color) = match (&item.state, item.kind) {
        (State::Off, Kind::Skill) => ("project.state.off.skill", ui::muted()),
        (State::Off, _) => ("project.state.off", ui::muted()),
        (State::Connected, _) => ("project.state.connected", ui::success()),
        (State::Shadowed(_), _) => ("project.state.shadowed", ui::warning()),
        (State::Failed(_), _) => ("project.state.failed", ui::danger()),
        (State::On, Kind::Mcp) => ("project.state.on", ui::muted()),
        (State::On, _) => return None,
    };
    Some((language::text(cx, key), color))
}

/// The chips of a row: a word each.
fn states(item: &Item, cx: &App) -> Vec<(String, Hsla)> {
    let twin = || (language::text(cx, "project.state.repeated"), ui::warning());
    let twin = item.twin.is_some().then(twin);
    twin.into_iter().chain(state(item, cx)).collect()
}

/// Why a row has no switch.
pub(super) fn fixed_key(fixed: Fixed) -> &'static str {
    match fixed {
        Fixed::BuiltIn => "project.fixed.built_in",
        Fixed::Kind => "project.fixed.kind",
        Fixed::Untrusted => "project.fixed.untrusted",
    }
}

/// Why a row isn't doing what its switch says.
pub(super) fn why(item: &Item, cx: &App) -> Option<String> {
    match &item.state {
        State::Failed(why) => Some(reasons::problem(why, cx)),
        State::Shadowed(by) => {
            Some(language::text(cx, "project.state.shadowed.why").replace("{path}", &short(by)))
        }
        _ => None,
    }
}

/// A path as it is shown, from `~`.
pub(super) fn short(path: &Path) -> String {
    let (folder, name) = ui::split_path(path);
    format!("{folder}{name}")
}

/// [`short`], and a long one with only its two ends.
pub fn brief(path: &Path) -> String {
    const LONG: usize = 60;
    let whole = short(path);
    let steps: Vec<&str> = whole.split('/').collect();
    if whole.chars().count() <= LONG || steps.len() < 6 {
        return whole;
    }
    let ends = [&steps[..3], &["\u{2026}"], &steps[steps.len() - 2..]];
    ends.concat().join("/")
}

/// `text` with `{tokens}` in the code font, as the pieces of a row that wraps.
fn figure(text: &str, value: String, color: Hsla) -> Vec<AnyElement> {
    let (before, after) = text.split_once("{tokens}").unwrap_or((text, ""));
    let said = |text: &str| {
        let text = text.trim();
        (!text.is_empty()).then(|| div().child(text.to_string()).into_any_element())
    };
    let value = div()
        .font_family(ui::mono())
        .text_size(ui::code_rems(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(value)
        .into_any_element();
    [said(before), Some(value), said(after)]
        .into_iter()
        .flatten()
        .collect()
}

fn cell(width: f32) -> Div {
    div().w(rems(width / 16.)).flex_none()
}

/// A column of figures, in the code font.
fn number(width: f32) -> Div {
    cell(width)
        .font_family(ui::mono())
        .text_size(ui::code_rems(12.))
        .text_right()
        .whitespace_nowrap()
}

impl ProjectView {
    pub(super) fn tokens(&self, n: usize, cx: &App) -> String {
        tokens(n, &language::text(cx, "project.decimal"))
    }

    fn layout(
        &mut self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let width = f32::from(width) / f32::from(window.rem_size()) * 16.;
        let fit = Fit::of(width);
        let beside = details::beside(width).filter(|_| self.details.is_some());
        let over = self.details.is_some() && beside.is_none();
        let body = if self.gone {
            self.render_gone(cx).into_any_element()
        } else if self.read.is_none() {
            h_flex()
                .debug_selector(|| "project-loading".into())
                .flex_1()
                .justify_center()
                .gap_2()
                .text_sm()
                .text_color(ui::muted())
                .child(Spinner::new().small())
                .child(language::text(cx, "project.loading"))
                .into_any_element()
        } else {
            // Over the list, the list isn't drawn: it keeps what it had.
            let list = (!over).then(|| {
                let fit = Fit::of(width - beside.unwrap_or(0.));
                self.render_body(fit, window, cx)
            });
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h_0()
                .children(list)
                .children(self.render_details(beside, window, cx))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .text_color(ui::fg())
            .child(self.render_header(fit, cx))
            .child(body)
            .when(self.unsaved() && !self.gone, |d| {
                d.child(self.render_footer(fit, cx))
            })
    }

    /// The button pressed goes away with what it did: the keyboard stays on
    /// the screen, where the app's shortcuts still work.
    fn keep_keyboard(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    fn render_header(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let subjects = [Subject::Project, Subject::Conversation];
        let labels = [
            language::text(cx, "project.subject.project"),
            language::text(cx, "project.subject.conversation"),
        ];
        let now = subjects.iter().position(|one| *one == self.subject);
        let subject = choice(
            "project-subject",
            language::text(cx, "project.subject"),
            labels,
            now,
            fit.tiny,
            move |this, ix, cx| this.about(subjects[ix], cx),
            cx,
        );
        let (go, label, icon, event) = match self.place {
            Place::Pane => (
                "project-to-window",
                "project.open_window",
                IconName::PictureInPicture2,
                ProjectEvent::ToWindow,
            ),
            Place::Window => (
                "project-to-pane",
                "project.back_to_pane",
                IconName::Columns2,
                ProjectEvent::ToPane,
            ),
        };
        ui::screen_header()
            .debug_selector(|| "project-header".into())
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
                            .child(self.name()),
                    )
                    .child(
                        div()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(12.))
                            .text_color(ui::muted())
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis_start()
                            .child(short(&self.folder)),
                    ),
            )
            .child(subject)
            .child(ui::tab_stop(
                ActionButton::new("project-refresh")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::RefreshCw))
                    .tooltip(language::text(cx, "project.refresh"))
                    .loading(self.reading && self.read.is_some())
                    .disabled(self.waits())
                    .debug_selector(|| "project-refresh".into())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            ))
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

    fn render_gone(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        v_flex()
            .debug_selector(|| "project-gone".into())
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_3()
            .p_4()
            .text_center()
            .text_sm()
            .text_color(ui::muted())
            .child(Icon::new(IconName::CircleAlert).text_color(ui::danger()))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui::fg())
                    .child(language::text(cx, "project.gone.title")),
            )
            .child(language::text(cx, "project.gone.note"))
            .child(ui::tab_stop(
                ActionButton::new("project-retry")
                    .small()
                    .loading(self.reading)
                    .label(language::text(cx, "project.gone.retry"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.keep_keyboard(window, cx);
                        this.refresh(cx)
                    })),
            ))
    }

    fn render_body(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let note = {
            let measured = self.read.as_ref().is_some_and(|read| read.measured);
            let guessed = (!measured).then(|| language::text(cx, "project.note.guessed"));
            let note = language::text(cx, "project.note");
            [Some(note), guessed]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let hooks = self.filter == Filter::Hooks;
        let rows = match hooks {
            true => self.render_moments(fit, window, cx),
            false => self.render_list(fit, window, cx).into_any_element(),
        };
        let read = hooks.then(|| {
            let note = language::text(cx, "project.hooks.note");
            details::said("project-hooks-note", note)
        });
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .child(
                v_flex()
                    .id("project-scroll")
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
                            .child(self.render_context(cx))
                            .child(self.render_filters(fit, window, cx))
                            .child(rows)
                            .children(read)
                            .child(div().text_xs().text_color(ui::muted()).child(note)),
                    ),
            )
            .vertical_scrollbar(&self.scroll)
    }

    /// What the context takes: the figure, its parts and their names.
    fn render_context(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut card = ui::card()
            .id("project-context")
            .debug_selector(|| "project-context".into())
            .role(Role::Group)
            .px_4()
            .py_3()
            .gap_2p5();
        let (Some(read), Some(shown)) = (&self.read, &self.shown) else {
            return card.into_any_element();
        };
        let said = |key: &'static str, cx: &App| {
            let text = language::text(cx, key);
            let said = div().text_sm().text_color(ui::muted()).child(text.clone());
            (SharedString::from(text), said)
        };
        let (sum, sentence, parts, window) = match self.subject {
            Subject::Project => (
                list::total(&shown.parts),
                language::text(cx, "project.total"),
                shown.parts.clone(),
                None,
            ),
            Subject::Conversation => {
                let Some(open) = self.conversation() else {
                    let (label, none) = said("project.context.none", cx);
                    return card.aria_label(label).child(none).into_any_element();
                };
                card = card.child(self.render_conversations(open, cx));
                let Some((used, window)) = open.context else {
                    let (label, unknown) = said("project.context.unknown", cx);
                    return card.aria_label(label).child(unknown).into_any_element();
                };
                let told = self.context.as_ref().and_then(|read| read.context.clone());
                let context = told.unwrap_or(Usage {
                    used,
                    window,
                    parts: Vec::new(),
                });
                let context = list::adjusted(&context, read, shown);
                let percent = (context.used * 100 + context.window / 2) / context.window.max(1);
                let sentence = language::text(cx, "project.context.used")
                    .replace("{window}", &self.tokens(context.window, cx))
                    .replace("{percent}", &percent.to_string());
                (context.used, sentence, context.parts, Some(context.window))
            }
        };
        let parts: Vec<Part> = PARTS
            .iter()
            .filter_map(|kind| parts.iter().find(|part| part.kind == *kind))
            .filter(|part| part.tokens > 0)
            .copied()
            .collect();
        let names: Vec<(String, String, Hsla)> = parts
            .iter()
            .map(|part| {
                let (key, color) = part_look(part.kind);
                (language::text(cx, key), self.tokens(part.tokens, cx), color)
            })
            .collect();
        let shares = names
            .iter()
            .map(|(name, tokens, _)| format!("{name} {tokens}"))
            .collect::<Vec<_>>()
            .join(", ");
        // Of the whole window in a conversation, else of what is taken.
        let whole = window.unwrap_or(0).max(list::total(&parts)).max(1);
        let last = parts.len().saturating_sub(1);
        let to_its_end = window.is_none();
        let bar =
            h_flex()
                .id("project-bar")
                .role(Role::Image)
                .aria_label(format!(
                    "{}: {shares}",
                    language::text(cx, "project.context.bar")
                ))
                .w_full()
                .h(rems(12. / 16.))
                .rounded_full()
                .bg(ui::well())
                .gap(px(1.))
                .children(parts.iter().zip(&names).enumerate().map(
                    |(ix, (part, (_, _, color)))| {
                        div()
                            .h_full()
                            .w(relative(part.tokens as f32 / whole as f32))
                            .min_w(px(2.))
                            .bg(*color)
                            .when(ix == 0, |d| d.rounded_l_full())
                            .when(ix == last && to_its_end, |d| d.rounded_r_full())
                    },
                ));
        let legend = h_flex()
            .flex_wrap()
            .gap_x_4()
            .gap_y_1()
            .children(names.into_iter().map(|(name, tokens, color)| {
                h_flex()
                    .gap_1p5()
                    .text_xs()
                    .child(
                        div()
                            .size(rems(8. / 16.))
                            .flex_none()
                            .rounded_full()
                            .bg(color),
                    )
                    .child(div().text_color(ui::muted()).child(name))
                    .child(
                        div()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(12.))
                            .child(tokens),
                    )
            }));
        let moved = list::total(&shown.parts) as i64 - list::total(&read.parts) as i64;
        let no_parts = (window.is_some() && parts.is_empty())
            .then(|| said("project.context.no_parts", cx).1.text_xs());
        let sum = self.tokens(sum, cx);
        card.aria_label(format!("{sum} {sentence}"))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap_x_2p5()
                    .gap_y_1()
                    .child(
                        div()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(sum),
                    )
                    .child(
                        div()
                            .debug_selector(|| "project-context-said".into())
                            .min_w_0()
                            .text_size(rems(13. / 16.))
                            .child(sentence),
                    )
                    .when(moved != 0, |d| {
                        let sign = if moved < 0 { "\u{2212}" } else { "+" };
                        let by = self.tokens(moved.unsigned_abs() as usize, cx);
                        d.child(
                            div()
                                .font_family(ui::mono())
                                .text_size(ui::code_rems(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if moved < 0 {
                                    ui::accent()
                                } else {
                                    ui::warning()
                                })
                                .child(format!("{sign}{by}")),
                        )
                    }),
            )
            .child(bar)
            .children(no_parts)
            .when(!parts.is_empty(), |d| d.child(legend))
            .into_any_element()
    }

    /// The conversation shown, and the others to choose from.
    fn render_conversations(&self, open: &Conversation, cx: &mut Context<Self>) -> AnyElement {
        if self.conversations.len() < 2 {
            return div()
                .debug_selector(|| "project-conversation-only".into())
                .text_xs()
                .text_color(ui::muted())
                .truncate()
                .child(open.title.clone())
                .into_any_element();
        }
        let (now, view) = (open.id, cx.weak_entity());
        let others: Vec<_> = self
            .conversations
            .iter()
            .map(|one| (one.id, one.title.clone()))
            .collect();
        let choose = ui::tab_stop(
            ActionButton::new("project-conversation")
                .small()
                .label(open.title.clone())
                .tooltip(language::text(cx, "project.context.pick"))
                .dropdown_caret(true)
                .debug_selector(|| "project-conversation".into())
                .max_w_full()
                .min_w_0()
                .flex_shrink_1(),
        );
        h_flex()
            .min_w_0()
            .child(choose.dropdown_menu(move |menu, _, _| {
                others.iter().fold(menu, |menu, (id, title)| {
                    let (id, view) = (*id, view.clone());
                    menu.item(
                        PopupMenuItem::new(title.clone())
                            .checked(id == now)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| this.pick(id, cx));
                            }),
                    )
                })
            }))
            .into_any_element()
    }

    fn render_filters(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let search = self.search_field(window, cx);
        let items = self.read.as_ref().map(|read| read.items.as_slice());
        let items = items.unwrap_or_default();
        let filters = Filter::ALL.map(|filter| {
            let on = self.filter == filter;
            let count = match filter {
                Filter::Hooks => self.moments_count(),
                filter => Some(filter.count(items)),
            };
            let count = count.map_or_else(|| "\u{2026}".into(), |count| count.to_string());
            let label = format!("{} {count}", language::text(cx, filter_key(filter)));
            ui::tab_stop(
                ActionButton::new(filter_key(filter))
                    .small()
                    .selected(on)
                    .muted(!on)
                    .label(label)
                    .debug_selector(move || filter_key(filter).into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = filter;
                        cx.notify();
                    })),
            )
        });
        h_flex()
            .w_full()
            .gap_2()
            .when(fit.narrow, |d| d.flex_wrap())
            .child(
                h_flex()
                    .id("project-filters")
                    .role(Role::Group)
                    .aria_label(language::text(cx, "project.filter"))
                    .min_w_0()
                    .map(|d| if fit.narrow { d.w_full() } else { d.flex_1() })
                    .flex_wrap()
                    .gap_1()
                    .children(filters),
            )
            .child(
                ui::field()
                    .debug_selector(|| "project-search".into())
                    .map(|d| {
                        if fit.narrow {
                            d.w_full()
                        } else {
                            d.w(rems(190. / 16.)).flex_none()
                        }
                    })
                    .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
                    .child(
                        Input::new(&search)
                            .appearance(false)
                            .cleanable(true)
                            .small(),
                    ),
            )
    }

    /// The rows the filter and the search leave.
    pub(super) fn rows_shown(&self) -> Vec<&Item> {
        let (Some(read), Some(shown)) = (&self.read, &self.shown) else {
            return Vec::new();
        };
        list::rows(read, shown, self.filter, &self.query)
    }

    /// The keys of the rows shown.
    pub(super) fn keys_shown(&self, cx: &App) -> Vec<String> {
        if self.filter == Filter::Hooks {
            return self.moment_keys(cx);
        }
        let rows = self.rows_shown().into_iter();
        rows.map(|item| item.id.clone()).collect()
    }

    /// What is said when the filter and the search leave nothing.
    pub(super) fn render_empty(&self, cx: &App) -> AnyElement {
        let query = self.query.trim();
        let (icon, text) = if query.is_empty() {
            (IconName::Inbox, language::text(cx, "project.empty.filter"))
        } else {
            let text = language::text(cx, "project.empty.search").replace("{query}", query);
            (IconName::Search, text)
        };
        v_flex()
            .debug_selector(|| "project-empty".into())
            .items_center()
            .py_8()
            .gap_2()
            .text_sm()
            .text_color(ui::muted())
            .child(Icon::new(icon).text_color(ui::faint()))
            .child(text)
            .into_any_element()
    }

    fn render_list(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows: Vec<Item> = self.rows_shown().into_iter().cloned().collect();
        if rows.is_empty() {
            return self.render_empty(cx);
        }
        let keys: Vec<String> = rows.iter().map(|item| item.id.clone()).collect();
        self.follow_keyboard(&keys, window, cx);
        let head = self.render_columns(fit, cx);
        ui::card()
            .id("project-list")
            .debug_selector(|| "project-list".into())
            .role(Role::List)
            .aria_label(language::text(cx, "project.list"))
            .map(|d| if fit.tiny { d.px_2() } else { d.px_4() })
            .py_1p5()
            .child(head)
            .children(rows.iter().map(|item| self.render_row(item, fit, cx)))
            .into_any_element()
    }

    /// Bring the row the keyboard came to in sight, once each time. `keys` are
    /// those of the rows drawn.
    pub(super) fn follow_keyboard(&mut self, keys: &[String], window: &Window, cx: &App) {
        for key in keys {
            if !self.rows.contains_key(key) {
                self.rows.insert(key.clone(), cx.focus_handle());
                let name = cx.focus_handle().tab_stop(true);
                self.names.insert(key.clone(), name);
            }
        }
        let at = keys.iter().find(|key| {
            let focus = self.rows.get(*key);
            focus.is_some_and(|focus| focus.contains_focused(window, cx))
        });
        let at = at.filter(|_| window.last_input_was_keyboard()).cloned();
        if self.followed != at {
            self.followed = at.clone();
            self.bring = at;
        }
    }

    fn render_columns(&self, fit: Fit, cx: &App) -> impl IntoElement + use<> {
        let head = |id: &'static str, width: f32, key: &'static str, tip: Option<&'static str>| {
            let text = language::text(cx, key);
            cell(width)
                .id(id)
                .debug_selector(move || id.into())
                .when_some(tip.map(|tip| language::text(cx, tip)), |d, tip| {
                    d.tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
                })
                .child(text)
        };
        h_flex()
            .map(|d| if fit.narrow { d.gap_2() } else { d.gap_3() })
            .min_h(rems(34. / 16.))
            .text_xs()
            .text_color(ui::muted())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(language::text(cx, "project.column.name")),
            )
            .when(!fit.narrow, |d| {
                d.child(head(
                    "project-column-kind",
                    KIND,
                    "project.column.kind",
                    None,
                ))
            })
            .when(fit.origin, |d| {
                d.child(head(
                    "project-column-origin",
                    ORIGIN,
                    "project.column.origin",
                    None,
                ))
            })
            .child(
                h_flex()
                    .id("project-column-always")
                    .w(rems(fit.always() / 16.))
                    .flex_none()
                    .justify_end()
                    .gap_1()
                    .child(language::text(cx, "project.column.always"))
                    .child(Icon::new(IconName::ArrowDown).xsmall())
                    .tooltip({
                        let tip = language::text(cx, "project.column.always.tip");
                        move |window, cx| ui::tooltip(tip.clone()).build(window, cx)
                    }),
            )
            .when(!fit.narrow, |d| {
                let on_use = Some("project.column.on_use.tip");
                let uses = Some("project.column.uses.tip");
                d.child(
                    head(
                        "project-column-on-use",
                        ON_USE,
                        "project.column.on_use",
                        on_use,
                    )
                    .text_right(),
                )
                .child(head("project-column-uses", USES, "project.column.uses", uses).text_right())
            })
            .child(cell(SWITCH))
    }

    /// What scrolls to the row of `key` as it is laid out, once, when the
    /// keyboard came to it. For a row that is `relative()`.
    pub(super) fn bring_in_sight(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        self.bring.take_if(|bring| bring == key)?;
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

    fn render_row(&mut self, item: &Item, fit: Fit, cx: &mut Context<Self>) -> AnyElement {
        let on = self.switch_on(&item.id);
        let taken = matches!(item.state, State::Off | State::Shadowed(_));
        // What it would take, struck through, while it takes nothing.
        let dash = || "\u{2013}".to_string();
        let measured = self.read.as_ref().is_some_and(|read| read.measured);
        let always = match list::is_known(item, measured) {
            true => self.tokens(if taken { item.would_take } else { item.always }, cx),
            false => dash(),
        };
        let on_use = item
            .on_use
            .map_or_else(dash, |n| format!("+{}", self.tokens(n, cx)));
        let counted = matches!(item.kind, Kind::Skill | Kind::Mcp);
        let uses = match &self.uses {
            _ if !counted => dash(),
            None => "\u{2026}".into(),
            Some(uses) => uses.get(&item.id).map_or(0, |uses| uses.times).to_string(),
        };
        let states = states(item, cx);
        let why = why(item, cx);
        let kind = language::text(cx, kind_key(item.kind));
        let said: Vec<String> = [named(item, cx), kind.clone()]
            .into_iter()
            .chain(states.iter().map(|(word, _)| word.clone()))
            .chain([format!(
                "{} {always}",
                language::text(cx, "project.column.always")
            )])
            .chain(item.fixed.map(|_| language::text(cx, "project.fixed")))
            .chain(why.clone())
            .collect();
        let faint = |d: Div| {
            d.when(taken, |d| d.text_color(ui::faint()).line_through())
                .when(!taken, |d| d.text_color(ui::muted()))
        };
        let row = SharedString::from(format!("project-row-{}", item.id));
        let tip = if details::is_made(item) {
            Some(details::made(item, cx))
        } else {
            item.path.as_deref().map(short)
        };
        let bring = self.bring_in_sight(&item.id, cx);
        h_flex()
            .id(row.clone())
            .debug_selector(move || row.to_string())
            .role(Role::ListItem)
            .aria_label(said.join(", "))
            .when_some(self.rows.get(&item.id), |d, focus| d.track_focus(focus))
            .group(ROW)
            .when(self.shows_details(&item.id), |d| d.bg(ui::raised()))
            .relative()
            .map(|d| if fit.narrow { d.gap_2() } else { d.gap_3() })
            .min_h(rems(38. / 16.))
            .py_1()
            .border_t_1()
            .border_color(ui::border())
            .when_some(tip, |d, tip| {
                d.tooltip(move |window, cx| ui::tooltip(tip.clone()).build(window, cx))
            })
            .children(bring)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_1p5()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .max_w_full()
                                    .gap_0p5()
                                    .child(self.render_name(
                                        &item.id,
                                        &item.id,
                                        named(item, cx),
                                        taken,
                                        cx,
                                    ))
                                    .children(self.render_copy(item, cx)),
                            )
                            .when(fit.narrow, |d| d.flex_wrap().gap_y_1())
                            .children(
                                states
                                    .into_iter()
                                    .map(|(word, color)| ui::chip(word, color).flex_none()),
                            ),
                    )
                    .children(why.map(|why| {
                        div()
                            .text_xs()
                            .text_color(ui::muted())
                            .line_clamp(2)
                            .child(why)
                    })),
            )
            .when(!fit.narrow, |d| {
                d.child(cell(KIND).text_xs().text_color(ui::muted()).child(kind))
            })
            .when(fit.origin, |d| {
                d.child(
                    cell(ORIGIN)
                        .id(SharedString::from(format!("project-origin-{}", item.id)))
                        .text_xs()
                        .text_color(ui::muted())
                        .truncate()
                        .when_some(details::listed(item, cx), |d, listed| {
                            d.tooltip(move |window, cx| {
                                ui::tooltip(listed.clone()).build(window, cx)
                            })
                        })
                        .child(origin(item, cx)),
                )
            })
            .child(faint(number(fit.always())).child(always))
            .when(!fit.narrow, |d| {
                d.child(number(ON_USE).text_color(ui::muted()).child(on_use))
                    .child(number(USES).text_color(ui::muted()).child(uses))
            })
            .child(
                h_flex()
                    .w(rems(SWITCH / 16.))
                    .flex_none()
                    .justify_end()
                    .child(self.render_switch(
                        item,
                        on,
                        format!("project-switch-{}", item.id).into(),
                        format!("project-fixed-{}", item.id).into(),
                        cx,
                    )),
            )
            .test_support()
            .into_any_element()
    }

    /// The name of the item `of` in the row of `key`, which opens its panel.
    pub(super) fn render_name(
        &self,
        key: &str,
        of: &str,
        name: String,
        taken: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = SharedString::from(format!("project-name-{key}"));
        let (selector, open) = (id.clone(), self.shows_details(of));
        let (key, of) = (key.to_string(), of.to_string());
        ui::tab_stop(
            div()
                .id(id)
                .debug_selector(move || selector.to_string())
                .role(Role::Button)
                .aria_label(name.clone())
                .aria_expanded(open)
                .when_some(self.names.get(&key), |d, focus| d.track_focus(focus))
                .min_w_0()
                .truncate()
                .rounded_md()
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .text_size(rems(13. / 16.))
                .font_weight(FontWeight::MEDIUM)
                .when(taken, |d| d.text_color(ui::faint()).line_through())
                .hover(|d| d.text_color(ui::accent())),
        )
        .on_click(
            cx.listener(move |this, _, window, cx| this.open_details_from(&of, &key, window, cx)),
        )
        .child(name)
        .test_support()
    }

    /// Copies the path of a row that has one, while it is pointed at or has
    /// the keyboard. It keeps its room, so nothing moves.
    fn render_copy(&self, item: &Item, cx: &App) -> Option<impl IntoElement + use<>> {
        let path = item.path.clone()?;
        let id = SharedString::from(format!("project-copy-{}", item.id));
        let selector = id.clone();
        let label = language::text(cx, "project.copy_path.named");
        let shown = self.followed.as_ref() == Some(&item.id);
        Some(
            div()
                .flex_none()
                .when(!shown, |d| {
                    d.opacity(0.).group_hover(ROW, |d| d.opacity(1.))
                })
                .child(ui::tab_stop(
                    ActionButton::new(id)
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(IconName::Copy))
                        .tooltip(label.replace("{name}", &named(item, cx)))
                        .debug_selector(move || selector.to_string())
                        .on_click(move |_, window, cx| Self::copy_path(&path, window, cx)),
                )),
        )
    }

    /// Its switch, called `id`, or `fixed` where it has none, with why.
    pub(super) fn render_switch(
        &self,
        item: &Item,
        on: bool,
        id: SharedString,
        fixed_id: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(fixed) = item.fixed {
            let why = language::text(cx, fixed_key(fixed));
            let selector = fixed_id.clone();
            return div()
                .id(fixed_id)
                .debug_selector(move || selector.to_string())
                .text_xs()
                .text_color(ui::faint())
                .tooltip(move |window, cx| ui::tooltip(why.clone()).build(window, cx))
                .child(language::text(cx, "project.fixed"))
                .into_any_element();
        }
        let (selector, item_id) = (id.clone(), item.id.clone());
        div()
            .debug_selector(move || selector.to_string())
            .child(
                Switch::new(id)
                    .checked(on)
                    .color(ui::accent())
                    .accessibility_label(item.name.clone())
                    .disabled(self.waits())
                    .on_click(
                        cx.listener(move |this, on: &bool, _, cx| this.switch(&item_id, *on, cx)),
                    ),
            )
            .into_any_element()
    }

    fn render_footer(&self, fit: Fit, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let foot = v_flex()
            .id("project-footer")
            .debug_selector(|| "project-footer".into())
            .role(Role::Status)
            .flex_none()
            .px_4()
            .py_3()
            .gap_2()
            .border_t_1()
            .border_color(ui::border())
            .bg(ui::popover_bg())
            .rounded_b_xl()
            .text_xs();
        match &self.step {
            Step::Trust(there) => self.render_question(foot, there, cx),
            Step::Changes | Step::Applying => self.render_changes(foot, fit, cx),
        }
    }

    fn render_changes(
        &self,
        foot: Stateful<Div>,
        fit: Fit,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let busy = self.waits();
        let one = self.changes.len() == 1;
        let changes = if one {
            language::text(cx, "project.changes.one")
        } else {
            let many = language::text(cx, "project.changes.many");
            many.replace("{n}", &self.changes.len().to_string())
        };
        let total = |inventory: &Option<Inventory>| {
            inventory.as_ref().map_or(0, |of| list::total(&of.parts)) as i64
        };
        let freed = total(&self.read) - total(&self.shown);
        let effect = language::text(
            cx,
            match (freed >= 0, one) {
                (true, true) => "project.frees.one",
                (true, false) => "project.frees.many",
                (false, true) => "project.adds.one",
                (false, false) => "project.adds.many",
            },
        );
        let value = if self.counting {
            "\u{2026}".to_string()
        } else {
            self.tokens(freed.unsigned_abs() as usize, cx)
        };
        let said = format!("{changes} · {}", effect.replace("{tokens}", &value));
        let color = if freed >= 0 {
            ui::accent()
        } else {
            ui::warning()
        };
        let scopes = [Scope::Project, Scope::Everywhere];
        let now = scopes.iter().position(|one| *one == self.scope);
        let scope = choice(
            "project-scope",
            language::text(cx, "project.scope"),
            [
                language::text(cx, "project.scope.project"),
                language::text(cx, "project.scope.everywhere"),
            ],
            now,
            fit.tiny,
            move |this, ix, cx| this.save_for(scopes[ix], cx),
            cx,
        );
        let failed = self.failed.as_ref().map(|why| reasons::refusal(why, cx));
        foot.aria_label(match &failed {
            Some(why) => format!("{why} {said}"),
            None => said,
        })
        .children(failed.map(|why| {
            h_flex()
                .debug_selector(|| "project-failed".into())
                .items_start()
                .gap_2()
                .text_color(ui::danger())
                .child(Icon::new(IconName::CircleAlert).xsmall().mt(px(2.)))
                .child(div().flex_1().min_w_0().child(why))
        }))
        .child(
            h_flex()
                .flex_wrap()
                .gap_3()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w(rems(180. / 16.))
                        .flex_wrap()
                        .gap_1()
                        .text_size(rems(13. / 16.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(changes))
                        .child(div().text_color(ui::faint()).child("·"))
                        .children(figure(&effect, value, color)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            div()
                                .text_color(ui::muted())
                                .child(language::text(cx, "project.scope")),
                        )
                        .child(scope),
                )
                .child(
                    ui::header_actions()
                        .gap_2()
                        .child(ui::tab_stop(
                            ActionButton::new("project-discard")
                                .small()
                                .label(language::text(cx, "project.discard"))
                                .disabled(busy)
                                .debug_selector(|| "project-discard".into())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.keep_keyboard(window, cx);
                                    this.discard(cx)
                                })),
                        ))
                        .child(ui::tab_stop(
                            ActionButton::new("project-apply")
                                .small()
                                .primary()
                                .label(language::text(
                                    cx,
                                    if busy {
                                        "project.applying"
                                    } else {
                                        "project.apply"
                                    },
                                ))
                                .tooltip(language::text(cx, "project.apply.tip"))
                                .loading(busy)
                                .debug_selector(|| "project-apply".into())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.keep_keyboard(window, cx);
                                    this.apply(cx)
                                })),
                        )),
                ),
        )
    }

    /// Whether Gentle Shell may load what the folder keeps, before writing
    /// anything there.
    fn render_question(
        &self,
        foot: Stateful<Div>,
        there: &[String],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = language::text(cx, "project.trust.title");
        let why = language::text(cx, "project.trust.why");
        let there = (!there.is_empty()).then(|| {
            language::text(cx, "project.trust.there").replace("{files}", &there.join(", "))
        });
        let said = [Some(title.clone()), Some(why.clone()), there.clone()];
        foot.aria_label(said.into_iter().flatten().collect::<Vec<_>>().join(" "))
            .child(
                div()
                    .debug_selector(|| "project-trust".into())
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().text_color(ui::muted()).child(why))
            .children(there.map(|there| div().line_clamp(3).child(there)))
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    // Last, where "Apply" was: a second press on it gives no trust.
                    .child(ui::tab_stop(
                        ActionButton::new("project-trust-give")
                            .small()
                            .primary()
                            .label(language::text(cx, "project.trust.give"))
                            .debug_selector(|| "project-trust-give".into())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.keep_keyboard(window, cx);
                                this.trust_and_apply(cx)
                            })),
                    ))
                    .child(ui::tab_stop(
                        ActionButton::new("project-trust-cancel")
                            .small()
                            .ghost()
                            .label(language::text(cx, "project.trust.cancel"))
                            .debug_selector(|| "project-trust-cancel".into())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.keep_keyboard(window, cx);
                                this.dont_trust(cx)
                            })),
                    )),
            )
    }
}

/// One of two: both in sight, or in a menu where there is no room.
fn choice(
    id: &'static str,
    name: String,
    labels: [String; 2],
    now: Option<usize>,
    tiny: bool,
    choose: impl Fn(&mut ProjectView, usize, &mut Context<ProjectView>) + Clone + 'static,
    cx: &mut Context<ProjectView>,
) -> AnyElement {
    if tiny {
        let view = cx.weak_entity();
        let label = now.map(|now| labels[now].clone()).unwrap_or_default();
        return ui::tab_stop(
            ActionButton::new(id)
                .small()
                .label(label)
                .tooltip(name)
                .dropdown_caret(true)
                .debug_selector(move || id.into()),
        )
        .dropdown_menu(move |menu, _, _| {
            labels.iter().enumerate().fold(menu, |menu, (ix, label)| {
                let (view, choose) = (view.clone(), choose.clone());
                menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(now == Some(ix))
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| choose(this, ix, cx));
                        }),
                )
            })
        })
        .into_any_element();
    }
    let picked = choose.clone();
    ui::tab_stop(ui::segmented(
        id,
        name,
        &labels,
        now,
        cx.listener(move |this, ix: &usize, _, cx| picked(this, *ix, cx)),
    ))
    .debug_selector(move || id.into())
    // With two, any of these is the other one.
    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
        let key = &event.keystroke;
        let turns = matches!(key.key.as_str(), "left" | "right" | "space" | "enter");
        if turns && !key.modifiers.modified() {
            choose(this, 1 - now.unwrap_or(1), cx);
            cx.stop_propagation();
        }
    }))
    .into_any_element()
}

impl Render for ProjectView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::shared::diagnostics::render("ProjectView");
        let view = cx.entity();
        div()
            .debug_selector(|| "project".into())
            .key_context("Project")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "escape" && !key.modifiers.modified() && this.details.is_some() {
                    this.close_details(window, cx);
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
