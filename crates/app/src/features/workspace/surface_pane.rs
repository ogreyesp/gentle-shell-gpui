//! A conversation's surface in a pane beside it: where the pane goes, and
//! how it leaves. The surface stays its session's (`genui/apart.rs`); the
//! pane never is an agent's, so [`Workspace::pane_agent`] finds none in it.

use super::*;
use crate::features::genui::{self, SurfacePane, SurfacePaneEvent};
use crate::features::remote;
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

    /// The pane whose agent has the conversation `file`: by that file, or by
    /// the session `served` it runs in while its file isn't known.
    fn conversation_pane(&self, file: &Path, served: Option<&str>, cx: &App) -> Option<PaneId> {
        self.panes.keys().copied().find(|id| {
            self.pane_agent(*id, cx).is_some_and(|agent| {
                let (own, runs_in) = agent.read(cx).conversation_here();
                is_it(own.as_ref(), runs_in, file, served)
            })
        })
    }

    /// Whether an agent may be started on the conversation `file`, last seen
    /// in the session `served`: every way a surface's pane leads to one asks
    /// here. `Ok`: no, that pane has it or is to have it: its agent does, it
    /// is a canvas saved with it and no agent open, or its tab wasn't shown
    /// since the app opened (it is built for this). `Err`: yes, following
    /// that session, which this machine's server runs with no tab, if any.
    pub(super) fn holder(
        &mut self,
        file: &Path,
        served: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<PaneId, Option<String>> {
        let kept = kept_session(file, served, cx);
        let served = kept.as_deref();
        let built = |this: &Self, cx: &App| {
            let canvas = |id: &PaneId| {
                let own = this.panes[id].session_file.as_ref();
                own.is_some_and(|own| same_file(own, file) && own.exists())
                    && this.canvas_view(*id).is_some()
                    && this.pane_agent(*id, cx).is_none()
            };
            this.conversation_pane(file, served, cx)
                .or_else(|| this.panes.keys().copied().find(canvas))
        };
        if let Some(id) = built(self, cx) {
            return Ok(id);
        }
        let has = |tab: &Tab| {
            let saved = tab.state.unbuilt().map(|saved| saved.layout.leaves());
            saved.unwrap_or_default().iter().any(|pane| {
                let runs_in = pane.holds().map(String::as_str);
                is_it(pane.conversation(), runs_in, file, served)
            })
        };
        let unbuilt = self
            .spaces
            .iter()
            .enumerate()
            .find_map(|(space, entry)| Some((space, entry.tabs.iter().position(has)?)));
        if let Some((space, tab)) = unbuilt {
            self.ensure_tab_built(space, tab, window, cx);
            if let Some(id) = built(self, cx) {
                return Ok(id);
            }
        }
        // One a tab has by now goes on with another conversation.
        Err(kept.filter(|id| !self.served_here(cx).contains(id)))
    }

    /// Show the conversation `file` in `pane`, which has it ([`Self::holder`]):
    /// over a canvas, its agent opens on it.
    pub(super) fn show_holder(
        &mut self,
        pane: PaneId,
        file: PathBuf,
        served: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_pane(pane, window, cx);
        if let Some(canvas) = self.canvas_view(pane) {
            let served = kept_session(&file, served, cx);
            canvas.update(cx, |canvas, cx| canvas.show_agent(file, served, window, cx));
        }
    }

    /// `agent` is about to close: the panes that wait for its conversation
    /// keep the session it runs in too, which can go on without a tab.
    pub(super) fn remember_served(&self, agent: &Entity<SessionView>, cx: &mut App) {
        let (Some(file), served) = agent.read(cx).conversation_here() else {
            return;
        };
        let served = served.map(str::to_string);
        for (_, view) in self.waiting_panes(cx) {
            if view
                .read(cx)
                .file()
                .is_some_and(|own| same_file(own, &file))
            {
                view.update(cx, |view, _| view.serve(served.as_deref()));
            }
        }
    }

    /// Each pane that waits gets its surface from the tab that has its
    /// conversation loaded.
    pub(super) fn fill_surface_panes(&self, cx: &mut App) {
        for (_, view) in self.waiting_panes(cx) {
            let own = view.read(cx);
            let agent = own
                .file()
                .and_then(|file| self.conversation_pane(file, own.served(), cx))
                .and_then(|pane| self.pane_agent(pane, cx));
            if let Some(agent) = agent {
                let (_, served) = agent.read(cx).conversation_here();
                let served = served.map(str::to_string);
                view.update(cx, |view, _| view.serve(served.as_deref()));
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
        let served = saved.served.clone();
        let view = cx.new(|cx| SurfacePane::new(id, Some(file), served, title, cx));
        // Once it is in its tab.
        cx.defer_in(window, |this, _, cx| this.fill_surface_panes(cx));
        Some(self.register_surface_pane(&view, saved.cwd.clone(), window, cx))
    }

    /// The button of a pane that waits: what has its conversation, or a new
    /// tab for it beside the pane.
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
        let served = view.read(cx).served().map(str::to_string);
        let follow = match self.holder(&file, served.as_deref(), window, cx) {
            Ok(pane) => return self.show_holder(pane, file, served.as_deref(), window, cx),
            Err(follow) => follow,
        };
        let cwd = self.panes[&id].cwd.clone();
        if !panes::may_resume(&file, &cwd) {
            let gone = language::text(cx, "workspace.surface.no_conversation");
            window.push_notification(Notification::warning(gone), cx);
            return;
        }
        // A canvas whose agent is on another one by now isn't saved with it.
        for pane in self.panes.values_mut() {
            let own = pane.session_file.as_ref();
            if pane.session.is_none() && own.is_some_and(|own| same_file(own, &file)) {
                pane.session_file = None;
            }
        }
        let agent = self.new_agent_pane(cwd, None, Some(file), false, window, cx);
        if let Some(agent) = self.pane_agent(agent, cx) {
            agent.update(cx, |agent, _| agent.follow_served(follow));
        }
        self.reveal_pane(id, window, cx);
        match self.room_beside(id, window) {
            Some(axis) => self.split_built_pane(id, agent, axis, true, window, cx),
            None => self.push_pane_tab(agent, window, cx),
        }
        self.start_shown(window, cx);
    }

    /// Whether `panes`, which close, are only surfaces that can't be brought
    /// back: there is nothing to offer, and the notice would name what was
    /// closed before.
    pub(super) fn only_lost_surfaces(&self, panes: &[PaneId], cx: &App) -> bool {
        panes
            .iter()
            .all(|id| self.surface_pane(*id).is_some() && self.saved_pane(*id, cx).is_none())
    }

    /// Where a pane beside `pane`, of the shown tab, leaves both their room.
    fn room_beside(&self, pane: PaneId, window: &Window) -> Option<SplitAxis> {
        let (w, h) = self.measured_pane(pane, window)?;
        [SplitAxis::Horizontal, SplitAxis::Vertical]
            .into_iter()
            .find(|axis| fits_split(*axis, w, h))
    }
}

/// The session of this machine's server that runs the conversation `file`: the
/// one it lists with that file, else `served`, where it was last seen (one
/// closed a moment ago is kept but not listed), unless it is listed with
/// another. Whether it is still there is known when an agent starts
/// (`remote::start_here`).
fn kept_session(file: &Path, served: Option<&str>, cx: &App) -> Option<String> {
    let here = remote::get(cx).and_then(|remote| {
        let mut machines = remote.machines().iter();
        machines.find(|machine| machine.saved.is_this_machine())
    });
    let mut other = false;
    for session in here.iter().flat_map(|machine| &machine.sessions) {
        let own = session.session_file.as_ref();
        match own.map(|own| same_file(Path::new(own), file)) {
            Some(true) => return Some(session.id.clone()),
            Some(false) => other |= Some(session.id.as_str()) == served,
            None => {}
        }
    }
    served.filter(|_| !other).map(str::to_string)
}

/// Whether the conversation saved in `own`, which runs in the session
/// `runs_in`, is `file`'s: the session `served` tells while its file isn't
/// known.
fn is_it(own: Option<&PathBuf>, runs_in: Option<&str>, file: &Path, served: Option<&str>) -> bool {
    match own {
        Some(own) => same_file(own, file),
        None => served.is_some() && runs_in == served,
    }
}

/// Whether two paths name one conversation: its server can spell it another
/// way than the one it was opened by.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || workspaces::root_key(a.to_path_buf()) == workspaces::root_key(b.to_path_buf())
}
