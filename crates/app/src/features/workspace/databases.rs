//! The databases ([`DatabaseView`]): one screen for the app's folder, in a
//! pane or in a window of its own. The window finds it wherever it is, moves
//! it from one to the other and leaves the questions about its rows in a
//! composer.

use super::*;
use crate::features::database::{self, DatabaseEvent, DatabaseView, Place};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Databases {
    /// When it is in a window of its own.
    apart: Option<InWindow>,
    /// What it asks.
    heard: Option<(WeakEntity<DatabaseView>, Subscription)>,
}

struct InWindow {
    view: Entity<DatabaseView>,
    /// `None` while it opens.
    window: Option<AnyWindowHandle>,
    /// The workspace its pane was in, by its id.
    space: Option<u64>,
    /// Its pane's.
    cwd: PathBuf,
}

impl Pane {
    fn database_view(&self) -> Option<Entity<DatabaseView>> {
        (self.item.kind == PaneKind::Database)
            .then(|| self.item.view.clone().downcast().ok())
            .flatten()
    }
}

impl Workspace {
    /// Show the databases: where they are open, else in a new tab.
    pub(super) fn open_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(window, cx);
        if let Some(there) = &self.databases.apart {
            if let Some(own) = there.window {
                cx.defer(move |cx| {
                    let _ = own.update(cx, |_, window, _| window.activate_window());
                });
            }
            return;
        }
        // One in a tab not shown since the app opened is built for this.
        let saved = |tab: &Tab| {
            let panes = tab.state.unbuilt().map(|saved| saved.layout.leaves());
            let mut panes = panes.unwrap_or_default().into_iter();
            panes.any(|pane| pane.kind == PaneKind::Database)
        };
        let mut spaces = self.spaces.iter().enumerate();
        let unbuilt =
            spaces.find_map(|(space, entry)| Some((space, entry.tabs.iter().position(saved)?)));
        if self.database_pane().is_none()
            && let Some((space, tab)) = unbuilt
        {
            self.ensure_tab_built(space, tab, window, cx);
        }
        match self.database_pane() {
            Some(pane) => self.reveal_pane(pane, window, cx),
            None => {
                let folder = self.root();
                self.open_tab(PaneKind::Database, folder, None, None, window, cx)
            }
        }
    }

    /// The same, from the menu of the workspace at `index`: a new one opens
    /// there.
    pub(super) fn open_space_databases(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.has_databases() {
            self.switch_workspace(index, window, cx);
        }
        self.open_databases(window, cx);
    }

    /// The pane that has them.
    fn database_pane(&self) -> Option<PaneId> {
        let mut panes = self.panes.iter();
        panes.find_map(|(id, pane)| (pane.item.kind == PaneKind::Database).then_some(*id))
    }

    /// Whether they are open: there is only one screen of them.
    pub(super) fn has_databases(&self) -> bool {
        self.databases.apart.is_some() || self.database_pane().is_some()
    }

    /// Whether they are in the tab on screen.
    pub(super) fn shows_databases(&self) -> bool {
        let tab = self.tab().filter(|_| self.home.is_none());
        tab.zip(self.database_pane())
            .is_some_and(|(tab, pane)| tab.state.contains(&pane))
    }

    /// Hear what they ask, when pane `id` has them.
    pub(super) fn follow_databases(&mut self, id: PaneId, window: &Window, cx: &mut Context<Self>) {
        let view = self.panes.get(&id).and_then(Pane::database_view);
        let Some(view) = view else {
            return;
        };
        let known = self.databases.heard.as_ref();
        if known.is_none_or(|(known, _)| *known != view) {
            let events = cx.subscribe_in(&view, window, Self::on_database_event);
            self.databases.heard = Some((view.downgrade(), events));
        }
    }

    fn on_database_event(
        &mut self,
        view: &Entity<DatabaseView>,
        event: &DatabaseEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DatabaseEvent::ToWindow => self.databases_to_window(view, window, cx),
            DatabaseEvent::ToPane => self.databases_to_pane(window, cx),
            DatabaseEvent::Ask(text) => {
                // From a window of its own, the composer is in this one; the
                // rows' own may be in front too.
                window.activate_window();
                self.ask_about_rows(text, window, cx);
            }
        }
    }

    /// Leave `text` in the composer in front, in sight and for the user to
    /// finish.
    fn ask_about_rows(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.insert_into_composer(text, window, cx) {
            if let Some(pane) = self.focused_pane() {
                self.uncover_pane(pane, window, cx);
            }
            return;
        }
        let none = language::text(cx, "workspace.table.no_agent");
        window.push_notification(Notification::info(none), cx);
    }

    fn databases_to_window(
        &mut self,
        view: &Entity<DatabaseView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.database_pane() else {
            return;
        };
        let space = self
            .pane_location(id)
            .map(|(space, _)| self.spaces[space].id);
        self.databases.apart = Some(InWindow {
            view: view.clone(),
            window: None,
            space,
            cwd: self.panes[&id].cwd.clone(),
        });
        self.take_pane_out(id, window, cx);
        view.update(cx, |view, cx| view.set_place(Place::Window, cx));
        let (made, gone) = (cx.weak_entity(), cx.weak_entity());
        let opened = move |own: AnyWindowHandle, cx: &mut App| {
            let wanted = made.update(cx, |this, _| {
                let there = this.databases.apart.as_mut();
                there.map(|it| it.window = Some(own)).is_some()
            });
            if !wanted.unwrap_or(false) {
                database::close_window(own, cx);
            }
        };
        let closed = move |own: WindowId, cx: &mut App| {
            let _ = gone.update(cx, |this, _| {
                let is_it = |it: &mut InWindow| it.window.is_some_and(|it| it.window_id() == own);
                this.databases.apart.take_if(is_it);
            });
        };
        let opening = database::open_window(view.clone(), window, opened, closed, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Err(error) = opening.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let failed = language::text(cx, "session.events.no_window");
                let note = Notification::warning(format!("{failed}: {error:#}"));
                window.push_notification(note, cx);
                this.databases_to_pane(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// They come back to a pane, a tab of its own in the workspace it left,
    /// and their window goes.
    fn databases_to_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(was) = self.databases.apart.take() else {
            return;
        };
        if let Some(own) = was.window {
            database::close_window(own, cx);
        }
        was.view
            .update(cx, |view, cx| view.set_place(Place::Pane, cx));
        let item = database::pane_item(was.view, cx);
        let id = self.register_built_pane(item, was.cwd, None, cx);
        self.follow_databases(id, window, cx);
        let mut spaces = self.spaces.iter();
        let space = spaces.position(|space| Some(space.id) == was.space);
        if let Some(space) = space {
            self.push_tab_in(space, id);
        } else if self.add_pane_tab(id, window, cx).is_none() {
            return;
        }
        window.activate_window();
        self.uncover_pane(id, window, cx);
        self.schedule_save(cx);
    }
}
