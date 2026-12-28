//! The viewers of tables ([`TableView`]): a file has one, in a pane or in a
//! window of its own, and opening it again goes there. The window finds it
//! wherever it is, moves it from one to the other, keeps the tables of a
//! conversation and leaves the questions about them in its composer.

use super::surface_pane::same_file;
use super::*;
use crate::features::artifacts::{self, Where};
use crate::features::genui::SurfacePane;
use crate::features::table_viewer::{self, Place, TableEvent, TableView, settings, snapshots};
use gentle_core::artifacts::Artifact;
use gentle_core::tabular::{Plain, is_tabular};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Tables {
    /// Those in a window of their own.
    windows: Vec<InWindow>,
    /// Each viewer there is, with what it asks.
    heard: Vec<Heard>,
}

struct InWindow {
    view: Entity<TableView>,
    /// `None` while it opens.
    window: Option<AnyWindowHandle>,
    seat: Seat,
    /// Its pane's.
    path: PathBuf,
    cwd: PathBuf,
}

struct Heard {
    view: WeakEntity<TableView>,
    /// None for a file of the user's.
    from: Option<Origin>,
    _events: Subscription,
}

/// The conversation a table is from.
#[derive(Clone)]
struct Origin {
    session: WeakEntity<SessionView>,
    file: Option<PathBuf>,
}

/// Where a file with no viewer yet gets one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Put {
    /// As a file does ([`Workspace::open_file`]).
    Preview,
    Beside,
    Tab,
}

impl Pane {
    fn table_view(&self) -> Option<Entity<TableView>> {
        (self.item.kind == PaneKind::Table)
            .then(|| self.item.view.clone().downcast().ok())
            .flatten()
    }
}

impl Workspace {
    /// Show `path` in the viewer, when it is a table's file: whether it is.
    pub(super) fn open_if_table(
        &mut self,
        path: &Path,
        put: Put,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !is_tabular(path) {
            return false;
        }
        if self.show_table(path, window, cx) {
            return true;
        }
        let (kind, path) = (PaneKind::Table, path.to_path_buf());
        match put {
            Put::Beside if self.focused_pane().is_some() => {
                let what = Some((kind, path));
                self.split(SplitAxis::Horizontal, what, false, window, cx);
            }
            Put::Preview | Put::Beside if self.tab().is_some() => {
                if let Some(pane) = self.new_pane(kind, path, None, None, window, cx) {
                    self.place_preview(pane, window, cx);
                }
            }
            _ => self.open_tab(kind, path, None, None, window, cx),
        }
        true
    }

    /// Go to the viewer that has `path`, when there is one.
    fn show_table(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut windows = self.tables.windows.iter();
        if let Some(there) = windows.find(|it| same_file(&it.path, path)) {
            if let Some(own) = there.window {
                cx.defer(move |cx| {
                    let _ = own.update(cx, |_, window, _| window.activate_window());
                });
            }
            return true;
        }
        let pane = self.built_table_pane(path, window, cx);
        if let Some(pane) = pane {
            self.reveal_pane(pane, window, cx);
        }
        pane.is_some()
    }

    /// The pane that has the viewer of `path`, without going to it. None
    /// inside when it is in a window of its own, which comes forward; none at
    /// all when it has no viewer yet.
    pub(super) fn table_behind(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Option<PaneId>> {
        let mut windows = self.tables.windows.iter();
        if windows.any(|it| same_file(&it.path, path)) {
            self.show_table(path, window, cx);
            return Some(None);
        }
        self.built_table_pane(path, window, cx).map(Some)
    }

    /// The pane that has the viewer of `path`, built when its tab wasn't.
    fn built_table_pane(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        if self.table_pane(path).is_none() {
            // One in a tab not shown since the app opened is built for this.
            let saved = |tab: &Tab| {
                let panes = tab.state.unbuilt().map(|saved| saved.layout.leaves());
                panes.unwrap_or_default().iter().any(|pane| {
                    let own = pane.path.as_deref();
                    pane.kind == PaneKind::Table && own.is_some_and(|own| same_file(own, path))
                })
            };
            let mut spaces = self.spaces.iter().enumerate();
            let unbuilt =
                spaces.find_map(|(space, entry)| Some((space, entry.tabs.iter().position(saved)?)));
            if let Some((space, tab)) = unbuilt {
                self.ensure_tab_built(space, tab, window, cx);
            }
        }
        self.table_pane(path)
    }

    /// The pane that has the viewer of `path`: a split one has several, and
    /// the one at hand goes first.
    fn table_pane(&self, path: &Path) -> Option<PaneId> {
        let own = |(id, pane): (&PaneId, &Pane)| {
            let own = pane.path.as_deref();
            let its = pane.item.kind == PaneKind::Table;
            (its && own.is_some_and(|own| same_file(own, path))).then_some(*id)
        };
        let (focused, shown) = (self.focused_pane(), self.tab());
        self.panes.iter().filter_map(own).min_by_key(|id| {
            let in_sight = shown.is_some_and(|tab| tab.state.contains(id));
            (focused != Some(*id), !in_sight, *id)
        })
    }

    /// Hear what the viewer in pane `id` asks.
    pub(super) fn follow_table(&mut self, id: PaneId, window: &Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(&id).and_then(Pane::table_view) else {
            return;
        };
        let heard = &mut self.tables.heard;
        heard.retain(|it| it.view.upgrade().is_some());
        if heard.iter().all(|it| it.view != view) {
            heard.push(Heard {
                view: view.downgrade(),
                from: None,
                _events: cx.subscribe_in(&view, window, Self::on_table_event),
            });
        }
    }

    fn on_table_event(
        &mut self,
        view: &Entity<TableView>,
        event: &TableEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // From a window of its own, the rest shows in this one.
        let apart = view.read(cx).place() == Place::Window;
        match event {
            TableEvent::ToWindow => self.table_to_window(view, window, cx),
            TableEvent::ToPane => self.table_to_pane(view, window, cx),
            TableEvent::Panel(open) => settings::keep_summary(*open, cx),
            TableEvent::AsText => {
                let path = view.read(cx).path().map(Path::to_path_buf);
                let Some(path) = path else { return };
                if apart {
                    window.activate_window();
                }
                self.open_as_text(path, window, cx);
            }
            TableEvent::Ask(text) => {
                if apart {
                    window.activate_window();
                }
                self.ask_about_table(view, text, window, cx);
            }
        }
    }

    // ── A conversation's ────────────────────────────────────────────────────

    /// Keep `table`, of the conversation in pane `owner`, and open it beside
    /// it as a surface's pane goes.
    pub(super) fn open_session_table(
        &mut self,
        owner: PaneId,
        session: &Entity<SessionView>,
        table: &Plain,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, cwd, from) = {
            let agent = session.read(cx);
            let from = Origin {
                session: session.downgrade(),
                file: agent.conversation_here().0,
            };
            (agent.title(), agent.cwd().clone(), from)
        };
        let pane = self.new_table_pane(table, title.into(), cwd, from, window, cx);
        let Some((pane, _)) = pane else {
            return;
        };
        match self.room_beside(owner, window) {
            Some(axis) => self.split_built_pane(owner, pane, axis, false, window, cx),
            None => self.push_pane_tab(pane, window, cx),
        }
    }

    /// Open the table of an answer that the library keeps as `artifact`: the
    /// viewer it was opened in or, with `place`, one moved there; else a new
    /// one beside the pane `list`, or in the place of the one there. The pane
    /// it is in, when a window was asked for.
    pub(super) fn open_kept_table(
        &mut self,
        artifact: &Artifact,
        place: Option<Where>,
        list: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        let which = artifact.key();
        let day = artifacts::written_on(artifact.updated, cx);
        let title = format!("{} · {day}", artifacts::title(artifact, cx));
        let known = self.libraries.tables.get(&which).cloned();
        let known = known.or_else(|| self.kept_table_open(artifact, &title, cx));
        if let Some(path) = known.filter(|path| path.is_file()) {
            let mut windows = self.tables.windows.iter();
            let apart = windows.find(|it| same_file(&it.path, &path));
            if let Some(view) = apart.map(|it| it.view.clone())
                && place == Some(Where::Pane)
            {
                self.table_to_pane(&view, window, cx);
                return None;
            }
            if self.show_table(&path, window, cx) {
                let pane = self.table_pane(&path);
                self.libraries.tables.insert(which, path);
                return pane;
            }
        }
        let text = artifact.spec.as_str();
        let Some(table) = text.and_then(Plain::from_csv) else {
            let failed = language::text(cx, "workspace.table.not_opened");
            window.push_notification(Notification::warning(failed), cx);
            return None;
        };
        let from = Origin {
            session: WeakEntity::new_invalid(),
            file: artifact.session.clone(),
        };
        let cwd = artifact.folder.clone();
        let (pane, path) = self.new_table_pane(&table, title.into(), cwd, from, window, cx)?;
        self.libraries.tables.insert(which, path);
        // Another one of the library gives its place.
        let shown = self.tab().map(|tab| tab.leaves()).unwrap_or_default();
        let before = shown.into_iter().find(|id| {
            let path = self.panes.get(id).and_then(|pane| pane.path.as_ref());
            path.is_some_and(|path| self.libraries.tables.values().any(|own| own == path))
        });
        if let Some(before) = before.filter(|_| place.is_none())
            && let Some(new) = self.panes.remove(&pane)
        {
            self.panes.insert(before, new);
            self.focus_pane(before, window, cx);
            self.schedule_save(cx);
            return Some(before);
        }
        self.put_beside(pane, list, window, cx);
        Some(pane)
    }

    /// The file of the viewer that has the table `artifact`, called `title`,
    /// open since before the app started: nothing says which of the library it
    /// is but its conversation, its name and its rows.
    fn kept_table_open(&self, artifact: &Artifact, title: &str, cx: &App) -> Option<PathBuf> {
        let file = artifact.session.as_ref();
        let of_it = |own: Option<&PathBuf>| match (own, file) {
            (Some(own), Some(file)) => same_file(own, file),
            (own, file) => own == file,
        };
        let built = self.panes.values().filter_map(|pane| {
            let view = pane.table_view()?;
            let own = self.table_origin(&view)?.file.as_ref();
            let its = of_it(own) && view.read(cx).title() == title;
            pane.path.clone().filter(|_| its)
        });
        let tabs = self.spaces.iter().flat_map(|space| &space.tabs);
        let saved = tabs.filter_map(|tab| tab.state.unbuilt());
        let saved = saved.flat_map(|tab| {
            let panes = tab.layout.leaves().into_iter();
            let panes = panes.filter(|pane| {
                let its = pane.kind == PaneKind::Table && of_it(pane.session.as_ref());
                its && pane.title.as_deref() == Some(title)
            });
            panes.filter_map(|pane| pane.path.clone())
        });
        let rows = Plain::from_csv(artifact.spec.as_str()?)?;
        let has_them = |path: &PathBuf| {
            let text = std::fs::read_to_string(path).ok();
            text.and_then(|text| Plain::from_csv(&text)).as_ref() == Some(&rows)
        };
        built.chain(saved).find(has_them)
    }

    /// Open `rows`, of the library's surface `view`, beside the pane `beside`.
    pub(super) fn open_table_of(
        &mut self,
        view: &Entity<SurfacePane>,
        rows: &Plain,
        beside: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, file, folder) = {
            let view = view.read(cx);
            let folder = view.folder().cloned().unwrap_or_else(|| self.root());
            (view.title(cx), view.file().cloned(), folder)
        };
        let from = Origin {
            session: WeakEntity::new_invalid(),
            file,
        };
        let pane = self.new_table_pane(rows, title, folder, from, window, cx);
        if let Some((pane, _)) = pane {
            self.put_beside(pane, beside, window, cx);
        }
    }

    /// The viewer in pane `id` goes to a window of its own.
    pub(super) fn table_pane_to_window(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.panes.get(&id).and_then(Pane::table_view) {
            self.table_to_window(&view, window, cx);
        }
    }

    /// Keep `table`, of the conversation `from`, and a pane for it called
    /// `title`, without a place yet; its file.
    fn new_table_pane(
        &mut self,
        table: &Plain,
        title: SharedString,
        cwd: PathBuf,
        from: Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(PaneId, PathBuf)> {
        let path = match snapshots::save(table, cx) {
            Ok(path) => path,
            Err(error) => {
                let failed = language::text(cx, "workspace.table.not_opened");
                let note = Notification::warning(format!("{failed}: {error}"));
                window.push_notification(note, cx);
                return None;
            }
        };
        let pane = self.new_factory_pane(PaneKind::Table, path.clone(), window, cx)?;
        self.set_table_origin(pane, title, cwd, from, cx);
        Some((pane, path))
    }

    /// Pane `id` shows a table of the conversation `from`, called `title`,
    /// that works in `cwd`: the folder of its file is the app's.
    fn set_table_origin(
        &mut self,
        id: PaneId,
        title: SharedString,
        cwd: PathBuf,
        from: Origin,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let Some(view) = pane.table_view() else {
            return;
        };
        view.update(cx, |view, cx| view.name(title, cx));
        pane.cwd = cwd;
        pane.sync_chrome(cx);
        let mut heard = self.tables.heard.iter_mut();
        if let Some(heard) = heard.find(|it| it.view == view) {
            heard.from = Some(from);
        }
    }

    fn table_origin(&self, view: &Entity<TableView>) -> Option<&Origin> {
        let mut heard = self.tables.heard.iter();
        heard.find(|it| it.view == *view)?.from.as_ref()
    }

    /// Whether `pane` has a table asked for from a conversation: opening a
    /// file doesn't take its place.
    pub(super) fn is_conversations_table(&self, pane: &Pane) -> bool {
        pane.table_view()
            .is_some_and(|view| self.table_origin(&view).is_some())
    }

    /// What a pane saves of the conversation its table is from: how it is
    /// called, and its file.
    pub(super) fn saved_table_origin(
        &self,
        pane: &Pane,
        cx: &App,
    ) -> Option<(String, Option<PathBuf>)> {
        let view = pane.table_view()?;
        let from = self.table_origin(&view)?;
        let own = || from.session.upgrade()?.read(cx).conversation_here().0;
        let file = from.file.clone().or_else(own);
        Some((view.read(cx).title().to_string(), file))
    }

    /// Pane `id` was saved as `saved`: with a title, its table is a
    /// conversation's.
    pub(super) fn restore_table_origin(
        &mut self,
        id: PaneId,
        saved: &SavedPane,
        cx: &mut Context<Self>,
    ) {
        if let Some(title) = saved.title.clone() {
            let from = Origin {
                session: WeakEntity::new_invalid(),
                file: saved.session.clone(),
            };
            self.set_table_origin(id, title.into(), saved.cwd.clone(), from, cx);
        }
    }

    /// Pane `new` shows the same table as `old`.
    pub(super) fn copy_table_origin(&mut self, old: PaneId, new: PaneId, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(&old) else {
            return;
        };
        let Some(view) = pane.table_view() else {
            return;
        };
        if let Some(from) = self.table_origin(&view).cloned() {
            let (title, cwd) = (view.read(cx).title(), pane.cwd.clone());
            self.set_table_origin(new, title, cwd, from, cx);
        }
    }

    /// Leave `text` in the composer of the conversation the table is from,
    /// while it is open, or else of the one in front, in sight and for the
    /// user to finish.
    fn ask_about_table(
        &mut self,
        view: &Entity<TableView>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A dialog over it all keeps the keyboard.
        let dialog = window.has_active_dialog(cx);
        let held = dialog.then(|| window.focused(cx)).flatten();
        let from = self.table_origin(view).cloned();
        let own = from.and_then(|from| self.origin_pane(&from, window, cx));
        let left = match own.and_then(|pane| Some((pane, self.pane_agent(pane, cx)?))) {
            Some((pane, session)) => {
                self.uncover_pane(pane, window, cx);
                self.leave_in_composer(&session, text, window, cx);
                true
            }
            None => {
                let left = self.insert_into_composer(text, window, cx);
                if let Some(pane) = self.focused_pane().filter(|_| left) {
                    self.uncover_pane(pane, window, cx);
                }
                left
            }
        };
        if !left {
            let none = language::text(cx, "workspace.table.no_agent");
            window.push_notification(Notification::info(none), cx);
        }
        if let Some(held) = held {
            window.focus(&held, cx);
        }
    }

    /// The pane that has the conversation `from`: its agent may have gone on
    /// to another one since, or it may be in another tab after a restart.
    fn origin_pane(
        &mut self,
        from: &Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        let same = |now: Option<PathBuf>| match (&from.file, now) {
            (Some(was), Some(now)) => same_file(was, &now),
            (was, _) => was.is_none(),
        };
        let session = from.session.upgrade();
        let session = session.filter(|session| same(session.read(cx).conversation_here().0));
        let mut panes = self.panes.keys().copied();
        let own = session.and_then(|session| {
            panes.find(|id| self.pane_agent(*id, cx).as_ref() == Some(&session))
        });
        own.or_else(|| self.holder(from.file.as_ref()?, false, window, cx))
    }

    // ── Its window ──────────────────────────────────────────────────────────

    fn table_to_window(
        &mut self,
        view: &Entity<TableView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut panes = self.panes.iter();
        let pane = panes.find(|(_, pane)| pane.item.view.entity_id() == view.entity_id());
        let Some((id, path, cwd)) =
            pane.and_then(|(id, pane)| Some((*id, pane.path.clone()?, pane.cwd.clone())))
        else {
            return;
        };
        self.tables.windows.push(InWindow {
            view: view.clone(),
            window: None,
            seat: self.seat_of(id),
            path,
            cwd,
        });
        self.take_pane_out(id, window, cx);
        view.update(cx, |view, cx| view.set_place(Place::Window, cx));
        let which = view.entity_id();
        let (made, gone) = (cx.weak_entity(), cx.weak_entity());
        let opened = move |own: AnyWindowHandle, cx: &mut App| {
            let wanted = made.update(cx, |this, _| {
                let mut windows = this.tables.windows.iter_mut();
                let there = windows.find(|it| it.view.entity_id() == which);
                there.map(|it| it.window = Some(own)).is_some()
            });
            if !wanted.unwrap_or(false) {
                table_viewer::close_window(own, cx);
            }
        };
        let closed = move |own: WindowId, cx: &mut App| {
            let _ = gone.update(cx, |this, _| {
                let is_it = |it: &InWindow| it.window.is_some_and(|it| it.window_id() == own);
                this.tables.windows.retain(|it| !is_it(it));
            });
        };
        let opening = table_viewer::open_window(view.clone(), window, opened, closed, cx);
        let view = view.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Err(error) = opening.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let failed = language::text(cx, "session.events.no_window");
                let note = Notification::warning(format!("{failed}: {error:#}"));
                window.push_notification(note, cx);
                this.table_to_pane(&view, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// The viewer comes back to where its pane was, and its window goes.
    fn table_to_pane(
        &mut self,
        view: &Entity<TableView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut windows = self.tables.windows.iter();
        let Some(at) = windows.position(|it| it.view == *view) else {
            return;
        };
        let was = self.tables.windows.remove(at);
        if let Some(own) = was.window {
            table_viewer::close_window(own, cx);
        }
        view.update(cx, |view, cx| view.set_place(Place::Pane, cx));
        let item = table_viewer::pane_item(view.clone(), cx);
        let id = self.register_built_pane(item, was.cwd, Some(was.path), cx);
        self.put_back(id, was.seat, window, cx);
    }
}
