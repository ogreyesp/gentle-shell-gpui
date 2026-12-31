//! A surface in a pane of the workspace: the second place a surface away
//! from its conversation can be (`apart.rs`), drawn from the same live view.
//! The pane is never the agent's: closing it only brings the surface back,
//! and while the conversation isn't loaded it shows what the project's
//! library keeps of it (`saved.rs`), else it waits for it, saying so. One
//! opened from the library can be in a window of its own instead.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gentle_core::tabular::Plain;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::saved::Saved;
use super::{HtmlView, MERMAID, Surface, TODO_BOARD, TODO_SURFACE};
use crate::features::artifacts::store::{Changed, Writer};
use crate::shared::button::ActionButton;
use crate::shared::pane::Seat;
use crate::shared::{language, ui};

/// What a surface's pane asks of the workspace.
pub enum SurfacePaneEvent {
    /// The surface is somewhere else now, or closed: the pane goes.
    Gone,
    /// Show the pane, wherever it is.
    Reveal,
    /// It shows something else: its title, and what takes the keyboard.
    Changed,
    /// Show the surface's conversation, open again if it was closed.
    Open,
    /// The library's goes to a window of its own, or to a pane.
    ToWindow,
    ToPane,
    /// Open these rows of the library's in the viewer of tables.
    Table(Plain),
    /// Open this page in the in-app browser (the user confirmed).
    Web(String),
    /// Tell the user, where the surface is (`Err`: it wasn't done).
    Say(Result<String, String>),
}

/// Run once the pane was closed, for the session to take the surface back.
pub type Left = Rc<dyn Fn(&mut App)>;

/// Where the last pane of a surface was: the workspace writes it as that pane
/// goes, for the next one when it only went to a window.
pub(super) type LastSeat = Rc<RefCell<Option<Seat>>>;

/// Whether `id` can be a surface's: the agent's (a slug), or one of the app's
/// own that has a pane.
pub fn is_surface_id(id: &str) -> bool {
    let own = [TODO_SURFACE, TODO_BOARD].contains(&id) || id.starts_with(MERMAID);
    !id.is_empty() && (!id.contains(':') || own)
}

pub(super) enum Shown {
    Live(Surface, Left),
    /// What the library keeps of it.
    Saved(Box<Saved>),
    /// Its conversation isn't loaded in any tab.
    Waiting,
    /// It is, without the surface: that part of it isn't.
    Missing,
}

pub struct SurfacePane {
    pub(super) id: String,
    /// The project's, once its pane has a place: its library's.
    pub(super) folder: Option<PathBuf>,
    /// The conversation's file; `None` until it has one: it can't be opened
    /// again.
    pub(super) file: Option<PathBuf>,
    /// The key of the machine that has it, when it isn't this one: it isn't
    /// opened from here.
    pub(super) machine: Option<String>,
    /// What the surface was called when last seen.
    pub(super) title: String,
    /// It is in a window of its own.
    pub(super) in_window: bool,
    pub(super) shown: Shown,
    /// The library is to have it, once this has written it: nothing is said
    /// until it is read.
    pub(super) expected: Option<Writer>,
    pub(super) seat: LastSeat,
    focus: FocusHandle,
    _changes: Subscription,
}

impl EventEmitter<SurfacePaneEvent> for SurfacePane {}

impl SurfacePane {
    /// A pane for the surface `id` of the conversation saved in `file`, which
    /// waits for it until it is given.
    pub fn new(id: String, file: Option<PathBuf>, title: String, cx: &mut Context<Self>) -> Self {
        Self {
            id,
            folder: None,
            file,
            machine: None,
            title,
            in_window: false,
            shown: Shown::Waiting,
            expected: None,
            seat: LastSeat::default(),
            focus: cx.focus_handle(),
            _changes: cx.observe_global::<Changed>(Self::read_again),
        }
    }

    /// The project it is of.
    pub fn set_folder(&mut self, folder: PathBuf) {
        self.folder = Some(folder);
    }

    /// Its conversation is in the machine with this key.
    pub fn set_machine(&mut self, machine: Option<String>) {
        self.machine = machine;
    }

    pub fn folder(&self) -> Option<&PathBuf> {
        self.folder.as_ref()
    }

    pub fn seat(&self) -> &RefCell<Option<Seat>> {
        &self.seat
    }

    /// It goes to a window of its own, or to a pane.
    pub fn set_in_window(&mut self, in_window: bool, cx: &mut Context<Self>) {
        self.in_window = in_window;
        if let Some(surface) = self.surface().cloned() {
            surface.set_apart(true, !in_window, cx);
        }
    }

    fn surface(&self) -> Option<&Surface> {
        match &self.shown {
            Shown::Live(surface, _) => Some(surface),
            Shown::Saved(saved) => Some(&saved.surface),
            Shown::Waiting | Shown::Missing => None,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The conversation's file, to find it again: another machine's isn't,
    /// but for one the library has.
    pub fn file(&self) -> Option<&PathBuf> {
        let there = self.machine.is_none() || self.is_saved();
        self.file.as_ref().filter(|_| there)
    }

    /// The conversation's file and the machine that has it, when it isn't
    /// this one.
    pub fn elsewhere(&self) -> Option<(&Path, &str)> {
        self.file.as_deref().zip(self.machine.as_deref())
    }

    /// Whether it has no surface of its conversation yet.
    pub fn waits(&self) -> bool {
        !matches!(self.shown, Shown::Live(..))
    }

    /// Whether there is only a note to read in it.
    pub fn is_empty(&self) -> bool {
        self.surface().is_none() && self.expected.is_none()
    }

    /// The pane is being closed: the surface goes back to its conversation.
    pub fn leave(&mut self, cx: &mut App) {
        if let Shown::Live(_, left) = self.set(Shown::Waiting, cx) {
            left(cx);
        }
    }

    /// The surface's own title, empty when it has none.
    pub fn own_title(&self, cx: &App) -> String {
        let title = self.surface().map(|surface| surface.title(cx));
        let title = title.filter(|title| !title.is_empty() || !self.is_saved());
        title.unwrap_or_else(|| self.title.clone())
    }

    pub fn title(&self, cx: &App) -> SharedString {
        let title = self.own_title(cx);
        if title.is_empty() {
            return language::text(cx, "workspace.pane_kind.surface").into();
        }
        title.into()
    }

    /// The pane's own, around whatever it shows.
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// What takes the keyboard when the pane gets it.
    pub fn keyboard(&self, cx: &App) -> FocusHandle {
        let surface = self.surface().and_then(|surface| surface.focus(cx));
        surface.unwrap_or_else(|| self.focus.clone())
    }

    /// The page it shows, for the workspace to say what is over it: its
    /// native view is drawn above the pane, the cards and the screens.
    pub fn page(&self) -> Option<&Entity<HtmlView>> {
        match self.surface() {
            Some(Surface::Html(page)) => Some(page),
            _ => None,
        }
    }

    fn set(&mut self, shown: Shown, cx: &mut App) -> Shown {
        self.title = self.own_title(cx);
        // The conversation's page goes on without this pane, whose window can
        // close next and no longer knows of it: home before that.
        if self.in_window
            && let Shown::Live(Surface::Html(page), _) = &self.shown
        {
            let page = page.downgrade();
            cx.defer(move |cx| {
                let _ = page.update(cx, |page, cx| page.go_home(cx));
            });
        }
        std::mem::replace(&mut self.shown, shown)
    }

    pub(super) fn change(&mut self, shown: Shown, cx: &mut Context<Self>) {
        self.set(shown, cx);
        cx.emit(SurfacePaneEvent::Changed);
        cx.notify();
    }

    /// Draw `surface` from now on; `left` tells its session of a close.
    pub(super) fn show(&mut self, surface: Surface, left: Left, cx: &mut Context<Self>) {
        if self.in_window {
            surface.set_apart(true, false, cx);
        }
        self.change(Shown::Live(surface, left), cx);
    }

    /// The agent shows the surface as another kind.
    pub(super) fn renew(&mut self, surface: Surface, cx: &mut Context<Self>) {
        if let Shown::Live(_, left) = &self.shown {
            let left = left.clone();
            self.show(surface, left, cx);
        }
    }

    /// The conversation is saved in `file` now.
    pub(super) fn saved_in(&mut self, file: Option<&Path>) {
        self.file = file.map(Path::to_path_buf);
    }

    /// The surface's conversation left its tab: the pane shows what the
    /// `library` keeps of it, when it is there or this writes it, or waits
    /// for it, unless it can't be opened again.
    pub(super) fn wait(&mut self, library: Option<Writer>, cx: &mut Context<Self>) {
        if self.file.is_none() || (self.machine.is_some() && library.is_none()) {
            return self.gone(cx);
        }
        self.change(Shown::Waiting, cx);
        if library.is_some() {
            self.expected = library;
            self.read_again(cx);
        }
    }

    /// The conversation is loaded, and the surface isn't in it.
    pub(super) fn missing(&mut self, cx: &mut Context<Self>) {
        if matches!(self.shown, Shown::Waiting) {
            self.change(Shown::Missing, cx);
        }
    }

    /// No tab has the conversation any more.
    pub fn unloaded(&mut self, cx: &mut Context<Self>) {
        if matches!(self.shown, Shown::Missing) {
            self.change(Shown::Waiting, cx);
        }
    }

    /// The surface went on without it.
    pub(super) fn gone(&mut self, cx: &mut Context<Self>) {
        self.set(Shown::Waiting, cx);
        cx.emit(SurfacePaneEvent::Gone);
    }

    fn render_note(&self, cx: &mut Context<Self>) -> AnyElement {
        let (note, open) = match self.shown {
            Shown::Missing => ("genui.pane.missing", "genui.pane.go"),
            _ => ("genui.pane.waiting", "genui.pane.open"),
        };
        v_flex()
            .debug_selector(|| "surface-pane-note".into())
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_4()
            .text_center()
            .text_sm()
            .text_color(ui::muted())
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui::fg())
                    .child(self.title(cx)),
            )
            .child(language::text(cx, note))
            .child(
                ActionButton::new("surface-pane-open")
                    .debug_selector(|| "surface-pane-open".into())
                    .primary()
                    .small()
                    .icon(Icon::new(IconName::MessageSquare))
                    .label(language::text(cx, open))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SurfacePaneEvent::Open))),
            )
            .into_any_element()
    }
}

impl Render for SurfacePane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = match &self.shown {
            Shown::Live(surface, _) => surface.view().into_any_element(),
            Shown::Saved(saved) => self.render_saved(saved, cx),
            Shown::Waiting if self.expected.is_some() => div().into_any_element(),
            Shown::Waiting | Shown::Missing => self.render_note(cx),
        };
        div()
            .size_full()
            // Its window has its own.
            .when(!self.in_window, |d| d.p_2())
            .track_focus(&self.focus)
            // Enter is the note's button.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.is_empty()
                    && event.keystroke.key == "enter"
                    && this.focus.is_focused(window)
                {
                    cx.emit(SurfacePaneEvent::Open);
                    cx.stop_propagation();
                }
            }))
            .child(shown)
    }
}
