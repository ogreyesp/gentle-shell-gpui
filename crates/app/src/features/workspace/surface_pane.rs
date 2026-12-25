//! A conversation's surface in a pane beside it: where the pane goes, and
//! how it leaves. The surface stays its session's (`genui/apart.rs`); the
//! pane never is an agent's, so [`Workspace::pane_agent`] finds none in it.

use super::*;
use crate::features::genui::{self, SurfacePane, SurfacePaneEvent};
use crate::shared::language;

#[cfg(test)]
mod tests;

impl Pane {
    pub(super) fn surface_view(&self) -> Option<Entity<SurfacePane>> {
        (self.item.kind == PaneKind::Surface)
            .then(|| self.item.view.clone().downcast().ok())
            .flatten()
    }
}

impl Workspace {
    pub(super) fn surface_pane(&self, id: PaneId) -> Option<Entity<SurfacePane>> {
        self.panes.get(&id)?.surface_view()
    }

    /// Put `view`, with a surface of the agent in pane `owner`, beside it: on
    /// the right, below when only that leaves both their room, else in a tab
    /// of its own.
    pub(super) fn show_surface_pane(
        &mut self,
        owner: PaneId,
        view: &Entity<SurfacePane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = match (self.pane_agent(owner, cx), self.panes.get(&owner)) {
            (Some(agent), _) => agent.read(cx).cwd().clone(),
            (None, Some(pane)) => self.pane_cwd(pane, cx),
            (None, None) => self.root(),
        };
        // One that waits for this surface has it now.
        let waiting = self.waiting_panes(cx).into_iter().find(|(_, waiting)| {
            let (waiting, view) = (waiting.read(cx), view.read(cx));
            waiting.id() == view.id()
                && waiting
                    .file()
                    .zip(view.file())
                    .is_some_and(|(a, b)| same_file(a, b))
        });
        let pane = self.register_surface_pane(view, cwd, window, cx);
        if let Some((id, _)) = waiting
            && let Some(new) = self.panes.remove(&pane)
        {
            self.panes.insert(id, new);
            self.reveal_pane(id, window, cx);
            return;
        }
        if !self.tab().is_some_and(|tab| tab.state.contains(&owner)) {
            self.reveal_pane(owner, window, cx);
        }
        match self.room_beside(owner, window) {
            Some(axis) => self.split_built_pane(owner, pane, axis, false, window, cx),
            None => self.push_pane_tab(pane, window, cx),
        }
    }

    fn register_surface_pane(
        &mut self,
        view: &Entity<SurfacePane>,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        let shown = view.clone();
        let item = PaneItem {
            kind: PaneKind::Surface,
            view: view.clone().into(),
            focus: view.read(cx).focus_handle(),
            title: Rc::new(move |cx: &App| shown.read(cx).title(cx)),
            // What isn't sent stays with the surface's session.
            unsaved: None,
        };
        let id = self.register_built_pane(item, cwd, None, cx);
        let events = cx.subscribe_in(view, window, Self::on_surface_pane_event);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane._subscriptions.push(events);
        }
        id
    }

    fn on_surface_pane_event(
        &mut self,
        view: &Entity<SurfacePane>,
        event: &SurfacePaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own = |pane: &Pane| pane.item.view.entity_id() == view.entity_id();
        let Some(id) = self
            .panes
            .iter()
            .find_map(|(id, pane)| own(pane).then_some(*id))
        else {
            return;
        };
        match event {
            SurfacePaneEvent::Gone => self.take_pane_out(id, window, cx),
            SurfacePaneEvent::Reveal => self.reveal_pane(id, window, cx),
            SurfacePaneEvent::Open => self.open_surface_conversation(id, view, window, cx),
            SurfacePaneEvent::Changed => {
                let Some(pane) = self.panes.get_mut(&id) else {
                    return;
                };
                pane.sync_chrome(cx);
                // The keyboard was on the pane: it goes on in what it shows.
                if self.focused_pane() == Some(id)
                    && self.panes[&id].item.focus.contains_focused(window, cx)
                {
                    self.focus_active(window, cx);
                }
                self.schedule_save(cx);
                // Changed while the window was drawn, it asked for no frame.
                App::notify(cx, view.entity_id());
                cx.notify();
            }
        }
    }

    /// The panes with no surface yet.
    fn waiting_panes(&self, cx: &App) -> Vec<(PaneId, Entity<SurfacePane>)> {
        let view = |(id, pane): (&PaneId, &Pane)| Some((*id, pane.surface_view()?));
        let mut waiting: Vec<_> = self.panes.iter().filter_map(view).collect();
        waiting.retain(|(_, view)| view.read(cx).waits());
        waiting
    }

    /// The pane whose agent has the conversation `file`.
    fn conversation_pane(&self, file: &Path, cx: &App) -> Option<PaneId> {
        self.panes.keys().copied().find(|id| {
            self.pane_agent(*id, cx).is_some_and(|agent| {
                let agent = agent.read(cx);
                let shown = agent.launching_session().cloned();
                let shown = shown.or_else(|| agent.session_file());
                shown.is_some_and(|shown| same_file(&shown, file))
            })
        })
    }

    /// Each pane that waits gets its surface from the tab that has its
    /// conversation loaded.
    pub(super) fn fill_surface_panes(&self, cx: &mut App) {
        for (_, view) in self.waiting_panes(cx) {
            let file = view.read(cx).file().cloned();
            let agent = file
                .and_then(|file| self.conversation_pane(&file, cx))
                .and_then(|pane| self.pane_agent(pane, cx));
            if let Some(agent) = agent {
                agent.update(cx, |agent, cx| agent.fill_surface_pane(&view, cx));
            } else {
                view.update(cx, |view, cx| view.unloaded(cx));
            }
        }
    }

    /// The pane `saved` describes, waiting for its conversation unless a tab
    /// has it loaded; `None` when it names no surface of a conversation that
    /// is still there.
    pub(super) fn restore_surface_pane(
        &mut self,
        saved: &SavedPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        let id = saved
            .surface
            .clone()
            .filter(|id| genui::is_surface_id(id))?;
        let file = saved.session.clone();
        let file = file.filter(|file| panes::may_resume(file, &saved.cwd))?;
        let title = saved.title.clone().unwrap_or_default();
        let view = cx.new(|cx| SurfacePane::new(id, Some(file), title, cx));
        // Once it is in its tab.
        cx.defer_in(window, |this, _, cx| this.fill_surface_panes(cx));
        Some(self.register_surface_pane(&view, saved.cwd.clone(), window, cx))
    }

    /// The button of a pane that waits: the tab that has its conversation, or
    /// a new one beside the pane.
    fn open_surface_conversation(
        &mut self,
        id: PaneId,
        view: &Entity<SurfacePane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = view.read(cx).file().cloned() else {
            return;
        };
        // The tab that has it may not have been shown since the app opened.
        let unbuilt = self.spaces.iter().enumerate().find_map(|(space, entry)| {
            let has = |tab: &Tab| {
                let saved = tab.state.unbuilt().map(|saved| saved.layout.leaves());
                saved.unwrap_or_default().iter().any(|pane| {
                    let shown = pane.conversation();
                    shown.is_some_and(|shown| same_file(shown, &file))
                })
            };
            Some((space, entry.tabs.iter().position(has)?))
        });
        if self.conversation_pane(&file, cx).is_none()
            && let Some((space, tab)) = unbuilt
        {
            self.ensure_tab_built(space, tab, window, cx);
        }
        if let Some(open) = self.conversation_pane(&file, cx) {
            self.reveal_pane(open, window, cx);
            return;
        }
        let cwd = self.panes[&id].cwd.clone();
        if !panes::may_resume(&file, &cwd) {
            let gone = language::text(cx, "workspace.surface.no_conversation");
            window.push_notification(Notification::warning(gone), cx);
            return;
        }
        let agent = self.new_agent_pane(cwd, None, Some(file), false, window, cx);
        self.reveal_pane(id, window, cx);
        match self.room_beside(id, window) {
            Some(axis) => self.split_built_pane(id, agent, axis, true, window, cx),
            None => self.push_pane_tab(agent, window, cx),
        }
        self.start_shown(window, cx);
    }

    /// Where a pane beside `pane`, of the shown tab, leaves both their room.
    fn room_beside(&self, pane: PaneId, window: &Window) -> Option<SplitAxis> {
        let (w, h) = self.measured_pane(pane, window)?;
        [SplitAxis::Horizontal, SplitAxis::Vertical]
            .into_iter()
            .find(|axis| fits_split(*axis, w, h))
    }
}

/// Whether two paths name one conversation: its server can spell it another
/// way than the one it was opened by.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || workspaces::root_key(a.to_path_buf()) == workspaces::root_key(b.to_path_buf())
}
