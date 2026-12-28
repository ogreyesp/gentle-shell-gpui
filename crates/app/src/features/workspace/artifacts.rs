//! The library of a folder ([`ArtifactsView`]): one for each, in a pane or in
//! a window of its own, as the project's screen. The window finds it wherever
//! it is, moves it from one to the other and opens what is asked of it: a
//! table in its viewer (`tables.rs`), anything else as a surface without its
//! conversation (`genui/saved.rs`), in a pane (`surface_pane.rs`) or in a
//! window of its own.

use gentle_core::artifacts::{Artifact, Key, TABLE};

use super::surface_pane::same_file;
use super::*;
use crate::features::artifacts::{self, ArtifactsEvent, ArtifactsView, Place, Where, store};
use crate::features::genui::{self, SurfacePane, SurfacePaneEvent};
use crate::shared::language;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Libraries {
    /// The lists in a window of their own.
    windows: Vec<InWindow>,
    /// What each list asks, heard while it lives.
    heard: Vec<(WeakEntity<ArtifactsView>, Subscription)>,
    /// What was opened from them in a window of its own.
    apart: Vec<Apart>,
    /// The file whose viewer has each table opened.
    pub(super) tables: HashMap<Key, PathBuf>,
}

struct InWindow {
    view: Entity<ArtifactsView>,
    /// `None` while it opens.
    window: Option<AnyWindowHandle>,
    /// The workspace its pane was in, by its id.
    space: Option<u64>,
}

struct Apart {
    view: Entity<SurfacePane>,
    window: Option<AnyWindowHandle>,
    space: Option<u64>,
    cwd: PathBuf,
    _events: Subscription,
}

fn same_folder(a: &Path, b: &Path) -> bool {
    same_file(a, b)
}

fn activate(window: Option<AnyWindowHandle>, cx: &mut App) {
    if let Some(window) = window {
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.activate_window());
        });
    }
}

impl Pane {
    fn library_view(&self) -> Option<Entity<ArtifactsView>> {
        (self.item.kind == PaneKind::Artifacts)
            .then(|| self.item.view.clone().downcast().ok())
            .flatten()
    }
}

// ── The list ────────────────────────────────────────────────────────────────

impl Workspace {
    /// The library of what is in front: its agent's folder, else the
    /// workspace's.
    pub(super) fn open_shown_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Its conversations are another machine's.
        if self.refuse_for_remote(None, window, cx) {
            return;
        }
        let agent = self.shown_session();
        let folder = agent.map_or_else(|| self.root(), |agent| agent.read(cx).cwd().clone());
        self.open_library(folder, window, cx);
    }

    /// The library of `folder`: the one open, wherever it is, else a new tab.
    pub(super) fn open_library(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlay(window, cx);
        let mut windows = self.libraries.windows.iter();
        if let Some(there) = windows.find(|it| same_folder(it.view.read(cx).folder(), &folder)) {
            return activate(there.window, cx);
        }
        // One in a tab not shown since the app opened is built for this.
        let saved = |tab: &Tab| {
            let panes = tab.state.unbuilt().map(|saved| saved.layout.leaves());
            panes
                .unwrap_or_default()
                .iter()
                .any(|pane| pane.kind == PaneKind::Artifacts && same_folder(&pane.cwd, &folder))
        };
        let mut spaces = self.spaces.iter().enumerate();
        let unbuilt =
            spaces.find_map(|(space, entry)| Some((space, entry.tabs.iter().position(saved)?)));
        if self.library_pane(&folder, cx).is_none()
            && let Some((space, tab)) = unbuilt
        {
            self.ensure_tab_built(space, tab, window, cx);
        }
        match self.library_pane(&folder, cx) {
            Some(pane) => self.reveal_pane(pane, window, cx),
            None => self.open_tab(PaneKind::Artifacts, folder, None, None, window, cx),
        }
    }

    /// The library of the workspace at `index`. One already open shows where
    /// it is; a new one opens in that workspace.
    pub(super) fn open_space_library(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.spaces.get(index).map(|space| space.root.clone()) else {
            return;
        };
        if !self.has_library(&root, cx) {
            self.switch_workspace(index, window, cx);
        }
        self.open_library(root, window, cx);
    }

    /// Whether a library is in the tab on screen.
    pub(super) fn shows_library(&self) -> bool {
        let tab = self.tab().filter(|_| self.home.is_none());
        tab.is_some_and(|tab| {
            tab.leaves().into_iter().any(|id| {
                let pane = self.panes.get(&id);
                pane.is_some_and(|pane| pane.item.kind == PaneKind::Artifacts)
            })
        })
    }

    fn library_pane(&self, folder: &Path, cx: &App) -> Option<PaneId> {
        let mut panes = self.panes.iter();
        panes.find_map(|(id, pane)| {
            let view = pane.library_view()?;
            same_folder(view.read(cx).folder(), folder).then_some(*id)
        })
    }

    /// Whether the library of `folder` is open: there is one for each.
    pub(super) fn has_library(&self, folder: &Path, cx: &App) -> bool {
        let mut windows = self.libraries.windows.iter();
        windows.any(|it| same_folder(it.view.read(cx).folder(), folder))
            || self.library_pane(folder, cx).is_some()
    }

    /// Hear what the library in pane `id` asks.
    pub(super) fn follow_library(&mut self, id: PaneId, window: &Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(&id).and_then(Pane::library_view) else {
            return;
        };
        let heard = &mut self.libraries.heard;
        heard.retain(|(view, _)| view.upgrade().is_some());
        if heard.iter().all(|(known, _)| *known != view) {
            let events = cx.subscribe_in(&view, window, Self::on_library_event);
            heard.push((view.downgrade(), events));
        }
    }

    /// Tell each library in a pane whether its tab is the one shown: only
    /// then it reads what changes.
    pub(super) fn sync_libraries(&self, cx: &mut App) {
        let tab = self.tab();
        for (id, pane) in &self.panes {
            if let Some(view) = pane.library_view() {
                let shown = tab.is_some_and(|tab| tab.state.contains(id));
                view.update(cx, |view, cx| view.set_on_screen(shown, cx));
            }
        }
    }

    fn on_library_event(
        &mut self,
        view: &Entity<ArtifactsView>,
        event: &ArtifactsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // From a window of its own, the rest shows in this one.
        let apart = view.read(cx).place() == Place::Window;
        match event {
            ArtifactsEvent::ToWindow => self.library_to_window(view, window, cx),
            ArtifactsEvent::ToPane => self.library_to_pane(view, window, cx),
            ArtifactsEvent::Open(which, place) => {
                if apart && *place != Some(Where::Window) {
                    window.activate_window();
                }
                let own = |pane: &Pane| pane.item.view.entity_id() == view.entity_id();
                let list = self.panes.iter().find(|(_, pane)| own(pane));
                let list = list.map(|(id, _)| *id);
                self.open_artifact(which, *place, list, window, cx);
            }
            ArtifactsEvent::Conversation(which) => {
                if apart {
                    window.activate_window();
                }
                let file = self.artifact(which, window, cx).and_then(|it| it.session);
                if let Some(file) = file {
                    self.go_to_conversation(file, which.folder.clone(), None, window, cx);
                }
            }
        }
    }

    fn library_to_window(
        &mut self,
        view: &Entity<ArtifactsView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own = |pane: &Pane| pane.item.view.entity_id() == view.entity_id();
        let pane = self.panes.iter().find(|(_, pane)| own(pane));
        let Some(id) = pane.map(|(id, _)| *id) else {
            return;
        };
        let space = self.space_of(id);
        self.libraries.windows.push(InWindow {
            view: view.clone(),
            window: None,
            space,
        });
        self.take_pane_out(id, window, cx);
        view.update(cx, |view, cx| view.set_place(Place::Window, cx));
        let which = view.entity_id();
        let (made, gone) = (cx.weak_entity(), cx.weak_entity());
        let opened = move |own: AnyWindowHandle, cx: &mut App| {
            let wanted = made.update(cx, |this, _| {
                let mut windows = this.libraries.windows.iter_mut();
                let there = windows.find(|it| it.view.entity_id() == which);
                there.map(|it| it.window = Some(own)).is_some()
            });
            if !wanted.unwrap_or(false) {
                artifacts::close_window(own, cx);
            }
        };
        let closed = move |own: WindowId, cx: &mut App| {
            let _ = gone.update(cx, |this, _| {
                let is_it = |it: &InWindow| it.window.is_some_and(|it| it.window_id() == own);
                this.libraries.windows.retain(|it| !is_it(it));
            });
        };
        let opening = artifacts::open_window(view.clone(), window, opened, closed, cx);
        let view = view.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Err(error) = opening.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                say_no_window(&error, window, cx);
                this.library_to_pane(&view, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// The library comes back to a pane, a tab of its own in the workspace it
    /// left, and its window goes.
    fn library_to_pane(
        &mut self,
        view: &Entity<ArtifactsView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut windows = self.libraries.windows.iter();
        let Some(at) = windows.position(|it| it.view == *view) else {
            return;
        };
        let was = self.libraries.windows.remove(at);
        if let Some(own) = was.window {
            artifacts::close_window(own, cx);
        }
        view.update(cx, |view, cx| view.set_place(Place::Pane, cx));
        let folder = view.read(cx).folder().to_path_buf();
        let item = artifacts::pane_item(view.clone(), cx);
        let id = self.register_built_pane(item, folder, None, cx);
        self.follow_library(id, window, cx);
        self.put_back(id, was.space, window, cx);
    }

    /// The workspace pane `id` is in, by its id.
    fn space_of(&self, id: PaneId) -> Option<u64> {
        let (space, _) = self.pane_location(id)?;
        Some(self.spaces[space].id)
    }

    /// Pane `id`, back from a window, gets a tab of its own in the workspace
    /// it left, and shows.
    fn put_back(
        &mut self,
        id: PaneId,
        space: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut spaces = self.spaces.iter();
        if let Some(space) = spaces.position(|own| Some(own.id) == space) {
            self.push_tab_in(space, id);
        } else if self.add_pane_tab(id, window, cx).is_none() {
            return;
        }
        window.activate_window();
        self.uncover_pane(id, window, cx);
        self.schedule_save(cx);
    }
}

fn say_no_window(error: &anyhow::Error, window: &mut Window, cx: &mut App) {
    let failed = language::text(cx, "session.events.no_window");
    let note = Notification::warning(format!("{failed}: {error:#}"));
    window.push_notification(note, cx);
}

// ── What is opened from it ──────────────────────────────────────────────────

impl Workspace {
    /// What the library keeps as `which`, or a word that it isn't there.
    fn artifact(
        &self,
        which: &Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Artifact> {
        let found = store::data_dir(cx).and_then(|data| store::get(&data, which));
        if found.is_none() {
            let gone = language::text(cx, "workspace.library.gone");
            window.push_notification(Notification::warning(gone), cx);
        }
        found
    }

    /// Open what the library keeps as `which`: where it is open already or
    /// asked for with `place`; else beside the pane `list`, in the place of
    /// the one opened so before. Its conversation isn't opened nor started:
    /// one that is loaded gives its live surface.
    pub(super) fn open_artifact(
        &mut self,
        which: &Key,
        place: Option<Where>,
        list: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(artifact) = self.artifact(which, window, cx) else {
            return;
        };
        let to_window = place == Some(Where::Window);
        if artifact.kind == TABLE {
            let pane = self.open_kept_table(&artifact, place, list, window, cx);
            if let Some(pane) = pane.filter(|_| to_window) {
                self.table_pane_to_window(pane, window, cx);
            }
            return;
        }
        if self.show_open_surface(which, place, window, cx) {
            return;
        }
        let (id, file) = (artifact.id.clone(), artifact.session.clone());
        let title = artifacts::title(&artifact, cx);
        let view = cx.new(|cx| {
            let mut view = SurfacePane::new(id, file, title, cx);
            view.set_folder(artifact.folder.clone());
            view
        });
        if !view.update(cx, |view, cx| view.show_saved(cx)) {
            return;
        }
        // Its conversation's own, when a tab has it: in the place it is, if
        // that is a window or a pane.
        self.fill_surface(&view, cx);
        if view.read(cx).is_empty() {
            return;
        }
        let cwd = artifact.folder;
        if to_window {
            let space = self.space().map(|space| space.id);
            return self.surface_in_window(view, space, cwd, window, cx);
        }
        let before = list.filter(|_| place.is_none());
        let before = before.and_then(|_| self.opened_before(cx));
        let pane = self.register_surface_pane(&view, cwd, window, cx);
        if let Some(before) = before
            && let Some(new) = self.panes.remove(&pane)
        {
            self.panes.insert(before, new);
            self.focus_pane(before, window, cx);
            return self.schedule_save(cx);
        }
        self.put_beside(pane, list, window, cx);
    }

    /// Put `pane` beside `beside`, while that is in the shown tab and leaves
    /// both their room, else in a tab of its own.
    pub(super) fn put_beside(
        &mut self,
        pane: PaneId,
        beside: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let room = beside.and_then(|beside| Some((beside, self.room_beside(beside, window)?)));
        match room {
            Some((beside, axis)) => {
                self.split_built_pane(beside, pane, axis, false, window, cx);
            }
            None => self.push_pane_tab(pane, window, cx),
        }
    }

    /// The pane of the shown tab with something of the library whose place
    /// another can take.
    fn opened_before(&self, cx: &App) -> Option<PaneId> {
        let leaves = self.tab()?.leaves().into_iter();
        let mut leaves = leaves.filter_map(|id| Some((id, self.surface_pane(id)?)));
        leaves.find_map(|(id, view)| {
            let view = view.read(cx);
            (view.is_saved() && !view.unsaved(cx)).then_some(id)
        })
    }

    /// Go to the pane or the window that has the surface `which`, moved when
    /// `place` asks for the other. Whether there is one.
    fn show_open_surface(
        &mut self,
        which: &Key,
        place: Option<Where>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_it = |view: &Entity<SurfacePane>, cx: &App| {
            view.read(cx).is_of(which) && !view.read(cx).is_empty()
        };
        let mut apart = self.libraries.apart.iter();
        if let Some(there) = apart.find(|it| is_it(&it.view, cx)) {
            let (view, own) = (there.view.clone(), there.window);
            match place {
                Some(Where::Pane) => self.surface_to_pane(&view, window, cx),
                _ => activate(own, cx),
            }
            return true;
        }
        let open = |this: &Self, cx: &App| {
            let mut panes = this.panes.iter();
            panes.find_map(|(id, pane)| {
                let view = pane.surface_view()?;
                is_it(&view, cx).then_some((*id, view))
            })
        };
        if open(self, cx).is_none() {
            // One in a tab not shown since the app opened is built for this.
            let saved = |tab: &Tab| {
                let panes = tab.state.unbuilt().map(|saved| saved.layout.leaves());
                panes.unwrap_or_default().iter().any(|pane| {
                    let file = pane.session.as_deref().and_then(Path::file_name);
                    let file = file.map_or_else(String::new, |it| it.to_string_lossy().into());
                    pane.kind == PaneKind::Surface
                        && pane.surface.as_ref() == Some(&which.id)
                        && file == which.file
                })
            };
            let mut spaces = self.spaces.iter().enumerate();
            let unbuilt =
                spaces.find_map(|(space, entry)| Some((space, entry.tabs.iter().position(saved)?)));
            if let Some((space, tab)) = unbuilt {
                self.ensure_tab_built(space, tab, window, cx);
            }
        }
        let Some((pane, view)) = open(self, cx) else {
            return false;
        };
        match place {
            Some(Where::Window) => self.surface_to_window(&view, window, cx),
            _ => self.reveal_pane(pane, window, cx),
        }
        true
    }

    /// Give `view` the live surface of its conversation, while a tab has it.
    pub(super) fn fill_surface(&self, view: &Entity<SurfacePane>, cx: &mut App) {
        let agent = {
            let view = view.read(cx);
            match view.elsewhere() {
                Some((file, machine)) => self.conversation_pane_there(file, machine, cx),
                None => view
                    .file()
                    .and_then(|file| self.conversation_pane(file, cx)),
            }
        };
        let agent = agent.and_then(|pane| self.pane_agent(pane, cx));
        if let Some(agent) = agent {
            agent.update(cx, |agent, cx| agent.fill_surface_pane(view, cx));
        } else {
            view.update(cx, |view, cx| view.unloaded(cx));
        }
    }

    /// The surfaces in windows of their own that a conversation can fill.
    pub(super) fn waiting_windows(&self, cx: &App) -> Vec<Entity<SurfacePane>> {
        let apart = self.libraries.apart.iter().map(|it| it.view.clone());
        apart.filter(|view| view.read(cx).waits()).collect()
    }

    /// Those whose window would lose a form's answers by closing.
    pub(super) fn unsaved_surface_windows(&self, cx: &App) -> usize {
        let apart = self.libraries.apart.iter();
        apart.filter(|it| it.view.read(cx).unsaved(cx)).count()
    }

    pub(super) fn surface_to_window(
        &mut self,
        view: &Entity<SurfacePane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own = |pane: &Pane| pane.item.view.entity_id() == view.entity_id();
        let pane = self.panes.iter().find(|(_, pane)| own(pane));
        let Some((id, cwd)) = pane.map(|(id, pane)| (*id, pane.cwd.clone())) else {
            return;
        };
        let space = self.space_of(id);
        self.take_pane_out(id, window, cx);
        self.surface_in_window(view.clone(), space, cwd, window, cx);
    }

    fn surface_in_window(
        &mut self,
        view: Entity<SurfacePane>,
        space: Option<u64>,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        view.update(cx, |view, cx| view.set_in_window(true, cx));
        self.libraries.apart.push(Apart {
            view: view.clone(),
            window: None,
            space,
            cwd,
            _events: cx.subscribe_in(&view, window, Self::on_apart_event),
        });
        let which = view.entity_id();
        let (made, gone) = (cx.weak_entity(), cx.weak_entity());
        let opened = move |own: AnyWindowHandle, cx: &mut App| {
            let wanted = made.update(cx, |this, _| {
                let mut apart = this.libraries.apart.iter_mut();
                let there = apart.find(|it| it.view.entity_id() == which);
                there.map(|it| it.window = Some(own)).is_some()
            });
            if !wanted.unwrap_or(false) {
                genui::close_window(own, cx);
            }
        };
        let closed = move |own: WindowId, cx: &mut App| {
            let _ = gone.update(cx, |this, cx| {
                let is_it = |it: &Apart| it.window.is_some_and(|it| it.window_id() == own);
                if let Some(at) = this.libraries.apart.iter().position(is_it) {
                    let was = this.libraries.apart.remove(at);
                    was.view.update(cx, |view, cx| view.leave(cx));
                }
            });
        };
        let opening = genui::open_pane_window(view.clone(), window, opened, closed, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Err(error) = opening.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                say_no_window(&error, window, cx);
                this.surface_to_pane(&view, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// The surface of the library `view` comes back to a pane, a tab of its
    /// own in the workspace it left, and its window goes.
    fn surface_to_pane(
        &mut self,
        view: &Entity<SurfacePane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut apart = self.libraries.apart.iter();
        let Some(at) = apart.position(|it| it.view == *view) else {
            return;
        };
        let was = self.libraries.apart.remove(at);
        if let Some(own) = was.window {
            genui::close_window(own, cx);
        }
        view.update(cx, |view, cx| view.set_in_window(false, cx));
        let id = self.register_surface_pane(view, was.cwd, window, cx);
        self.put_back(id, was.space, window, cx);
    }

    /// What a surface of the library asks from its own window.
    fn on_apart_event(
        &mut self,
        view: &Entity<SurfacePane>,
        event: &SurfacePaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut apart = self.libraries.apart.iter();
        let Some((own, cwd)) = apart
            .find(|it| it.view == *view)
            .map(|it| (it.window, it.cwd.clone()))
        else {
            return;
        };
        let here = own.is_some() && cx.active_window() == own;
        match event {
            SurfacePaneEvent::Gone => {
                self.libraries.apart.retain(|it| it.view != *view);
                if let Some(own) = own {
                    genui::close_window(own, cx);
                }
            }
            SurfacePaneEvent::ToPane => self.surface_to_pane(view, window, cx),
            // Its own tool asks this too: from there, for a pane.
            SurfacePaneEvent::Reveal if here => self.surface_to_pane(view, window, cx),
            SurfacePaneEvent::Reveal => activate(own, cx),
            SurfacePaneEvent::Open => {
                window.activate_window();
                if let Some(file) = view.read(cx).file().cloned() {
                    self.go_to_conversation(file, cwd, None, window, cx);
                }
            }
            SurfacePaneEvent::Say(result) => {
                let note = note_of(result);
                match own {
                    Some(own) => cx.defer(move |cx| {
                        let _ = own.update(cx, |_, window, cx| window.push_notification(note, cx));
                    }),
                    None => window.push_notification(note, cx),
                }
            }
            SurfacePaneEvent::Table(rows) => {
                window.activate_window();
                self.open_table_of(view, rows, None, window, cx);
            }
            SurfacePaneEvent::Web(url) => {
                window.activate_window();
                self.open_web(url.clone(), None, true, window, cx);
            }
            SurfacePaneEvent::ToWindow | SurfacePaneEvent::Changed => cx.notify(),
        }
    }
}

/// What a surface says of what was done with it.
pub(super) fn note_of(result: &Result<String, String>) -> Notification {
    match result {
        Ok(text) => Notification::success(text.clone()),
        Err(text) => Notification::warning(text.clone()),
    }
}
