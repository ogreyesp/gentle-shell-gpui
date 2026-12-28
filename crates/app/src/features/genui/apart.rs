//! A surface away from its conversation: in a window of its own, for a
//! second monitor, or in a pane of the workspace (`pane.rs`). It is the same
//! live view the session owns, drawn there and nowhere else until that window
//! or pane closes ([`GenUi::came_back`], [`GenUi::left_pane`]). The session
//! opens it and hears its events as always; its host holds only the view.

use std::path::Path;

use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::InputState;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{TitleBar, WindowExt as _, v_flex};
use gpui_kit::*;

use super::form::TextField;
use super::pane::{Left, SurfacePane, SurfacePaneEvent};
use super::panel::Body;
use super::share::PAGE_WINDOWS;
use super::{DiagramView, GenUi, HtmlView, MERMAID, PanelView, Surface, TODO_BOARD, TODO_SURFACE};
use crate::features::workspace::{self, ClosePane, CloseTab};
use crate::shared::{language, themes, ui};

/// The window's size when the screen has room for it, its smallest, and how
/// far it opens from the main window's corner (px).
const SIZE: (f32, f32) = (960., 680.);
const MIN: (f32, f32) = (360., 280.);
const OFFSET: f32 = 48.;

/// Where a surface away from its conversation is.
enum Host {
    /// Its window opens.
    Opening,
    Window(AnyWindowHandle, WeakEntity<SurfaceWindow>),
    Pane(WeakEntity<SurfacePane>),
}

impl Host {
    /// The surface isn't there any more: the window or the pane goes.
    fn dismiss(&self, cx: &mut App) {
        match self {
            Self::Opening => {}
            Self::Window(window, _) => close(*window, cx),
            Self::Pane(pane) => {
                let _ = pane.update(cx, |pane, cx| pane.gone(cx));
            }
        }
    }
}

/// A surface that is in a window of its own, or in a pane.
pub(super) struct Apart {
    host: Host,
    /// Which request it was opened for: one called off and made again before
    /// its window came is another.
    request: u64,
    /// The conversation it was opened in ([`GenUi::turn_to`]).
    conversation: u64,
    /// It was expanded, and goes back to that.
    expanded: bool,
}

/// Where the window goes: beside the corner of the `main` one, inside
/// `screen`.
fn place(main: Bounds<Pixels>, screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = size(px(SIZE.0), px(SIZE.1)).min(&screen.size);
    let last = screen.bottom_right() - point(size.width, size.height);
    let at = (main.origin + point(px(OFFSET), px(OFFSET)))
        .min(&last)
        .max(&screen.origin);
    Bounds::new(at, size)
}

/// What a window has: a surface of a conversation, or one opened from the
/// project's library (`saved.rs`), as a pane has it.
enum Held {
    Surface(Surface),
    Pane(Entity<SurfacePane>),
}

impl Held {
    fn title(&self, cx: &App) -> String {
        match self {
            Self::Surface(surface) => surface.title(cx),
            Self::Pane(pane) => pane.read(cx).title(cx).to_string(),
        }
    }

    fn focus(&self, cx: &App) -> Option<FocusHandle> {
        match self {
            Self::Surface(surface) => surface.focus(cx),
            Self::Pane(pane) => Some(pane.read(cx).keyboard(cx)),
        }
    }

    fn page(&self, cx: &App) -> Option<Entity<HtmlView>> {
        match self {
            Self::Surface(Surface::Html(page)) => Some(page.clone()),
            Self::Surface(_) => None,
            Self::Pane(pane) => pane.read(cx).page().cloned(),
        }
    }

    fn view(&self) -> AnyView {
        match self {
            Self::Surface(surface) => surface.view(),
            Self::Pane(pane) => pane.clone().into(),
        }
    }

    /// See [`SurfacePane::unsaved`].
    fn unsaved(&self, cx: &App) -> bool {
        matches!(self, Self::Pane(pane) if pane.read(cx).unsaved(cx))
    }
}

/// Open `surface` in a window near `main`. `opened` runs as it is made,
/// before anything can close it; `closed` once it is gone, however it was
/// closed.
pub fn open(
    surface: Surface,
    main: &Window,
    opened: impl FnOnce(AnyWindowHandle, WeakEntity<SurfaceWindow>, &mut App) + 'static,
    closed: impl Fn(WindowId, &mut App) + 'static,
    cx: &mut App,
) -> Task<Result<()>> {
    open_held(Held::Surface(surface), main, opened, closed, cx)
}

/// The same for one of the project's library.
pub fn open_pane(
    pane: Entity<SurfacePane>,
    main: &Window,
    opened: impl FnOnce(AnyWindowHandle, &mut App) + 'static,
    closed: impl Fn(WindowId, &mut App) + 'static,
    cx: &mut App,
) -> Task<Result<()>> {
    let opened = |window: AnyWindowHandle, _, cx: &mut App| opened(window, cx);
    open_held(Held::Pane(pane), main, opened, closed, cx)
}

fn open_held(
    held: Held,
    main: &Window,
    opened: impl FnOnce(AnyWindowHandle, WeakEntity<SurfaceWindow>, &mut App) + 'static,
    closed: impl Fn(WindowId, &mut App) + 'static,
    cx: &mut App,
) -> Task<Result<()>> {
    let display = main.display(cx);
    let bounds = display.as_ref().map_or_else(
        || Bounds::centered(None, size(px(SIZE.0), px(SIZE.1)), cx),
        |display| place(main.bounds(), display.visible_bounds()),
    );
    let title = held.title(cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display.map(|display| display.id()),
        window_min_size: Some(size(px(MIN.0), px(MIN.1))),
        window_background: themes::window_background(),
        titlebar: Some(TitlebarOptions {
            title: Some(title.clone().into()),
            ..TitleBar::title_bar_options()
        }),
        app_id: Some("dev.gentle-shell.gpui".into()),
        #[cfg(target_os = "linux")]
        icon: crate::platform::icons::window_icon(),
        ..TitleBar::window_options()
    };
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title(&title);
        if let Some(focus) = held.focus(cx) {
            window.focus(&focus, cx);
        }
        let handle = window.window_handle();
        let id = handle.window_id();
        let pane = match &held {
            Held::Pane(pane) => Some(pane.downgrade()),
            Held::Surface(_) => None,
        };
        // However it is closed, it goes by [`close`].
        window.on_window_should_close(cx, move |window, cx| {
            let pane = pane.as_ref().and_then(WeakEntity::upgrade);
            if pane.is_some_and(|pane| pane.read(cx).unsaved(cx)) {
                ask_to_close(window, cx);
            } else {
                cx.spawn(async move |cx| cx.update(|cx| close(handle, cx)))
                    .detach();
            }
            false
        });
        ui::set_side_window(id, true, cx);
        let host = cx.new(|cx| {
            cx.on_release(move |_, cx| {
                ui::set_side_window(id, false, cx);
                closed(id, cx)
            })
            .detach();
            SurfaceWindow { held, title }
        });
        opened(handle, host.downgrade(), cx);
        host
    });
    cx.spawn(async move |_| opening.await.map(|_| ()))
}

/// The app's shortcuts and menu entries that act on the workspace: pressed
/// here, they run in the main window, which comes forward.
macro_rules! in_the_main_window {
    ($on:expr; $($action:ident),* $(,)?) => {
        $on$(.on_action(|action: &workspace::$action, _, cx| {
            let action = action.boxed_clone();
            cx.defer(move |cx| {
                if let Some(main) = ui::main_window(cx) {
                    let _ = main.update(cx, |_, window, cx| {
                        window.activate_window();
                        window.dispatch_action(action, cx);
                    });
                }
            });
        }))*
    };
}

/// The window's content. It never reads the session: an entity read while a
/// window draws takes that window as its own.
pub struct SurfaceWindow {
    held: Held,
    title: String,
}

/// Close this window, asking first when a form's answers would be lost.
fn ask_or_close(host: &Entity<SurfaceWindow>, window: &mut Window, cx: &mut App) {
    if host.read(cx).held.unsaved(cx) {
        ask_to_close(window, cx);
    } else {
        close(window.window_handle(), cx);
    }
}

fn ask_to_close(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let handle = window.window_handle();
    window.open_alert_dialog(cx, move |alert, _, cx| {
        alert
            .bg(ui::popover_bg())
            .title(language::text(cx, "genui.saved.close.title"))
            .description(language::text(cx, "genui.saved.close.note"))
            .ok_text(language::text(cx, "genui.saved.close.ok"))
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .on_ok(move |_, _, cx| {
                close(handle, cx);
                true
            })
    });
}

impl Render for SurfaceWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.held.title(cx);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let covered = !window.notifications(cx).is_empty()
            || window.has_active_dialog(cx)
            || window.has_active_sheet(cx);
        if let Some(page) = self.held.page(cx) {
            page.update(cx, |page, cx| page.set_obscured(covered, cx));
        }
        let (pane, tab) = (cx.entity(), cx.entity());
        let content = v_flex()
            .size_full()
            .bg(ui::screen_bg())
            // From a page, as in the main window.
            .capture_any_mouse_down(|_, window, _| {
                crate::features::browser::reclaim_keyboard(window)
            })
            .on_action(move |_: &ClosePane, window, cx| ask_or_close(&pane, window, cx))
            .on_action(move |_: &CloseTab, window, cx| ask_or_close(&tab, window, cx))
            .child(TitleBar::new().bg(gpui_kit::transparent_black()))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .pb_2()
                    .child(self.held.view()),
            );
        in_the_main_window!(content;
            NewTab, NewTerminalTab, NewCanvasTab, TilePane, SplitRight, SplitDown,
            ReopenClosed, ToggleFloatingTerminal, ToggleSidebar,
            NextTab, PrevTab, FocusNextPane, FocusPrevPane,
            ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5,
            ActivateTab6, ActivateTab7, ActivateTab8, ActivateTab9,
            NextWorkspace, PrevWorkspace, NextAgent, PrevAgent,
            GoToWorkspace1, GoToWorkspace2, GoToWorkspace3, GoToWorkspace4, GoToWorkspace5,
            GoToWorkspace6, GoToWorkspace7, GoToWorkspace8, GoToWorkspace9,
            FocusComposer, FocusFiles, FocusChanges,
            OpenPalette, OpenExplorer, OpenWorkspaces, OpenSessions, OpenSettings,
        )
    }
}

/// Close `window` once what runs now is over. A page in it goes home first,
/// with nothing drawn between.
pub fn close(window: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        let root = window.downcast::<gpui_kit::base::Root>();
        let host = root.and_then(|root| {
            let view = root.read(cx).ok()?.view().clone();
            view.downcast::<SurfaceWindow>().ok()
        });
        if let Some(page) = host.and_then(|host| host.read(cx).held.page(cx)) {
            page.update(cx, |page, cx| page.go_home(cx));
        }
        let _ = window.update(cx, |_, window, _| window.remove_window());
    });
}

impl GenUi {
    /// Whether `id` is in a window of its own (or on its way there), or in
    /// a pane.
    pub fn is_apart(&self, id: &str) -> bool {
        self.apart.contains_key(id)
    }

    pub fn in_pane(&self, id: &str) -> bool {
        let apart = self.apart.get(id);
        apart.is_some_and(|apart| matches!(apart.host, Host::Pane(_)))
    }

    /// Whether any surface is in a window, so the main one doesn't draw them
    /// all.
    pub fn any_window(&self) -> bool {
        self.apart.keys().any(|id| !self.in_pane(id))
    }

    /// The window `id` is in, once it is open.
    pub fn window_of(&self, id: &str) -> Option<AnyWindowHandle> {
        match &self.apart.get(id)?.host {
            Host::Window(window, _) => Some(*window),
            Host::Opening | Host::Pane(_) => None,
        }
    }

    /// Bring the window or the pane of `id` forward; whether it is in one.
    pub fn bring_forward(&self, id: &str, cx: &mut App) -> bool {
        let Some(apart) = self.apart.get(id) else {
            return false;
        };
        match &apart.host {
            Host::Opening => {}
            Host::Window(window, _) => {
                let window = *window;
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, _| window.activate_window());
                });
            }
            Host::Pane(pane) => {
                let _ = pane.update(cx, |_, cx| cx.emit(SurfacePaneEvent::Reveal));
            }
        }
        true
    }

    /// `id` leaves the places it is drawn in, the host it had included, for
    /// `host`.
    fn go_apart(&mut self, id: &str, host: Host, cx: &mut App) -> Option<Surface> {
        let surface = self.surface(id).cloned()?;
        self.requests += 1;
        let pane = matches!(host, Host::Pane(_));
        let was = self.apart.remove(id);
        // From one host to the other, it still goes back where it was first.
        let expanded = was.as_ref().map_or_else(
            || self.expanded.as_deref() == Some(id),
            |apart| apart.expanded,
        );
        if let Some(was) = was {
            was.host.dismiss(cx);
        }
        self.apart.insert(
            id.to_string(),
            Apart {
                host,
                request: self.requests,
                conversation: self.conversation,
                expanded,
            },
        );
        if self.expanded.as_deref() == Some(id) {
            self.set_expanded(None, cx);
        }
        surface.set_apart(true, pane, cx);
        Some(surface)
    }

    /// `id` goes to the window about to open. With the number of this
    /// request.
    pub fn take_apart(&mut self, id: &str, cx: &mut App) -> Option<(Surface, u64)> {
        if !self.surface(id)?.has_window() {
            return None;
        }
        let surface = self.go_apart(id, Host::Opening, cx)?;
        Some((surface, self.requests))
    }

    /// `id` goes to `pane`, which calls `left` when it is closed. Whether it
    /// is here.
    pub fn take_to_pane(
        &mut self,
        id: &str,
        pane: &Entity<SurfacePane>,
        left: Left,
        cx: &mut App,
    ) -> bool {
        let Some(surface) = self.go_apart(id, Host::Pane(pane.downgrade()), cx) else {
            return false;
        };
        pane.update(cx, |pane, cx| pane.show(surface, left, cx));
        true
    }

    /// Whether the window asked for with `request` hasn't been called off.
    pub fn awaits(&self, id: &str, request: u64) -> bool {
        self.apart
            .get(id)
            .is_some_and(|apart| apart.request == request)
    }

    /// The window of `id` is made: whether it is still wanted.
    pub fn opened(
        &mut self,
        id: &str,
        request: u64,
        window: AnyWindowHandle,
        host: WeakEntity<SurfaceWindow>,
    ) -> bool {
        let apart = self.apart.get_mut(id);
        let Some(apart) = apart.filter(|apart| apart.request == request) else {
            return false;
        };
        apart.host = Host::Window(window, host);
        true
    }

    /// The window `id` was in is gone (`None`: there was none yet, and none
    /// comes): the surface is drawn where it was again. Whether anything
    /// changed: another window can be the one it is in by now.
    pub fn came_back(&mut self, id: &str, window: Option<WindowId>, cx: &mut App) -> bool {
        let own = match self.apart.get(id).map(|apart| &apart.host) {
            None | Some(Host::Pane(_)) => return false,
            Some(Host::Opening) => None,
            Some(Host::Window(own, _)) => Some(own.window_id()),
        };
        if own != window {
            return false;
        }
        self.return_here(id, cx);
        true
    }

    /// `pane`, where `id` was, is closed (`None`: it goes now, asked from the
    /// conversation or its header). Whether it was there.
    pub fn left_pane(&mut self, id: &str, pane: Option<EntityId>, cx: &mut App) -> bool {
        let Some(Host::Pane(own)) = self.apart.get(id).map(|apart| &apart.host) else {
            return false;
        };
        match pane {
            Some(pane) if pane != own.entity_id() => return false,
            Some(_) => {}
            None => {
                let _ = own.update(cx, |own, cx| own.gone(cx));
            }
        }
        self.return_here(id, cx);
        true
    }

    fn return_here(&mut self, id: &str, cx: &mut App) {
        let expanded = self.apart.remove(id).is_some_and(|apart| apart.expanded);
        if let Some(surface) = self.surface(id) {
            surface.set_apart(false, false, cx);
        }
        let pinned = self.pins.iter().any(|pin| pin == id);
        if expanded && !pinned && self.expanded.is_none() {
            self.set_expanded(Some(id.to_string()), cx);
        } else if let Some(surface) = self.surface(id) {
            surface.set_expanded(false, cx);
        }
        self.drop_returned(id);
    }

    /// Close the window or the pane of `id`: the surface is gone.
    pub(super) fn drop_apart(&mut self, id: &str, cx: &mut App) {
        if let Some(apart) = self.apart.remove(id) {
            apart.host.dismiss(cx);
        }
        self.settle_back(id, cx);
    }

    /// The conversation of `id` leaves this tab: its window closes, and its
    /// pane waits for it.
    fn leave(&mut self, id: &str, cx: &mut App) {
        match self.apart.remove(id).map(|apart| apart.host) {
            Some(Host::Pane(pane)) => {
                let _ = pane.update(cx, |pane, cx| pane.wait(cx));
            }
            Some(host) => host.dismiss(cx),
            None => {}
        }
        self.settle_back(id, cx);
    }

    fn settle_back(&mut self, id: &str, cx: &mut App) {
        if let Some(surface) = self.surface(id) {
            surface.set_apart(false, false, cx);
            surface.set_expanded(false, cx);
            surface.let_go(cx);
        }
        self.drop_returned(id);
    }

    /// Every surface away leaves with its conversation, and the pages kept out
    /// of sight go: the session's tab is closed, or its folder changes.
    pub fn close_windows(&mut self, cx: &mut App) {
        // What a pane draws from now on starts from what is kept.
        self.save_edits(cx);
        for id in self.apart.keys().cloned().collect::<Vec<_>>() {
            self.leave(&id, cx);
        }
        self.let_pages_go(cx);
    }

    fn let_pages_go(&self, cx: &mut App) {
        for surface in self.surfaces.values() {
            surface.let_go(cx);
        }
    }

    /// The conversation is saved in `file`: its panes keep that.
    pub fn name_panes(&mut self, file: Option<&Path>, cx: &mut App) {
        self.news |= self.named.as_deref() != file;
        self.named = file.map(Path::to_path_buf);
        for apart in self.apart.values() {
            if let Host::Pane(pane) = &apart.host {
                let _ = pane.update(cx, |pane, _| pane.saved_in(file));
            }
        }
    }

    /// The conversation has something new that a pane may wait for.
    pub fn note_news(&mut self) {
        self.news = true;
    }

    /// Whether a pane that waits may find its surface here since the last
    /// call: the conversation, or a surface of it, came or went.
    pub fn take_news(&mut self) -> bool {
        std::mem::take(&mut self.news)
    }

    /// `pane` waits for a surface of this conversation, which is loaded: give
    /// it, or say why not. Closed by the agent, or in another place by now,
    /// the pane goes, but for one the library keeps that the agent closed.
    pub fn fill_pane(&mut self, pane: &Entity<SurfacePane>, left: Left, cx: &mut App) {
        let id = pane.read(cx).id().to_string();
        match id.as_str() {
            TODO_SURFACE => self.open_todo(cx),
            TODO_BOARD => self.open_todo_board(cx),
            _ => {}
        }
        let elsewhere = self.surface(&id).filter(|_| self.is_apart(&id)).cloned();
        if let Some(surface) = elsewhere {
            pane.update(cx, |pane, cx| pane.hand_over(&surface, cx));
        }
        if self.ended.contains(&id) && !self.is_apart(&id) && pane.read(cx).is_saved() {
            // The agent closed it, and the library keeps it.
            pane.update(cx, |pane, cx| pane.ended(cx));
        } else if self.bring_forward(&id, cx) || self.ended.contains(&id) {
            pane.update(cx, |pane, cx| pane.gone(cx));
        // An answer says the same in an older page: no later one changes it.
        } else if (!self.older || id.starts_with(MERMAID))
            && !self.take_to_pane(&id, pane, left, cx)
        {
            pane.update(cx, |pane, cx| pane.missing(cx));
        }
    }

    /// The session shows its conversation number `conversation` from now on.
    /// The windows and panes of another one's surfaces are left with the next
    /// [`Self::leave_others`].
    pub fn turn_to(&mut self, conversation: u64) {
        self.turned |= self.conversation != conversation;
        self.conversation = conversation;
    }

    pub fn leave_others(&mut self, cx: &mut App) {
        let now = self.conversation;
        let left = |(id, apart): (&String, &Apart)| (apart.conversation != now).then(|| id.clone());
        for id in self.apart.iter().filter_map(left).collect::<Vec<_>>() {
            self.leave(&id, cx);
        }
        if std::mem::take(&mut self.turned) {
            self.let_pages_go(cx);
        }
    }

    /// `id` has another view (the agent shows it as another kind): its
    /// window or its pane draws that one.
    pub(super) fn renew_apart(&mut self, id: &str, cx: &mut App) {
        if !self.is_apart(id) {
            return;
        }
        let pane = self.in_pane(id);
        let surface = self.surface(id).cloned();
        let Some(surface) = surface.filter(|surface| pane || surface.has_window()) else {
            return self.drop_apart(id, cx);
        };
        surface.set_apart(true, pane, cx);
        let host = self.apart.get(id).map(|apart| &apart.host);
        if let Some(Host::Pane(pane)) = host {
            let _ = pane.update(cx, |pane, cx| pane.renew(surface, cx));
        } else if let Some(Host::Window(window, host)) = host {
            let window = *window;
            let focus = surface.focus(cx);
            let _ = host.update(cx, |host, cx| {
                host.held = Held::Surface(surface);
                cx.notify();
            });
            // The view that had the keyboard is gone.
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    if let Some(focus) = focus {
                        window.focus(&focus, cx);
                    }
                });
            });
        }
    }
}

impl Surface {
    /// Whether it can be in a window of its own.
    fn has_window(&self) -> bool {
        PAGE_WINDOWS || !matches!(self, Self::Html(_))
    }
}

/// A field hears the keyboard come and go only in the window it was made in,
/// so those open when a surface moves are made again where it is drawn next,
/// with their text. What a click elsewhere would apply is applied.
impl PanelView {
    pub(super) fn leave_window(&mut self, cx: &mut Context<Self>) {
        self.finish_rename_item(true, cx);
        self.finish_comment(true, cx);
        self.finish_canvas_edit(true, cx);
        self.moved = true;
        cx.notify();
    }

    /// Whether a new item's field stays open though it lost the keyboard: the
    /// surface is moving, or the person looks at the other window.
    pub(super) fn keeps_field(&self, window: &Window) -> bool {
        self.moved || (self.env.apart && !window.is_window_active())
    }

    pub(super) fn enter_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.moved) {
            return;
        }
        if let Some(note) = self.note.take() {
            self.note_input(window, cx);
            carry(&note, self.note.as_ref(), window, cx);
        }
        match &mut self.body {
            Some(Body::Table(s)) => {
                // Made while drawing, with the text it filters by.
                s.filter = None;
                if let Some(edit) = s.editing.take() {
                    self.start_cell_edit(&edit.row, &edit.column, window, cx);
                    if let Some(Body::Table(s)) = &self.body {
                        let new = s.editing.as_ref().map(|edit| &edit.input);
                        carry(&edit.input, new, window, cx);
                    }
                }
            }
            Some(Body::Form(s)) => {
                let texts = std::mem::take(&mut s.texts);
                let customs = std::mem::take(&mut s.customs);
                self.ensure_fields(window, cx);
                let Some(Body::Form(s)) = &self.body else {
                    return;
                };
                for (id, old) in &texts {
                    match (old, s.texts.get(id)) {
                        (TextField::Line(old), Some(TextField::Line(new))) => {
                            carry(old, Some(new), window, cx)
                        }
                        (TextField::Area(old), Some(TextField::Area(new))) => {
                            let text = old.read(cx).value();
                            new.update(cx, |new, cx| new.set_value(text, window, cx));
                        }
                        _ => {}
                    }
                }
                for (id, old) in &customs {
                    carry(old, s.customs.get(id), window, cx);
                }
            }
            Some(Body::Checklist(s)) => {
                if let Some(old) = s.adding.take() {
                    self.start_add_under(old.target, window, cx);
                    if let Some(Body::Checklist(s)) = &self.body {
                        let new = s.adding.as_ref().map(|edit| &edit.input);
                        carry(&old.input, new, window, cx);
                    }
                }
            }
            Some(Body::Kanban(s)) => {
                let (adding, editor) = (s.adding.take(), s.editor.take());
                if let Some(old) = &editor {
                    self.start_edit_card(&old.card, window, cx);
                }
                if let Some(old) = &adding {
                    self.start_add_card(Some(old.column.clone()), window, cx);
                }
                let Some(Body::Kanban(s)) = &self.body else {
                    return;
                };
                if let (Some(old), Some(new)) = (&editor, &s.editor) {
                    for (old, new) in [
                        (&old.title, &new.title),
                        (&old.description, &new.description),
                        (&old.tags, &new.tags),
                        (&old.assignee, &new.assignee),
                    ] {
                        carry(old, Some(new), window, cx);
                    }
                }
                if let Some(old) = &adding {
                    let new = s.adding.as_ref().map(|adding| &adding.input);
                    carry(&old.input, new, window, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

impl DiagramView {
    /// See [`PanelView::leave_window`]; its details fields are made while
    /// drawing.
    pub(super) fn leave_window(&mut self, cx: &mut Context<Self>) {
        self.finish_rename(true, cx);
        self.commit_fields(cx);
        self.fields = None;
        self.moved = true;
        cx.notify();
    }

    pub(super) fn enter_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.moved)
            && let Some(note) = self.note.take()
        {
            self.note_input(window, cx);
            carry(&note, self.note.as_ref(), window, cx);
            cx.notify();
        }
    }
}

/// The text of the field `old`, in the one made in its place.
fn carry(
    old: &Entity<InputState>,
    new: Option<&Entity<InputState>>,
    window: &mut Window,
    cx: &mut App,
) {
    let text = old.read(cx).value();
    if let Some(new) = new {
        new.update(cx, |new, cx| new.set_value(text, window, cx));
    }
}

/// Run `enter` once this frame of `window` is over, for a view that moved
/// there.
pub(super) fn settle_in<V: 'static>(
    window: &Window,
    cx: &mut Context<V>,
    enter: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    let view = cx.weak_entity();
    window.defer(cx, move |window, cx| {
        let _ = view.update(cx, |view, cx| enter(view, window, cx));
    });
}

/// `content`, scrolling with `handle`: where it was scrolled to goes with the
/// view to another window, which the scroll of an element doesn't.
pub(super) fn scrolled(content: Stateful<Div>, handle: &ScrollHandle) -> Div {
    div()
        .relative()
        .size_full()
        .debug_selector(|| "genui-scroll".into())
        .child(
            v_flex()
                .id("genui-scroll")
                .size_full()
                .track_scroll(handle)
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .child(content.flex_none().h_auto().min_h_full()),
        )
        .vertical_scrollbar(handle)
}

#[cfg(test)]
mod tests {
    use super::place;
    use gpui_kit::{Bounds, bounds, point, px, size};

    fn at(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui_kit::Pixels> {
        bounds(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn it_opens_near_the_main_window_and_inside_the_screen() {
        let screen = at(0., 25., 1920., 1055.);
        assert_eq!(
            place(at(100., 100., 1280., 820.), screen),
            at(148., 148., 960., 680.)
        );
        // Against a corner, and with the main window half out of the screen.
        assert_eq!(
            place(at(1500., 700., 800., 600.), screen),
            at(960., 400., 960., 680.)
        );
        assert_eq!(
            place(at(-900., -300., 800., 600.), screen),
            at(0., 25., 960., 680.)
        );
        // A second monitor to the left, and one smaller than the window.
        assert_eq!(
            place(at(-1900., 40., 1280., 820.), at(-1920., 0., 1920., 1080.)),
            at(-1852., 88., 960., 680.)
        );
        let small = at(0., 0., 800., 600.);
        assert_eq!(place(at(10., 10., 720., 480.), small), small);
    }
}
