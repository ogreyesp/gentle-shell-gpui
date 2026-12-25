//! A surface in a pane of the workspace: the second place a surface away
//! from its conversation can be (`apart.rs`), drawn from the same live view.
//! The pane is never the agent's: closing it only brings the surface back,
//! and while the conversation isn't loaded it waits for it, saying so.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, v_flex};
use gpui_kit::*;

use super::{Surface, TODO_BOARD, TODO_SURFACE};
use crate::shared::button::ActionButton;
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
}

/// Run once the pane was closed, for the session to take the surface back.
pub type Left = Rc<dyn Fn(&mut App)>;

/// Whether `id` can be a surface's: the agent's (a slug), or one of the app's
/// own that has a pane.
pub fn is_surface_id(id: &str) -> bool {
    !id.is_empty() && (!id.contains(':') || [TODO_SURFACE, TODO_BOARD].contains(&id))
}

enum Shown {
    Live(Surface, Left),
    /// Its conversation isn't loaded in any tab.
    Waiting,
    /// It is, without the surface: that part of it isn't.
    Missing,
}

pub struct SurfacePane {
    id: String,
    /// The conversation's file; `None` until it has one, or on another
    /// machine: it can't be opened again.
    file: Option<PathBuf>,
    /// The session of this machine's server its agent ran in when last seen:
    /// it can run on there with no tab.
    served: Option<String>,
    /// What the surface was called when last seen.
    title: String,
    shown: Shown,
    focus: FocusHandle,
}

impl EventEmitter<SurfacePaneEvent> for SurfacePane {}

impl SurfacePane {
    /// A pane for the surface `id` of the conversation saved in `file`, which
    /// waits for it until it is given.
    pub fn new(
        id: String,
        file: Option<PathBuf>,
        served: Option<String>,
        title: String,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            id,
            file,
            served,
            title,
            shown: Shown::Waiting,
            focus: cx.focus_handle(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn file(&self) -> Option<&PathBuf> {
        self.file.as_ref()
    }

    pub fn served(&self) -> Option<&str> {
        self.served.as_deref()
    }

    pub fn serve(&mut self, served: Option<&str>) {
        self.served = served.map(str::to_string);
    }

    /// Whether it has no surface yet.
    pub fn waits(&self) -> bool {
        !matches!(self.shown, Shown::Live(..))
    }

    /// The pane is being closed: the surface goes back to its conversation.
    pub fn leave(&mut self, cx: &mut App) {
        if let Shown::Live(_, left) = self.set(Shown::Waiting, cx) {
            left(cx);
        }
    }

    /// The surface's own title, empty when it has none.
    pub fn own_title(&self, cx: &App) -> String {
        match &self.shown {
            Shown::Live(surface, _) => surface.title(cx),
            Shown::Waiting | Shown::Missing => self.title.clone(),
        }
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
        let surface = match &self.shown {
            Shown::Live(surface, _) => surface.focus(cx),
            Shown::Waiting | Shown::Missing => None,
        };
        surface.unwrap_or_else(|| self.focus.clone())
    }

    fn set(&mut self, shown: Shown, cx: &App) -> Shown {
        self.title = self.own_title(cx);
        std::mem::replace(&mut self.shown, shown)
    }

    fn change(&mut self, shown: Shown, cx: &mut Context<Self>) {
        self.set(shown, cx);
        cx.emit(SurfacePaneEvent::Changed);
        cx.notify();
    }

    /// Draw `surface` from now on; `left` tells its session of a close.
    pub(super) fn show(&mut self, surface: Surface, left: Left, cx: &mut Context<Self>) {
        self.change(Shown::Live(surface, left), cx);
    }

    /// The agent shows the surface as another kind.
    pub(super) fn renew(&mut self, surface: Surface, cx: &mut Context<Self>) {
        if let Shown::Live(_, left) = &self.shown {
            let left = left.clone();
            self.show(surface, left, cx);
        }
    }

    /// The conversation is saved in `file` now, and its agent runs in the
    /// session `served`.
    pub(super) fn saved_in(&mut self, file: Option<&Path>, served: Option<&str>) {
        self.file = file.map(Path::to_path_buf);
        self.serve(served);
    }

    /// The surface's conversation left its tab: the pane waits for it, unless
    /// it can't be opened again.
    pub(super) fn wait(&mut self, cx: &mut Context<Self>) {
        if self.file.is_none() {
            return self.gone(cx);
        }
        self.change(Shown::Waiting, cx);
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
            Shown::Waiting | Shown::Missing => self.render_note(cx),
        };
        div()
            .size_full()
            .p_2()
            .track_focus(&self.focus)
            // Enter is the note's button.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.waits() && event.keystroke.key == "enter" && this.focus.is_focused(window) {
                    cx.emit(SurfacePaneEvent::Open);
                    cx.stop_propagation();
                }
            }))
            .child(shown)
    }
}
