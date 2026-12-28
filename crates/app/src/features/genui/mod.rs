//! Generative UI: surfaces the agent shows in the conversation with the
//! `gentle_ui` tool (from the Pi extension the app ships, `gentle-ui.ts`),
//! drawn natively and edited by the user; the edits go back to the agent
//! through the extension's `/gentle-ui:event` command, which answers each
//! one ([`GenUi::outcome`]). Kinds: the diagram ([`DiagramView`]), the
//! panels ([`PanelView`]: table, form, checklist, kanban, chart, review) and `html`
//! ([`HtmlView`]), an agent-written page run in an isolated web view that
//! speaks MCP Apps.
//!
//! Nothing is stored apart from the conversation: every version is a tool
//! result's or a `gentle-ui.event` message's `details`, so [`GenUi::sync`]
//! rebuilds the surfaces from the transcript, live or replayed. Around them
//! the app keeps only the user's own things: which surfaces are pinned to
//! the conversation's side panel ([`GenUi::pin`]), that panel's width
//! (`pinned.rs`), which are in a window of their own or in a pane
//! (`apart.rs`), the edits not sent yet ([`unsent::Unsent`]) and saved
//! templates (`store.rs`). What the project's library keeps of a surface is
//! drawn by the same views, without its conversation (`saved.rs`).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gentle_core::genui::live::Source;
use gentle_core::genui::{self, Snapshot};
use gentle_core::transcript::{Item, ToolStatus};
use gpui_kit::*;

mod apart;
mod canvas;
mod chart;
mod checklist;
mod details;
mod diagram;
mod erd;
mod extension;
mod form;
mod html;
mod kanban;
mod lent;
mod live;
mod mermaid;
pub mod mode;
mod motion;
mod paint;
mod pane;
mod panel;
pub mod pinned;
mod pointer;
mod refs;
mod review;
mod saved;
mod sequence;
mod share;
mod states;
mod store;
mod table;
mod templates;
#[cfg(test)]
mod tests;
mod timeline;
mod unsent;
mod view;

pub use apart::{close as close_window, open as open_window, open_pane as open_pane_window};
pub use diagram::{DiagramEvent, DiagramView};
pub use extension::install;
pub(crate) use extension::write_if_changed;
pub use html::HtmlView;
use live::SharedEnv;
pub use live::todo_records;
pub use mermaid::{MERMAID, mermaid_title};
pub use pane::{Left, SurfacePane, SurfacePaneEvent, is_surface_id};
pub use panel::PanelView;
use pinned::Place;
pub use share::{diagram_places, library_tool};
#[cfg(test)]
pub use store::StoreDir;
pub use store::dir as data_dir;
pub use templates::{TemplatesEvent, TemplatesView};

use crate::features::artifacts::store::Kept;
use crate::shared::canvas::look;
use crate::shared::language;

/// The id of the app's own todo checklist (never a `gentle_ui` id: those
/// are slugs without ":").
pub const TODO_SURFACE: &str = "app:todo";
/// The id of the same list as a board, the app's own surface too.
pub const TODO_BOARD: &str = "app:todo-board";

/// One surface's live view, of any kind. Every kind emits [`DiagramEvent`].
#[derive(Clone)]
pub enum Surface {
    Diagram(Entity<DiagramView>),
    /// Table, form, checklist, kanban and chart.
    Panel(Entity<PanelView>),
    Html(Entity<HtmlView>),
}

impl Surface {
    fn new(snapshot: &Snapshot, cx: &mut App) -> Self {
        match snapshot.kind.as_str() {
            "html" => Self::Html(cx.new(|cx| HtmlView::new(snapshot, cx))),
            kind if panel::handles(kind) => Self::Panel(cx.new(|cx| PanelView::new(snapshot, cx))),
            _ => Self::Diagram(cx.new(|cx| DiagramView::new(snapshot, cx))),
        }
    }

    /// Whether this view draws `kind` (a reloaded transcript may reuse an id;
    /// an id shown again as another kind gets a new surface).
    fn fits(&self, kind: &str, cx: &App) -> bool {
        match self {
            Self::Diagram(_) => kind != "html" && !panel::handles(kind),
            Self::Panel(view) => view.read(cx).kind() == kind,
            Self::Html(_) => kind == "html",
        }
    }

    pub fn entity_id(&self) -> EntityId {
        match self {
            Self::Diagram(view) => view.entity_id(),
            Self::Panel(view) => view.entity_id(),
            Self::Html(view) => view.entity_id(),
        }
    }

    pub fn id(&self, cx: &App) -> String {
        match self {
            Self::Diagram(view) => view.read(cx).id().to_string(),
            Self::Panel(view) => view.read(cx).id().to_string(),
            Self::Html(view) => view.read(cx).id().to_string(),
        }
    }

    /// Whether another version is shown, on which its kept edits go.
    fn set_snapshot(&self, snapshot: &Snapshot, reset: bool, cx: &mut App) -> bool {
        match self {
            Self::Diagram(view) => {
                view.update(cx, |view, cx| view.set_snapshot(snapshot, reset, cx));
                false
            }
            Self::Panel(view) => view.update(cx, |view, cx| view.set_snapshot(snapshot, reset, cx)),
            Self::Html(view) => {
                view.update(cx, |view, cx| view.set_snapshot(snapshot, reset, cx));
                false
            }
        }
    }

    fn set_expanded(&self, expanded: bool, cx: &mut App) {
        match self {
            Self::Diagram(view) => view.update(cx, |view, cx| view.set_expanded(expanded, cx)),
            Self::Panel(view) => view.update(cx, |view, cx| view.set_expanded(expanded, cx)),
            Self::Html(view) => view.update(cx, |view, cx| view.set_expanded(expanded, cx)),
        }
    }

    /// Whether the keyboard is inside the surface: a diagram or panel then
    /// handles Esc itself (clearing a selection first). An HTML page never
    /// is, for GPUI: its keys go to the web view.
    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        match self {
            Self::Diagram(view) => view.read(cx).focus.contains_focused(window, cx),
            Self::Panel(view) => view.read(cx).focus.contains_focused(window, cx),
            Self::Html(_) => false,
        }
    }

    /// Its conversation goes: a page kept out of sight goes too.
    fn let_go(&self, cx: &mut App) {
        if let Self::Html(view) = self {
            view.update(cx, |view, cx| view.let_go(cx));
        }
    }

    fn focus(&self, cx: &App) -> Option<FocusHandle> {
        match self {
            Self::Diagram(view) => Some(view.read(cx).focus.clone()),
            Self::Panel(view) => Some(view.read(cx).focus.clone()),
            Self::Html(view) => Some(view.read(cx).focus.clone()),
        }
    }

    /// The surface moves to a window of its own (or a `pane`), or back
    /// (`false`): there it has the room of the expanded view. A field open
    /// in it moves too: the view builds it again where it is drawn next. A
    /// page that comes back runs on until [`Self::set_expanded`].
    fn set_apart(&self, apart: bool, pane: bool, cx: &mut App) {
        match self {
            Self::Diagram(view) => view.update(cx, |view, cx| {
                view.env.apart = apart;
                view.env.pane = pane;
                view.expanded = apart;
                view.leave_window(cx);
            }),
            Self::Panel(view) => view.update(cx, |view, cx| {
                view.env.apart = apart;
                view.env.pane = pane;
                view.expanded = apart;
                view.leave_window(cx);
            }),
            Self::Html(view) => view.update(cx, |view, cx| view.set_apart(apart, pane, cx)),
        }
    }

    /// Whether Gentle Shell ran the surface's last [`DiagramEvent::Send`].
    pub fn sent(&self, result: Result<(), String>, cx: &mut App) {
        match self {
            Self::Diagram(view) => view.update(cx, |view, cx| view.sent(result, cx)),
            Self::Panel(view) => view.update(cx, |view, cx| view.sent(result, cx)),
            Self::Html(view) => view.update(cx, |view, cx| view.sent(result, cx)),
        }
    }

    /// The extension's answer to the surface's last [`DiagramEvent::Send`].
    fn outcome(&self, outcome: &genui::Outcome, cx: &mut App) {
        match self {
            Self::Diagram(view) => view.update(cx, |view, cx| view.outcome(outcome, cx)),
            Self::Panel(view) => view.update(cx, |view, cx| view.outcome(outcome, cx)),
            Self::Html(view) => view.update(cx, |view, cx| view.outcome(outcome, cx)),
        }
    }

    /// Something is drawn over the surface or its conversation is off
    /// screen: only a native web view (html) needs to know.
    pub fn set_obscured(&self, obscured: bool, cx: &mut App) {
        if let Self::Html(view) = self {
            view.update(cx, |view, cx| view.set_obscured(obscured, cx));
        }
    }

    pub fn emit(&self, event: DiagramEvent, cx: &mut App) {
        match self {
            Self::Diagram(view) => view.update(cx, |_, cx| cx.emit(event)),
            Self::Panel(view) => view.update(cx, |_, cx| cx.emit(event)),
            Self::Html(view) => view.update(cx, |_, cx| cx.emit(event)),
        }
    }

    /// The card's height in the conversation (px at 100 %).
    fn card_height(&self, cx: &App) -> f32 {
        match self {
            Self::Diagram(_) => view::CARD_HEIGHT,
            Self::Panel(view) => view.read(cx).card_height(),
            Self::Html(_) => html::CARD_HEIGHT,
        }
    }

    pub fn view(&self) -> AnyView {
        match self {
            Self::Diagram(view) => view.clone().into(),
            Self::Panel(view) => view.clone().into(),
            Self::Html(view) => view.clone().into(),
        }
    }

    /// Where the surface is shown from: the conversation's folder (code
    /// refs resolve against it) and whether it is pinned to the side panel.
    fn set_env(&self, root: Option<&Path>, pinned: bool, cx: &mut App) {
        let apply = |env: &mut share::Env| {
            let changed = env.pinned != pinned || env.root.as_deref() != root;
            env.pinned = pinned;
            env.root = root.map(Path::to_path_buf);
            changed
        };
        match self {
            Self::Diagram(view) => view.update(cx, |view, cx| {
                if apply(&mut view.env) {
                    cx.notify();
                }
            }),
            Self::Panel(view) => view.update(cx, |view, cx| {
                if apply(&mut view.env) {
                    cx.notify();
                }
            }),
            Self::Html(view) => view.update(cx, |view, cx| {
                if apply(&mut view.env) {
                    cx.notify();
                }
            }),
        }
    }

    /// Whether the project's library has it, for the button that says so.
    pub fn set_kept(&self, kept: bool, cx: &mut App) {
        let tell = |env: &mut share::Env| std::mem::replace(&mut env.kept, kept) != kept;
        match self {
            Self::Diagram(view) => view.update(cx, |view, cx| {
                if tell(&mut view.env) {
                    cx.notify();
                }
            }),
            Self::Panel(view) => view.update(cx, |view, cx| {
                if tell(&mut view.env) {
                    cx.notify();
                }
            }),
            Self::Html(view) => view.update(cx, |view, cx| {
                if tell(&mut view.env) {
                    cx.notify();
                }
            }),
        }
    }

    /// The version it shows, without the user's edits: as the agent wrote it,
    /// but for what the app puts in order as it reads it.
    pub fn written(&self, cx: &App) -> Snapshot {
        match self {
            Self::Diagram(view) => view.read(cx).written(),
            Self::Panel(view) => view.read(cx).written(),
            Self::Html(view) => view.read(cx).written(),
        }
    }

    pub fn title(&self, cx: &App) -> String {
        match self {
            Self::Diagram(view) => view.read(cx).title.clone(),
            Self::Panel(view) => view.read(cx).title(cx),
            Self::Html(view) => view.read(cx).display_title().to_string(),
        }
    }
}

/// The surfaces of one conversation.
#[derive(Default)]
pub struct GenUi {
    surfaces: HashMap<String, Surface>,
    /// The item each surface's live card is drawn at: its latest
    /// `gentle_ui` tool item. Earlier items of the same id are superseded.
    homes: HashMap<usize, String>,
    /// Surfaces the agent closed, by the item that closed them.
    closed: HashSet<usize>,
    /// The ids of those not shown again since.
    ended: HashSet<String>,
    /// The ids of those that were, and are shown again: they can be another
    /// thing by the same name.
    anew: HashSet<String>,
    expanded: Option<String>,
    /// Something is drawn over the conversation, or it isn't on screen.
    obscured: bool,
    /// Created since the conversation last subscribed to them.
    fresh: Vec<Surface>,
    subscriptions: HashMap<EntityId, Subscription>,
    /// The conversation's folder, for code refs and saved files.
    root: Option<PathBuf>,
    /// Pinned to the side panel, in pin order; the one shown there.
    pins: Vec<String>,
    pinned_shown: Option<String>,
    /// The measured width the conversation and the side panel share.
    session_width: Rc<Cell<Pixels>>,
    /// The session's whole measured width: whether the side panel folds.
    row_width: Rc<Cell<Pixels>>,
    /// The folded side panel was opened over the conversation; never saved.
    pinned_open: bool,
    /// The keyboard's place on the button that opens it.
    pinned_focus: Option<FocusHandle>,
    /// The session file the pins were restored for.
    pins_for: Option<PathBuf>,
    /// The first pins read while the tab starts and the session file they
    /// were read for, until the server names it: what differs from them was
    /// pinned or unpinned meanwhile.
    pins_read: Option<(PathBuf, Vec<String>)>,
    /// The edits not sent yet, kept for when the app opens again.
    unsent: unsent::Unsent,
    /// Templates being inserted, by the id asked for: an error outcome for
    /// one is reported, as no surface waits for it.
    inserting: HashSet<String>,
    /// The templates manager, while open.
    templates: Option<(Entity<TemplatesView>, Subscription)>,
    /// The live data, workspace and allowed commands every live panel shares.
    live: SharedEnv,
    /// The agent's todo list as a checklist ("Show as checklist"), the
    /// app's own surface: no tool call, never in the transcript.
    todo: Option<Surface>,
    /// The same list as a board ("Show as board"), which can be pinned.
    todo_board: Option<Surface>,
    /// The answers' Mermaid blocks that are open away from them, by id; one
    /// that comes back is only its picture there.
    mermaid: HashMap<String, Surface>,
    /// The surfaces in a window of their own or in a pane, drawn nowhere
    /// else.
    apart: HashMap<String, apart::Apart>,
    /// How many times one was asked for.
    requests: u64,
    /// The conversation shown, by the session's count of them.
    conversation: u64,
    /// It is another since the last [`Self::leave_others`].
    turned: bool,
    /// The items are older pages: they don't tell what is there now.
    older: bool,
    /// The file the panes were last told of ([`Self::name_panes`]).
    named: Option<PathBuf>,
    /// See [`Self::take_news`].
    news: bool,
    /// Which of them the project's library has.
    pub kept: Kept,
}

/// The last version `items` have of each surface whose id `wanted` says, as
/// the agent wrote it. Closed, it is the one before that.
pub fn latest(items: &[Item], wanted: impl Fn(&str) -> bool) -> HashMap<String, Snapshot> {
    let mut found = HashMap::new();
    for item in items.iter().rev() {
        let details = match item {
            Item::Tool { name, details, .. } if name == genui::TOOL => details,
            Item::Custom { kind, details, .. } if kind == genui::EVENT_MESSAGE => details,
            _ => continue,
        };
        let id = details["id"].as_str().unwrap_or_default();
        if details["closed"] == true || found.contains_key(id) || !wanted(id) {
            continue;
        }
        if let Some(snapshot) = genui::snapshot(details) {
            found.insert(snapshot.id.clone(), snapshot);
        }
    }
    found
}

/// Whether `item` carries a surface version (or will).
fn is_surface(item: &Item) -> bool {
    match item {
        Item::Tool { name, .. } => name == genui::TOOL,
        Item::Custom { kind, .. } => kind == genui::EVENT_MESSAGE,
        _ => false,
    }
}

fn tool_title(args: &serde_json::Value, snapshot: Option<&Snapshot>, cx: &App) -> String {
    if let Some(title) = snapshot
        .map(|s| s.title.as_str())
        .or(args["title"].as_str())
        .filter(|t| !t.is_empty())
    {
        return title.to_string();
    }
    match args["kind"].as_str().unwrap_or_default() {
        "html" => language::text(cx, "genui.panel.title.html"),
        kind => panel::default_title(kind, cx),
    }
}

impl GenUi {
    /// Follow the transcript after items `from..` changed (`reset`: it was
    /// replaced). Cheap when none of them is a surface.
    pub fn sync(&mut self, items: &[Item], from: usize, reset: bool, cx: &mut App) {
        if !reset && !items.get(from..).unwrap_or_default().iter().any(is_surface) {
            return;
        }
        self.news = true;
        // The surfaces about to go or change kind take their edits along.
        self.note_edits(cx);
        self.leave_diagrams(cx);
        // Each id's latest version and live card, in conversation order.
        let mut latest: HashMap<String, Snapshot> = HashMap::new();
        let mut homes: HashMap<String, usize> = HashMap::new();
        self.closed.clear();
        let mut anew: HashSet<String> = HashSet::new();
        for (ix, item) in items.iter().enumerate() {
            let (snapshot, args, inserted) = match item {
                Item::Tool {
                    name,
                    details,
                    args,
                    ..
                } if name == genui::TOOL => (genui::snapshot(details), Some(args), false),
                // A template the user inserted lives at its message.
                Item::Custom { kind, details, .. } if kind == genui::EVENT_MESSAGE => {
                    (genui::snapshot(details), None, details["inserted"] == true)
                }
                _ => continue,
            };
            if let Some(snapshot) = snapshot.as_ref().filter(|_| inserted) {
                homes.insert(snapshot.id.clone(), ix);
            }
            if let Some(args) = args {
                let id = snapshot.as_ref().map(|s| s.id.clone()).or_else(|| {
                    args["id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .map(str::to_string)
                });
                if let Some(id) = id {
                    homes.insert(id, ix);
                }
            }
            if let Some(snapshot) = snapshot {
                if snapshot.closed {
                    self.closed.insert(ix);
                    anew.insert(snapshot.id.clone());
                }
                latest.insert(snapshot.id.clone(), snapshot);
            }
        }
        self.homes = homes.into_iter().map(|(id, ix)| (ix, id)).collect();
        // One in its own window stays there until the agent closes it: the
        // part of the conversation that is loaded may not have it.
        if self.older {
            latest.retain(|id, _| !self.is_apart(id));
        } else {
            let ended = latest.values().filter(|snapshot| snapshot.closed);
            self.ended = ended.map(|snapshot| snapshot.id.clone()).collect();
            self.anew = anew;
        }
        let gone: Vec<String> = self
            .surfaces
            .keys()
            .filter(|id| match latest.get(*id) {
                Some(snapshot) => snapshot.closed,
                None => !self.is_apart(id),
            })
            .cloned()
            .collect();
        for id in gone {
            self.drop_apart(&id, cx);
            if let Some(view) = self.surfaces.remove(&id) {
                self.subscriptions.remove(&view.entity_id());
            }
        }
        for (id, snapshot) in latest {
            if snapshot.closed {
                self.closed_with(&id, cx);
                // Its record stays, with the last one before that.
                if !self.older && self.kept.follows(&id) {
                    let last = self::latest(items, |other| other == id);
                    last.values().for_each(|last| self.kept.follow(last));
                }
                continue;
            }
            if !self.older {
                self.kept.follow(&snapshot);
            }
            match self.surfaces.get(&id) {
                Some(surface) if surface.fits(&snapshot.kind, cx) => {
                    if surface.set_snapshot(&snapshot, reset, cx) {
                        self.unsent.owe(&id);
                    } else if self.unsent.took.contains_key(&id) {
                        // A diagram whose changes the agent may have now.
                        self.edited(id);
                    }
                }
                _ => {
                    if let Some(old) = self.surfaces.remove(&id) {
                        self.subscriptions.remove(&old.entity_id());
                    }
                    let surface = Surface::new(&snapshot, cx);
                    surface.set_env(self.root.as_deref(), self.pins.contains(&id), cx);
                    self.kept.meet(&id);
                    self.kept.ask(&id);
                    surface.set_kept(self.kept.has(&id), cx);
                    if let Surface::Panel(view) = &surface {
                        let env = self.live.clone();
                        view.update(cx, |view, cx| view.attach(env, cx));
                    }
                    self.fresh.push(surface.clone());
                    self.unsent.owe(&id);
                    self.surfaces.insert(id.clone(), surface);
                    self.renew_apart(&id, cx);
                }
            }
        }
        if self
            .expanded
            .as_ref()
            .is_some_and(|id| self.surface(id).is_none())
        {
            self.expanded = None;
        }
    }

    /// Whether the items the next [`Self::sync`] reads are older pages.
    pub fn set_older(&mut self, older: bool) {
        if std::mem::replace(&mut self.older, older) && !older {
            // What was left meanwhile in the library is for now.
            self.kept.ask_all();
        }
    }

    /// The agent's surfaces there are, by their ids.
    pub fn ids(&self) -> impl Iterator<Item = &String> {
        self.surfaces.keys()
    }

    /// What the library has changed: each one's button says it.
    pub fn tell_kept(&self, cx: &mut App) {
        for (id, surface) in self.surfaces.iter().chain(&self.mermaid) {
            surface.set_kept(self.kept.has(id), cx);
        }
    }

    /// The surface `id`: the agent's, or one of the app's own.
    pub fn surface(&self, id: &str) -> Option<&Surface> {
        match id {
            TODO_SURFACE => self.todo.as_ref(),
            TODO_BOARD => self.todo_board.as_ref(),
            _ => self.surfaces.get(id).or_else(|| self.mermaid.get(id)),
        }
    }

    fn panels(&self) -> impl Iterator<Item = &Entity<PanelView>> {
        self.surfaces
            .values()
            .chain(&self.todo)
            .chain(&self.todo_board)
            .filter_map(|surface| match surface {
                Surface::Panel(view) => Some(view),
                _ => None,
            })
    }

    /// Whether a live panel (or a kanban card's subagent) shows `source`:
    /// the conversation builds its data only then.
    pub fn wants(&self, source: Source, cx: &App) -> bool {
        self.panels().any(|view| view.read(cx).wants(source))
    }

    /// `source`'s latest data; the panels showing it follow when it changed.
    pub fn feed(&mut self, source: Source, data: serde_json::Value, cx: &mut App) {
        {
            let mut env = self.live.borrow_mut();
            if env.feeds.get(&source) == Some(&data) {
                return;
            }
            env.feeds.insert(source, data);
        }
        let views: Vec<Entity<PanelView>> = self.panels().cloned().collect();
        for view in views {
            view.update(cx, |view, cx| {
                if view.wants(source) {
                    view.feed(source, cx);
                }
            });
        }
    }

    /// The Todos island's "Show as checklist": the agent's todo list,
    /// live and read-only, in place of the conversation (in its own window
    /// or its pane when it is there).
    pub fn show_todo(&mut self, cx: &mut App) {
        if self.bring_forward(TODO_SURFACE, cx) {
            return;
        }
        self.open_todo(cx);
        self.set_expanded(Some(TODO_SURFACE.to_string()), cx);
    }

    fn open_todo(&mut self, cx: &mut App) {
        if self.todo.is_none() {
            let view = cx.new(|cx| PanelView::todo_list(TODO_SURFACE, cx));
            self.todo = Some(self.own(view, cx));
        }
    }

    /// The Todos island's "Show as board": the agent's todo list as a
    /// board, live and read-only, pinned to the side panel (in front when
    /// it was pinned already) of the conversation saved at `session`. One
    /// in its own window or in a pane comes forward there. Whether it is at the side.
    pub fn show_todo_board(&mut self, session: Option<&Path>, cx: &mut App) -> bool {
        if self.bring_forward(TODO_BOARD, cx) {
            return false;
        }
        self.open_todo_board(cx);
        self.pin(TODO_BOARD, true, session, cx);
        true
    }

    fn open_todo_board(&mut self, cx: &mut App) {
        if self.todo_board.is_none() {
            let view = cx.new(|cx| PanelView::todo_board(TODO_BOARD, cx));
            self.todo_board = Some(self.own(view, cx));
        }
    }

    /// The Mermaid block `id` of an answer as a surface, for who takes it to
    /// its place at once.
    pub fn open_mermaid(&mut self, id: &str, source: &str, cx: &mut App) -> Surface {
        if let Some(open) = self.mermaid.get(id) {
            return open.clone();
        }
        // Not joined to the live data: nothing of it changes.
        let view = cx.new(|cx| PanelView::mermaid(id.to_string(), source, cx));
        let surface = Surface::Panel(view);
        self.fresh.push(surface.clone());
        surface.set_env(self.root.as_deref(), false, cx);
        surface.set_kept(self.kept.has(id), cx);
        self.mermaid.insert(id.to_string(), surface.clone());
        surface
    }

    /// `id` left the place it was in: a diagram is only in its answer again.
    fn drop_returned(&mut self, id: &str) {
        if self.is_apart(id) {
            return;
        }
        if let Some(surface) = self.mermaid.remove(id) {
            self.subscriptions.remove(&surface.entity_id());
        }
    }

    /// Where the diagram `id` of an answer went, for its row there.
    pub fn render_away(&self, id: &str, title: &str, cx: &App) -> Option<AnyElement> {
        let surface = self.mermaid.get(id).filter(|_| self.is_apart(id))?;
        let row = view::apart_row(surface.clone(), title, self.in_pane(id), cx);
        Some(row)
    }

    /// One of the app's own surfaces, joined to the conversation's live data.
    fn own(&mut self, view: Entity<PanelView>, cx: &mut App) -> Surface {
        let env = self.live.clone();
        view.update(cx, |view, cx| view.attach(env, cx));
        let surface = Surface::Panel(view);
        self.fresh.push(surface.clone());
        surface
    }

    /// The extension's answer to a surface's sent edits (its
    /// [`genui::OUTCOME_WIDGET`] line). A template that couldn't be
    /// inserted has no surface to tell: its error comes back.
    pub fn outcome(&mut self, line: &str, cx: &mut App) -> Option<String> {
        let outcome = genui::outcome(line)?;
        if self.inserting.remove(&outcome.id) {
            return outcome.result.err();
        }
        if let Some(surface) = self.surfaces.get(&outcome.id) {
            surface.outcome(&outcome, cx);
        }
        None
    }

    /// The conversation's folder (it can change when the tab moves to a
    /// worktree): code refs resolve, files save, and live git sources and
    /// commands run against it.
    pub fn set_root(&mut self, root: &Path, cx: &mut App) {
        if self.root.as_deref() == Some(root) {
            return;
        }
        self.root = Some(root.to_path_buf());
        self.live.borrow_mut().workspace = Some(root.to_path_buf());
        for (id, surface) in &self.surfaces {
            surface.set_env(self.root.as_deref(), self.pins.contains(id), cx);
        }
    }

    /// Pin `id` to the side panel and show it there (`false`: unpin), and
    /// remember it for the conversation saved at `session`.
    pub fn pin(&mut self, id: &str, on: bool, session: Option<&Path>, cx: &mut App) {
        // Next to the ones kept there, when they weren't read yet.
        self.restore_pins(session, cx);
        let had = self.pins.iter().any(|p| p == id);
        if on {
            if !had {
                self.pins.push(id.to_string());
            }
            self.pinned_shown = Some(id.to_string());
            // Drawn in one place at a time: it leaves the conversation's.
            if self.expanded.as_deref() == Some(id) {
                self.set_expanded(None, cx);
            }
        } else {
            self.pins.retain(|p| p != id);
            if self.pinned_shown.as_deref() == Some(id) {
                self.pinned_shown = self.pins.last().cloned();
            }
        }
        if let Some(surface) = self.surface(id) {
            surface.set_env(self.root.as_deref(), on, cx);
        }
        if had != on {
            self.save_pins(session, cx);
        }
    }

    fn save_pins(&mut self, session: Option<&Path>, cx: &App) {
        let (Some(dir), Some(session)) = (store::dir(cx), session) else {
            return;
        };
        self.pins_for = Some(session.to_path_buf());
        if let Err(error) = store::set_pins(&dir, session, &self.pins) {
            eprintln!("gentle-shell-gpui: could not save pinned surfaces: {error}");
        }
    }

    /// Pin again what was pinned in the conversation saved at `session`,
    /// once per session file. Pins made before the conversation had a file
    /// are kept (and saved with it); another conversation's are dropped.
    pub fn restore_pins(&mut self, session: Option<&Path>, cx: &mut App) {
        let Some(session) = session else { return };
        if self.pins_for.as_deref() == Some(session) {
            return;
        }
        // The same conversation, though its path can be spelled in another
        // way (a WSL launch): a session file's name is unique.
        let read = self.pins_read.take();
        let same = |(from, _): &(PathBuf, _)| from.file_name() == session.file_name();
        let unsaved = read.as_ref().map_or(self.pins_for.is_none(), same);
        self.pins_for = Some(session.to_path_buf());
        let Some(dir) = store::dir(cx) else { return };
        let kept = store::pins(&dir, session);
        let first = read.filter(same);
        let read = first
            .as_ref()
            .map(|(_, ids)| ids.clone())
            .unwrap_or_default();
        self.pins_read = first.or_else(|| Some((session.to_path_buf(), kept.clone())));
        let before = std::mem::replace(&mut self.pins, kept.clone());
        let shown = self.pinned_shown.take();
        if unsaved {
            self.pins
                .retain(|id| before.contains(id) || !read.contains(id));
            for id in before {
                if !read.contains(&id) && !self.pins.contains(&id) {
                    self.pins.push(id);
                }
            }
            if self.pins != kept {
                self.save_pins(Some(session), cx);
            }
            self.pinned_shown = shown.filter(|id| self.pins.contains(id));
        }
        self.show_pins(cx);
    }

    /// The server named `session` as the conversation's file: what was pinned
    /// or unpinned while the tab started is kept with it, whatever path the
    /// launch had.
    pub fn settle_pins(&mut self, session: Option<&Path>, cx: &mut App) {
        self.restore_pins(session, cx);
        if session.is_some() {
            self.pins_read = None;
        }
    }

    /// Show the pins kept for the conversation saved at `session` along with
    /// it, while its tab starts. The server can name another path for it, so
    /// [`Self::settle_pins`] still has the last word.
    pub fn preload_pins(&mut self, session: &Path, cx: &mut App) {
        let Some(dir) = store::dir(cx).filter(|_| self.pins_for.is_none()) else {
            return;
        };
        let read = store::pins(&dir, session);
        for id in &read {
            if !self.pins.contains(id) {
                self.pins.push(id.clone());
            }
        }
        self.pins_read = Some((session.to_path_buf(), read));
        self.show_pins(cx);
    }

    /// The pins changed as a whole: the side panel shows the last one, unless
    /// it shows one already.
    fn show_pins(&mut self, cx: &mut App) {
        if self.pinned_shown.is_none() {
            self.pinned_shown = self.pins.last().cloned();
        }
        for (id, surface) in &self.surfaces {
            surface.set_env(self.root.as_deref(), self.pins.contains(id), cx);
        }
        // The app's own board isn't in the transcript: its pin brings it back.
        let board = self.pins.iter().any(|id| id == TODO_BOARD);
        if board {
            self.open_todo_board(cx);
        }
        if let Some(surface) = &self.todo_board {
            surface.set_env(self.root.as_deref(), board, cx);
        }
    }

    /// The surface `id`, when a panel draws it.
    #[cfg(test)]
    pub fn panel(&self, id: &str) -> Option<&Entity<PanelView>> {
        match self.surface(id)? {
            Surface::Panel(view) => Some(view),
            _ => None,
        }
    }

    /// The surface `id`, when it is a page.
    #[cfg(test)]
    pub fn page(&self, id: &str) -> Option<&Entity<HtmlView>> {
        match self.surface(id)? {
            Surface::Html(view) => Some(view),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn emit(&self, id: &str, event: DiagramEvent, cx: &mut App) {
        self.surface(id).expect(id).emit(event, cx);
    }

    /// The ids pinned to the side panel, in pin order.
    #[cfg(test)]
    pub fn pins(&self) -> &[String] {
        &self.pins
    }

    /// The pinned surface `id`, unless it is drawn somewhere else: then the
    /// side panel leaves it out, and its pin is only remembered.
    fn at_side(&self, id: &str) -> Option<&Surface> {
        self.surface(id).filter(|_| !self.is_apart(id))
    }

    /// How many surfaces the side panel has a tab for.
    pub fn pinned_count(&self) -> usize {
        let at_side = |id: &&String| self.at_side(id).is_some();
        self.pins.iter().filter(at_side).count()
    }

    /// Where the side panel goes this frame. One that has room again, has
    /// nothing left or gave way to an expanded surface won't be open the
    /// next time it folds.
    pub fn place_pinned(&mut self, rem_size: Pixels) -> Place {
        let folds = pinned::folds(self.row_width.get(), rem_size);
        self.pinned_open &= folds && self.expanded.is_none() && self.pinned_count() > 0;
        match (folds, self.pinned_open) {
            (false, _) => Place::Beside,
            (true, false) => Place::Folded,
            (true, true) => Place::Over,
        }
    }

    /// Open the folded side panel over the conversation, or fold it. It
    /// changes nothing where the panel has its room ([`Self::place_pinned`]).
    pub fn set_pinned_open(&mut self, open: bool) {
        self.pinned_open = open;
    }

    pub fn pinned_open(&self) -> bool {
        self.pinned_open
    }

    /// Whether the side panel's shown surface has the keyboard.
    pub fn pinned_has_focus(&self, window: &Window, cx: &App) -> bool {
        let shown = self.pinned_shown.as_ref().or(self.pins.last());
        shown
            .and_then(|id| self.at_side(id))
            .is_some_and(|surface| surface.has_focus(window, cx))
    }

    /// Whether the keyboard is on something `place` keeps out of sight: the
    /// folded panel's surface, or the button where there is none.
    pub fn pinned_lost_focus(&self, place: Place, window: &Window, cx: &App) -> bool {
        let button = place != Place::Beside && self.expanded.is_none() && self.pinned_count() > 0;
        if button {
            place == Place::Folded && self.pinned_has_focus(window, cx)
        } else {
            self.toggle_focused(window)
        }
    }

    /// Whether the keyboard is on the button that opens the side panel.
    pub fn toggle_focused(&self, window: &Window) -> bool {
        let focus = self.pinned_focus.as_ref();
        focus.is_some_and(|focus| focus.is_focused(window))
    }

    /// The button that opens the folded side panel ([`pinned::toggle`]).
    pub fn pinned_toggle(&mut self, cx: &mut App) -> Stateful<Div> {
        let focus = self
            .pinned_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        pinned::toggle(self.pinned_count(), self.pinned_open, &focus, cx)
    }

    /// Whether the pinned surface `id` is in the side panel now: a view is
    /// drawn in one place, and the expanded one isn't here.
    fn in_side_panel(&self, id: &str) -> bool {
        self.expanded.as_deref() != Some(id)
    }

    /// The side panel with the pinned surfaces (tabs when there are
    /// several); `None` when there is none to show in it.
    pub fn render_pinned(
        &self,
        owner: EntityId,
        place: Place,
        rem_size: Pixels,
        cx: &App,
    ) -> Option<Stateful<Div>> {
        let pinned: Vec<(String, Surface, String)> = self
            .pins
            .iter()
            .filter(|id| self.in_side_panel(id))
            .filter_map(|id| {
                let surface = self.at_side(id)?;
                Some((id.clone(), surface.clone(), surface.title(cx)))
            })
            .collect();
        if pinned.is_empty() {
            return None;
        }
        let shown = self
            .pinned_shown
            .as_ref()
            .filter(|id| pinned.iter().any(|(p, ..)| p == *id))
            .or_else(|| pinned.last().map(|(id, ..)| id))
            .cloned()
            .unwrap_or_default();
        Some(pinned::panel(
            &pinned,
            &shown,
            pinned::Frame {
                owner,
                place,
                shared: self.session_width.clone(),
                row: self.row_width.get(),
                rem_size,
            },
            cx,
        ))
    }

    /// Measures the session's row, whose width the side panel shares with
    /// the conversation once the task list's column has its `column`; a panel
    /// drawn for another width is drawn again.
    pub fn measure_session(&self, owner: EntityId, column: Pixels, cx: &App) -> impl IntoElement {
        let (width, row) = (self.session_width.clone(), self.row_width.clone());
        let pinned = !self.pins.is_empty();
        let chosen = pinned::chosen(cx).is_some();
        canvas(
            move |bounds, window, _| {
                let (now, rem) = (bounds.size.width, window.rem_size());
                let shared = (now - column).max(px(0.));
                let shares = width.replace(shared) != shared && chosen;
                let was = row.replace(now);
                let folds = pinned::folds(was, rem) || pinned::folds(now, rem);
                if pinned && (shares || (was != now && folds)) {
                    window.on_next_frame(move |_, cx| cx.notify(owner));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// Open the templates manager (`view`, whose events `subscription`
    /// follows); `None` closes it.
    pub fn set_templates(&mut self, manager: Option<(Entity<TemplatesView>, Subscription)>) {
        self.templates = manager;
    }

    /// The templates manager over the top of the conversation, while open.
    /// `cover` goes in its island (see `LiveSlots::cover`).
    pub fn render_templates(&self, cover: impl IntoElement, cx: &App) -> Option<AnyElement> {
        let view = self.templates()?.clone();
        Some(
            div()
                .absolute()
                .top_4()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    crate::shared::ui::island(cx)
                        .w(rems(440. / 16.))
                        .p_3()
                        .child(view)
                        .child(cover),
                )
                .into_any_element(),
        )
    }

    pub fn templates(&self) -> Option<&Entity<TemplatesView>> {
        self.templates.as_ref().map(|(view, _)| view)
    }

    /// `/gentle-ui:event {"op":"insert", …}` for `template`; its outcome is
    /// awaited by [`Self::outcome`].
    pub fn insert_command(&mut self, template: &genui::template::Template) -> String {
        self.inserting.insert(genui::template::stem(&template.name));
        template.insert_command()
    }

    /// Surfaces created since the last call, for the conversation to
    /// subscribe to (and hand back with [`Self::keep`]).
    pub fn take_fresh(&mut self) -> Vec<Surface> {
        std::mem::take(&mut self.fresh)
    }

    pub fn keep(&mut self, view: EntityId, subscription: Subscription) {
        self.subscriptions.insert(view, subscription);
    }

    /// Show `id` in place of the conversation (`None`: back to it).
    pub fn set_expanded(&mut self, id: Option<String>, cx: &mut App) {
        for (key, surface) in &self.surfaces {
            let apart = self.is_apart(key);
            // Its pane or its window tells it.
            if !apart {
                surface.set_obscured(self.obscured, cx);
            }
            surface.set_expanded(id.as_ref() == Some(key) || apart, cx);
        }
        for (own, surface) in [(TODO_SURFACE, &self.todo), (TODO_BOARD, &self.todo_board)] {
            if let Some(surface) = surface {
                surface.set_obscured(self.obscured, cx);
                let on = id.as_deref() == Some(own) || self.is_apart(own);
                surface.set_expanded(on, cx);
            }
        }
        self.expanded = id.filter(|id| self.surface(id).is_some());
    }

    pub fn expanded(&self) -> Option<Surface> {
        self.surface(self.expanded.as_ref()?).cloned()
    }

    /// Esc in the session: back to the conversation when a surface is
    /// expanded and doesn't have the keyboard (one that has it collapses on
    /// its own Esc). Whether it collapsed one.
    pub fn collapse_on_escape(&mut self, window: &Window, cx: &mut App) -> bool {
        match self.expanded() {
            Some(surface) if !surface.has_focus(window, cx) => {
                self.set_expanded(None, cx);
                true
            }
            _ => false,
        }
    }

    /// Something is drawn over the conversation (a menu over the expanded
    /// surface) or it isn't on screen: native web views hide.
    pub fn set_obscured(&mut self, obscured: bool, cx: &mut App) {
        if self.obscured != obscured {
            self.obscured = obscured;
            if let Some(surface) = self.expanded() {
                surface.set_obscured(obscured, cx);
            }
        }
    }

    /// What a `gentle_ui` tool item shows: the live surface, or a row for
    /// a version still arriving, failed, closed or superseded.
    pub fn render_tool(&self, ix: usize, item: &Item, cx: &App) -> AnyElement {
        let Item::Tool {
            args,
            status,
            output,
            details,
            ..
        } = item
        else {
            return div().into_any_element();
        };
        let snapshot = genui::snapshot(details);
        let title = tool_title(args, snapshot.as_ref(), cx);
        match status {
            // A review that waits for the user's decisions shows while the
            // call runs (its partial result carries the surface).
            ToolStatus::Running if snapshot.is_none() => return view::drawing_card(&title, cx),
            ToolStatus::Running => {}
            ToolStatus::Failed => return view::failed_card(&title, output),
            ToolStatus::Done => {}
        }
        if self.closed.contains(&ix) {
            return view::superseded_row(&title, 0, true, cx);
        }
        match self.render_home(ix, &title, cx) {
            Some(live) => live,
            None => view::superseded_row(&title, snapshot.map_or(0, |s| s.version), false, cx),
        }
    }

    /// The live surface whose card is drawn at item `ix`, or where it went
    /// (its own window, a pane, expanded, pinned).
    fn render_home(&self, ix: usize, title: &str, cx: &App) -> Option<AnyElement> {
        let id = self.homes.get(&ix)?;
        let surface = self.surfaces.get(id)?;
        if self.is_apart(id) {
            return Some(view::apart_row(
                surface.clone(),
                title,
                self.in_pane(id),
                cx,
            ));
        }
        if self.expanded.as_ref() == Some(id) {
            return Some(view::expanded_row(surface.clone(), title, cx));
        }
        if self.pins.contains(id) {
            return Some(view::pinned_row(surface.clone(), title, cx));
        }
        Some(
            div()
                .w_full()
                .h(rems(surface.card_height(cx) / 16.))
                .child(
                    surface
                        .view()
                        .cached(StyleRefinement::default().size_full()),
                )
                .into_any_element(),
        )
    }

    /// A `gentle-ui.event` message: the user's sent edits, a docs request,
    /// or a template they inserted (whose live card is drawn here).
    pub fn render_event(&self, ix: usize, details: &serde_json::Value, cx: &App) -> AnyElement {
        let title = details["title"].as_str().unwrap_or_default();
        self.render_home(ix, title, cx)
            .unwrap_or_else(|| view::event_card(details, cx))
    }
}
