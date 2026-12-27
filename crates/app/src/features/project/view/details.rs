//! The panel of one item: what the list knows of it and what its file says,
//! beside the list or over it. The list keeps its filter, its scroll and its
//! switches meanwhile.

use gentle_core::attachments::human_size;
use gentle_core::project_inventory::config::{Argument, Config, Piece};
use gentle_core::project_inventory::{Item, Kind, Origin, State};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::{FrontmatterPlugin, MarkdownExtensions, TextView, TextViewState};
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _, h_flex, spinner::Spinner, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::super::data::Text;
use super::*;
use crate::shared::button::ActionButton;

/// The panel's narrowest and widest beside the list, and the least it leaves
/// to the list (px at 100 %).
const LEAST: f32 = 400.;
const MOST: f32 = 640.;
const LIST_LEAST: f32 = 480.;
/// The names of its facts, the longest one in one line.
const LABEL: f32 = 104.;

/// How wide the panel is beside the list in `width` (px at 100 %); None when
/// both don't fit, and it goes over the list.
pub(super) fn beside(width: f32) -> Option<f32> {
    (width >= LEAST + LIST_LEAST).then(|| (width * 0.42).clamp(LEAST, MOST))
}

pub(super) struct Open {
    id: String,
    /// The key of the row it was opened from.
    from: String,
    /// `None` until it is read.
    read: Option<Details>,
    /// Its text drawn, while it has one.
    text: Option<Entity<TextViewState>>,
    scroll: ScrollHandle,
    /// What its tools are narrowed to.
    query: String,
    search: Option<Field>,
    _read: Task<()>,
}

#[cfg(test)]
impl Open {
    pub fn markdown(&self) -> Option<&str> {
        match &self.read.as_ref()?.text {
            Text::Is(text) if self.text.is_some() => Some(text),
            _ => None,
        }
    }
}

/// A line of the panel: its id, its name, and what it says.
struct Fact {
    id: &'static str,
    name: String,
    says: String,
    code: bool,
}

/// How Gentle Shell's instructions are made, and from where.
pub(super) fn made(item: &Item, cx: &App) -> String {
    match &item.path {
        Some(path) => {
            language::text(cx, "project.details.made").replace("{path}", &render::brief(path))
        }
        None => language::text(cx, "project.details.made.somewhere"),
    }
}

/// Whether `item` is the instructions Gentle Shell makes by itself.
pub(super) fn is_made(item: &Item) -> bool {
    item.kind == Kind::Instructions && item.origin == Origin::GentleShell
}

/// The settings file that names it, in words.
pub(super) fn listed(item: &Item, cx: &App) -> Option<String> {
    let file = item.settings.as_deref()?;
    Some(language::text(cx, "project.origin.listed").replace("{file}", &render::short(file)))
}

impl ProjectView {
    /// Whether the panel of `id` is open.
    pub(super) fn shows_details(&self, id: &str) -> bool {
        self.details.as_ref().is_some_and(|open| open.id == id)
    }

    /// Open the panel of `id` from the row of the key `from`; close it when it
    /// was its own.
    pub(super) fn open_details_from(
        &mut self,
        id: &str,
        from: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shows_details(id) {
            return self.close_details(window, cx);
        }
        self.details = Some(Open {
            id: id.into(),
            from: from.into(),
            read: None,
            text: None,
            scroll: ScrollHandle::new(),
            query: String::new(),
            search: None,
            _read: Task::ready(()),
        });
        self.read_details(cx);
        window.focus(&self.details_focus, cx);
        cx.notify();
    }

    pub(super) fn close_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.details.take() else {
            return;
        };
        if self.details_focus.contains_focused(window, cx) {
            // Back to the name it came from, when the list has it.
            let listed = self.keys_shown(cx).contains(&open.from);
            let name = self.names.get(&open.from).filter(|_| listed);
            window.focus(name.unwrap_or(&self.focus), cx);
        }
        cx.notify();
    }

    /// Read what the panel shows; what it had stays meanwhile. It goes when
    /// its item did.
    pub(super) fn read_details(&mut self, cx: &mut Context<Self>) {
        let (Some(open), Some(read)) = (&mut self.details, &self.read) else {
            return;
        };
        if read.items.iter().all(|item| item.id != open.id) {
            self.details = None;
            return;
        }
        let (work, read, id) = (self.files.details.clone(), read.clone(), open.id.clone());
        open._read = cx.spawn(async move |this, cx| {
            let of = id.clone();
            let work = async move { work(&read, &id) };
            let details = cx.background_executor().spawn(work).await;
            let _ = this.update(cx, |this, cx| {
                let open = this.details.as_mut().filter(|open| open.id == of);
                if let Some(open) = open
                    && open.read.as_ref() != Some(&details)
                {
                    open.text = match &details.text {
                        Text::Is(text) => Some(cx.new(|cx| TextViewState::markdown(text, cx))),
                        _ => None,
                    };
                    open.read = Some(details);
                    cx.notify();
                }
            });
        });
    }

    pub(super) fn copy_path(path: &Path, window: &mut Window, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
        let copied = language::text(cx, "session.view.copied");
        window.push_notification(Notification::success(copied), cx);
    }

    /// What the panel says of `item`, from its row and from `read`.
    fn facts(&self, item: &Item, read: Option<&Details>, cx: &App) -> Vec<Fact> {
        let text = |key: &'static str| language::text(cx, key);
        let fact = |id: &'static str, key: &'static str, says: String| Fact {
            id,
            name: text(key),
            says,
            code: false,
        };
        let sentence = |first: String, rest: Vec<String>| {
            std::iter::once(first)
                .chain(rest)
                .collect::<Vec<_>>()
                .join(". ")
        };
        let state = match (&item.state, item.kind) {
            (State::On, Kind::Skill) => text("project.state.on.skill"),
            (State::On, _) => text("project.state.on"),
            _ => render::state(item, cx).map_or_else(String::new, |(word, _)| word),
        };
        let fixed = item.fixed.map(|fixed| text(render::fixed_key(fixed)));
        let why = render::why(item, cx).into_iter().chain(fixed).collect();
        let measured = self.read.as_ref().is_some_and(|read| read.measured);
        let tokens = |n: usize| self.tokens(n, cx);
        let always = if !list::is_known(item, measured) {
            text("project.fact.unknown")
        } else if item.state == State::Off && item.would_take > 0 {
            text("project.fact.always.off")
                .replace("{tokens}", &tokens(item.always))
                .replace("{would}", &tokens(item.would_take))
        } else {
            text("project.fact.always").replace("{tokens}", &tokens(item.always))
        };
        let mut facts = vec![
            fact(
                "kind",
                "project.column.kind",
                text(render::kind_key(item.kind)),
            ),
            fact(
                "origin",
                "project.column.origin",
                sentence(
                    render::origin(item, cx),
                    listed(item, cx).into_iter().collect(),
                ),
            ),
            fact("state", "project.fact.state", sentence(state, why)),
            fact("always", "project.column.always", always),
        ];
        if let Some(on_use) = item.on_use {
            let says = text("project.fact.always").replace("{tokens}", &tokens(on_use));
            facts.push(fact("on-use", "project.column.on_use", format!("+{says}")));
        }
        if let (Some(uses), Kind::Skill | Kind::Mcp) = (&self.uses, item.kind) {
            let times = uses.get(&item.id).map_or(0, |uses| uses.times);
            facts.push(fact("uses", "project.column.uses", times.to_string()));
        }
        if let Some(version) = read.and_then(|read| read.version.clone()) {
            facts.push(fact("version", "project.fact.version", version));
        }
        if let Some(tools) = item.brings.tools {
            facts.push(fact("tools", "project.part.tools", tools.to_string()));
        }
        for (id, key, names) in [
            (
                "skills",
                "project.filter.skills",
                read.map(|read| &read.skills),
            ),
            (
                "extensions",
                "project.fact.extensions",
                read.map(|read| &read.extensions),
            ),
        ] {
            if let Some(names) = names.filter(|names| !names.is_empty()) {
                facts.push(fact(id, key, names.join(", ")));
            }
        }
        if let Some(path) = &item.path {
            facts.push(Fact {
                code: true,
                ..fact("path", "project.fact.path", path.display().to_string())
            });
        }
        facts
    }

    /// The search field of the panel's tools, when they are known.
    fn tools_field(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<InputState>> {
        let open = self.details.as_mut()?;
        open.read.as_ref()?.tools.as_ref()?;
        let here = window.window_handle().window_id();
        let known = open.search.take().filter(|field| field.window == here);
        let field = known.unwrap_or_else(|| {
            let id = open.id.clone();
            let typed = move |this: &mut Self, query| {
                if let Some(open) = this.details.as_mut().filter(|open| open.id == id) {
                    open.query = query;
                }
            };
            Self::new_field("project.tools.search", &open.query, typed, window, cx)
        });
        Some(open.search.insert(field).input.clone())
    }

    /// The panel, `width` wide beside the list (px at 100 %) or over it.
    pub(super) fn render_details(
        &mut self,
        width: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let search = self.tools_field(window, cx);
        let open = self.details.as_ref()?;
        let shown = self.shown.as_ref()?;
        let item = shown.items.iter().find(|item| item.id == open.id)?;
        let name = render::named(item, cx);
        let facts = self.facts(item, open.read.as_ref(), cx);
        let close = |id: &'static str, key: &'static str, icon: IconName| {
            let button = ActionButton::new(id)
                .ghost()
                .small()
                .icon(Icon::new(icon))
                .debug_selector(move || id.into())
                .on_click(cx.listener(|this, _, window, cx| this.close_details(window, cx)));
            (button, language::text(cx, key))
        };
        let back = width.is_none().then(|| {
            let (back, label) = close(
                "project-details-back",
                "project.details.back",
                IconName::ArrowLeft,
            );
            h_flex().child(ui::tab_stop(back.label(label)))
        });
        let (shut, label) = close(
            "project-details-close",
            "project.details.close",
            IconName::Close,
        );
        let head = v_flex()
            .flex_none()
            .px_4()
            .pt_3()
            .pb_2()
            .gap_1()
            .children(back)
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pt(px(3.))
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_clamp(3)
                            .child(name.clone()),
                    )
                    .child(div().flex_none().pt(px(5.)).child(self.render_switch(
                        item,
                        self.switch_on(&item.id),
                        "project-details-switch".into(),
                        "project-details-fixed".into(),
                        cx,
                    )))
                    .child(ui::tab_stop(shut.tooltip(label))),
            );
        let body = v_flex()
            .id("project-details-scroll")
            .size_full()
            .track_scroll(&open.scroll)
            .overflow_y_scroll()
            .child(
                v_flex()
                    .flex_none()
                    .px_4()
                    .pb_4()
                    .gap_3()
                    .child(v_flex().gap_1p5().children(facts.into_iter().map(fact_row)))
                    .children(self.render_notes(item, cx))
                    .children(self.render_actions(item, open, cx))
                    .children(self.render_acts(item, cx))
                    .children(render_when(open, cx))
                    .children(render_config(item, open, cx))
                    .children(render_tools(item, open, search, cx))
                    .children(self.render_text(item, open, cx)),
            );
        Some(
            v_flex()
                .id("project-details")
                .debug_selector(|| "project-details".into())
                .role(Role::Group)
                .aria_label(name)
                .track_focus(&self.details_focus)
                .map(|d| match width {
                    Some(width) => d
                        .w(rems(width / 16.))
                        .flex_none()
                        .border_l_1()
                        .border_color(ui::border()),
                    None => d.flex_1().min_w_0(),
                })
                .h_full()
                .min_h_0()
                .child(head)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(body)
                        .vertical_scrollbar(&open.scroll),
                )
                .into_any_element(),
        )
    }

    /// What its row can't say.
    fn render_notes(&self, item: &Item, cx: &App) -> Vec<AnyElement> {
        let mut notes = Vec::new();
        if is_made(item) {
            notes.push(("project-details-made", made(item, cx)));
        }
        if item.kind == Kind::Skill && item.state == State::Off {
            let elsewhere = language::text(cx, "project.details.elsewhere");
            notes.push(("project-details-elsewhere", elsewhere));
        }
        notes
            .into_iter()
            .map(|(id, note)| said(id, note).into_any_element())
            .collect()
    }

    /// Copying its path, and opening it when it is a file.
    fn render_actions(
        &self,
        item: &Item,
        open: &Open,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let path = item.path.clone()?;
        let copied = path.clone();
        let file = open.read.as_ref().is_some_and(|read| read.file);
        Some(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(ui::tab_stop(
                    ActionButton::new("project-details-copy")
                        .small()
                        .icon(Icon::new(IconName::Copy))
                        .label(language::text(cx, "project.copy_path"))
                        .debug_selector(|| "project-details-copy".into())
                        .on_click(move |_, window, cx| Self::copy_path(&copied, window, cx)),
                ))
                .when(file, |d| {
                    d.child(ui::tab_stop(
                        ActionButton::new("project-details-open")
                            .small()
                            .icon(Icon::new(IconName::File))
                            .label(language::text(cx, "project.details.open"))
                            .debug_selector(|| "project-details-open".into())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ProjectEvent::Open(path.clone()))
                            })),
                    ))
                }),
        )
    }

    /// What its file says, or why it isn't here.
    fn render_text(
        &self,
        item: &Item,
        open: &Open,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let text = |key: &'static str| language::text(cx, key);
        let told = is_made(item);
        let Some(read) = &open.read else {
            return Some(section(
                "project-details-title",
                None,
                h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(ui::muted())
                    .child(Spinner::new().small())
                    .child(text("project.details.reading"))
                    .into_any_element(),
            ));
        };
        let none = match &read.text {
            Text::None => return None,
            Text::Is(_) => {
                let folder = item.path.as_deref().and_then(Path::parent);
                let folder = folder.map(Path::to_path_buf).unwrap_or_default();
                let title = text(if told {
                    "project.details.told"
                } else {
                    "project.details.content"
                });
                let markdown = markdown(open.text.as_ref()?, folder, cx);
                return Some(section("project-details-title", Some(title), markdown));
            }
            Text::Missing => text("project.details.missing"),
            Text::NotSeen => text("project.details.not_seen"),
            Text::Unreadable(cause) => text("project.details.unreadable")
                .replace("{cause}", &text(reasons::cause_key(*cause))),
            Text::TooBig(size) => text(if told {
                "project.details.told_too_big"
            } else {
                "project.details.too_big"
            })
            .replace("{size}", &human_size(*size)),
        };
        Some(section(
            "project-details-title",
            None,
            said("project-details-none", none).into_any_element(),
        ))
    }
}

/// A part of the panel under its title.
pub(super) fn section(id: &'static str, title: Option<String>, content: AnyElement) -> Div {
    v_flex()
        .min_w_0()
        .gap_2()
        .pt_3()
        .border_t_1()
        .border_color(ui::border())
        .children(title.map(|title| {
            div()
                .id(id)
                .role(Role::Heading)
                .aria_label(title.clone())
                .child(ui::section_label(title))
        }))
        .child(content)
}

/// When a skill says it is for.
fn render_when(open: &Open, cx: &App) -> Option<Div> {
    let description = open.read.as_ref()?.description.clone()?;
    let title = language::text(cx, "project.details.when");
    let label = format!("{title}: {description}");
    let text = div()
        .id("project-details-when")
        .role(Role::Note)
        .aria_label(label)
        .text_size(rems(13. / 16.))
        .text_color(ui::muted())
        .child(description);
    Some(section(
        "project-details-use",
        Some(title),
        text.into_any_element(),
    ))
}

/// A piece of a server's entry as it is drawn: what it says and its color.
/// None is something that isn't told.
type Said = Option<(String, Hsla)>;

/// What is drawn in the place of what isn't told: always the same.
const DOTS: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// What can be shown of a server's entry; the rest is said to be hidden.
fn render_config(item: &Item, open: &Open, cx: &App) -> Option<Div> {
    let read = open.read.as_ref().filter(|_| item.kind == Kind::Mcp)?;
    let text = |key: &'static str| language::text(cx, key);
    let piece = |piece: &Piece| match piece {
        Piece::Shown(text) => Some((text.clone(), ui::fg())),
        Piece::Hidden => None,
    };
    // A name whose value is never told.
    let names = |names: &[Piece]| -> Vec<Vec<Said>> {
        let line = |name: &Piece| match name {
            Piece::Shown(name) => vec![Some((name.clone(), ui::info())), None],
            Piece::Hidden => vec![None],
        };
        names.iter().map(line).collect()
    };
    let rows: Vec<(&str, &str, &str, Vec<Vec<Said>>)> = match &read.config {
        None => {
            let unread = said("project-details-none", text("project.config.unread"));
            return Some(section(
                "project-details-config",
                Some(text("project.config")),
                unread.into_any_element(),
            ));
        }
        Some(Config::Program {
            command,
            arguments,
            variables,
        }) => {
            let argument = |argument: &Argument| {
                let flag = argument.flag.clone().map(|flag| (flag, ui::info()));
                let value = argument.value.clone().map(|value| (value, ui::fg()));
                let told = flag.into_iter().chain(value).map(Some);
                told.chain(argument.hidden.then_some(None)).collect()
            };
            vec![
                (
                    "program",
                    "project.config.program",
                    "project.config.none",
                    vec![vec![piece(command)]],
                ),
                (
                    "arguments",
                    "project.config.arguments",
                    "project.config.no_arguments",
                    arguments.iter().map(argument).collect(),
                ),
                (
                    "variables",
                    "project.config.variables",
                    "project.config.none",
                    names(variables),
                ),
            ]
        }
        Some(Config::Address { address, headers }) => vec![
            (
                "address",
                "project.config.address",
                "project.config.none",
                vec![vec![piece(address)]],
            ),
            (
                "headers",
                "project.config.headers",
                "project.config.none",
                names(headers),
            ),
        ],
    };
    let hides = text("project.config.hidden");
    let rows = rows.into_iter().map(|(id, name, none, lines)| {
        let name = text(name);
        let lines = match lines.is_empty() {
            true => vec![vec![Some((text(none), ui::muted()))]],
            false => lines,
        };
        let spoken: Vec<String> = lines
            .iter()
            .map(|line| {
                let word = |said: &Said| match said {
                    Some((word, _)) => word.clone(),
                    None => hides.clone(),
                };
                line.iter().map(word).collect::<Vec<_>>().join(" ")
            })
            .collect();
        let hides = hides.clone();
        let lines = lines.into_iter().map(move |line| {
            let hides = hides.clone();
            h_flex()
                .flex_wrap()
                .gap_x_2()
                .children(line.into_iter().map(move |said| {
                    let (word, color) =
                        said.unwrap_or_else(|| (format!("{DOTS} {hides}"), ui::warning()));
                    div().min_w_0().text_color(color).child(word)
                }))
        });
        let value = v_flex()
            .font_family(ui::mono())
            .text_size(ui::code_rems(12.))
            .children(lines);
        named_row(id, name, spoken.join(", "), value)
    });
    let content = v_flex()
        .gap_2()
        .child(
            v_flex()
                .gap_1p5()
                .p_3()
                .rounded_lg()
                .bg(ui::well())
                .children(rows),
        )
        .child(said(
            "project-details-hidden",
            text("project.details.hidden"),
        ));
    Some(section(
        "project-details-config",
        Some(text("project.config")),
        content.into_any_element(),
    ))
}

/// A server's tools, as the last conversation that had them was told.
fn render_tools(
    item: &Item,
    open: &Open,
    search: Option<Entity<InputState>>,
    cx: &App,
) -> Option<Div> {
    let read = open.read.as_ref().filter(|_| item.kind == Kind::Mcp)?;
    let text = |key: &'static str| language::text(cx, key);
    let none = |why: String| said("project-tools-none", why).into_any_element();
    let Some(tools) = &read.tools else {
        return Some(section(
            "project-details-tools",
            Some(text("project.tools.some")),
            none(text("project.tools.unknown")),
        ));
    };
    let query = open.query.trim().to_lowercase();
    let found: Vec<_> = tools
        .iter()
        .filter(|tool| {
            let has = |text: &str| text.to_lowercase().contains(&query);
            has(&tool.name) || has(&tool.description)
        })
        .map(|tool| {
            v_flex()
                .id(SharedString::from(format!("project-tool-{}", tool.name)))
                .role(Role::ListItem)
                .aria_label(format!("{}: {}", tool.name, tool.description))
                .py_2()
                .gap_0p5()
                .border_b_1()
                .border_color(ui::border())
                .child(
                    div()
                        .font_family(ui::mono())
                        .text_size(ui::code_rems(12.))
                        .child(tool.name.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(ui::muted())
                        .line_clamp(3)
                        .child(tool.description.trim().to_string()),
                )
        })
        .collect();
    let missing = found
        .is_empty()
        .then(|| none(text("project.tools.no_match").replace("{query}", open.query.trim())));
    let field = search.map(|search| {
        ui::field()
            .debug_selector(|| "project-details-search".into())
            .child(Icon::new(IconName::Search).small().text_color(ui::faint()))
            .child(
                Input::new(&search)
                    .appearance(false)
                    .cleanable(true)
                    .small(),
            )
    });
    let list = v_flex()
        .id("project-details-list")
        .role(Role::List)
        .aria_label(text("project.tools.some"))
        .children(found);
    Some(section(
        "project-details-tools",
        Some(text("project.tools").replace("{n}", &tools.len().to_string())),
        v_flex()
            .gap_1()
            .children(field)
            .child(list)
            .children(missing)
            .into_any_element(),
    ))
}

/// A sentence of the panel.
pub(super) fn said(id: &'static str, text: String) -> impl IntoElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Note)
        .aria_label(text.clone())
        .text_xs()
        .text_color(ui::muted())
        .child(text)
}

fn fact_row(fact: Fact) -> impl IntoElement {
    let value = div()
        .when(fact.code, |d| {
            d.font_family(ui::mono()).text_size(ui::code_rems(12.))
        })
        .child(fact.says.clone());
    named_row(fact.id, fact.name, fact.says, value)
}

/// A name and beside it `value`, which `says` in words.
fn named_row(id: &str, name: String, says: String, value: Div) -> impl IntoElement + use<> {
    h_flex()
        .id(SharedString::from(format!("project-fact-{id}")))
        .role(Role::Group)
        .aria_label(format!("{name}: {says}"))
        .items_start()
        .gap_2()
        .text_size(rems(13. / 16.))
        .child(
            div()
                .w(rems(LABEL / 16.))
                .flex_none()
                .text_color(ui::muted())
                .child(name),
        )
        .child(value.flex_1().min_w_0())
}

/// The text as the app shows any Markdown: its front matter as a short list,
/// and nothing it names brought from the network by itself.
fn markdown(
    text: &Entity<TextViewState>,
    folder: PathBuf,
    cx: &mut Context<ProjectView>,
) -> AnyElement {
    let view = cx.weak_entity();
    div()
        .id("project-details-text")
        .debug_selector(|| "project-details-text".into())
        .min_w_0()
        .text_size(rems(13. / 16.))
        .child(
            TextView::new(text)
                .markdown_extensions(MarkdownExtensions::default().frontmatter())
                .plugin(FrontmatterPlugin::new())
                .selectable(true)
                .stream_fade(false)
                .style(ui::prose_style())
                .list_style(ui::prose_list_style())
                .image_source(|_| {
                    ImageSource::Custom(Arc::new(|_, _| {
                        Some(Err(ImageCacheError::Asset("not loaded".into())))
                    }))
                })
                .on_link_click(move |url, _, _, cx| {
                    let url = url.trim();
                    if url.starts_with("https://") || url.starts_with("http://") {
                        return cx.open_url(url);
                    }
                    // Another file beside it.
                    let file = folder.join(url.split('#').next().unwrap_or_default());
                    if !url.contains(':') && file.is_file() {
                        let _ = view.update(cx, |_, cx| cx.emit(ProjectEvent::Open(file)));
                    }
                }),
        )
        .into_any_element()
}
