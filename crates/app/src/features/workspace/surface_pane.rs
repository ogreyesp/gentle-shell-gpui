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
    /// The agents' pages in panes, each with its pane.
    fn paned_pages(&self, cx: &App) -> Vec<(PaneId, Entity<genui::HtmlView>)> {
        let page = |(id, pane): (&PaneId, &Pane)| {
            let view = pane.surface_view()?;
            Some((*id, view.read(cx).page()?.clone()))
        };
        self.panes.iter().filter_map(page).collect()
    }

    /// A page is drawn above the whole window: only one in a pane of `shown`
    /// may show, the others being behind something or in a tab behind.
    pub(super) fn sync_paned_pages(&self, shown: impl Fn(PaneId) -> bool, cx: &mut App) {
        for (id, page) in self.paned_pages(cx) {
            page.update(cx, |page, cx| {
                page.set_obscured(!shown(id), cx);
                // With cards, [`Self::cover_paned_pages`] says it.
                if self.stages.is_empty() {
                    page.set_under_card(false, cx);
                }
            });
        }
    }

    /// Hide the pages in panes under `above`: the browser's cards, and what
    /// their headers open.
    pub(super) fn cover_paned_pages(&self, above: &[Bounds<Pixels>], cx: &mut App) {
        for (_, page) in self.paned_pages(cx) {
            page.update(cx, |page, cx| {
                let at = page.page_bounds();
                let under = at.is_some_and(|at| above.iter().any(|card| card.intersects(&at)));
                page.set_under_card(under, cx);
            });
        }
    }

    /// The pane of the shown tab whose page is being typed in: GPUI keeps the
    /// keyboard where it was.
    pub(super) fn typed_page_pane(&self, cx: &App) -> Option<PaneId> {
        let tab = self.tab()?;
        let mut pages = self.paned_pages(cx).into_iter();
        let typed =
            pages.find(|(id, page)| tab.state.contains(id) && page.read(cx).has_keyboard(cx));
        typed.map(|(id, _)| id)
    }

    pub(super) fn surface_pane(&self, id: PaneId) -> Option<Entity<SurfacePane>> {
        self.panes.get(&id)?.surface_view()
    }

    /// Put `view`, with a surface of the agent in pane `owner`, beside it: on
    /// the right, below when only that leaves both their room, else in a tab
    /// of its own. Back from a window, where it was before it.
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
            let here = waiting.file().zip(view.file());
            waiting.id() == view.id()
                && match (waiting.elsewhere(), view.elsewhere()) {
                    (None, None) => here.is_some_and(|(a, b)| same_file(a, b)),
                    (waiting, view) => waiting == view,
                }
        });
        let pane = self.register_surface_pane(view, cwd, window, cx);
        if let Some((id, _)) = waiting
            && let Some(new) = self.panes.remove(&pane)
        {
            self.panes.insert(id, new);
            self.reveal_pane(id, window, cx);
            return;
        }
        let seat = view.read(cx).seat().take();
        if seat.is_some_and(|seat| self.sit_back(pane, &seat)) {
            self.reveal_pane(pane, window, cx);
            return self.schedule_save(cx);
        }
        match self.room_beside(owner, window) {
            Some(axis) => self.split_built_pane(owner, pane, axis, false, window, cx),
            None => self.push_pane_tab(pane, window, cx),
        }
    }

    pub(super) fn register_surface_pane(
        &mut self,
        view: &Entity<SurfacePane>,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        view.update(cx, |view, _| view.set_folder(cwd.clone()));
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
            SurfacePaneEvent::Gone => {
                view.read(cx).seat().replace(Some(self.seat_of(id)));
                self.take_pane_out(id, window, cx)
            }
            SurfacePaneEvent::Reveal => self.reveal_pane(id, window, cx),
            SurfacePaneEvent::Open => {
                if let Some(file) = view.read(cx).file().cloned() {
                    let cwd = self.panes[&id].cwd.clone();
                    self.go_to_conversation(file, cwd, Some(id), window, cx);
                }
            }
            SurfacePaneEvent::ToWindow => self.surface_to_window(view, window, cx),
            SurfacePaneEvent::ToPane => {}
            SurfacePaneEvent::Say(result) => {
                window.push_notification(super::artifacts::note_of(result), cx)
            }
            SurfacePaneEvent::Table(rows) => {
                self.open_table_of(view, rows, Some(id), window, cx);
            }
            SurfacePaneEvent::Web(url) => {
                self.open_web(url.clone(), Some(id), true, window, cx);
            }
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

    /// The pane whose agent has the conversation `file`.
    pub(super) fn conversation_pane(&self, file: &Path, cx: &App) -> Option<PaneId> {
        let listed = listed_session(file, cx);
        self.panes.keys().copied().find(|id| {
            self.pane_agent(*id, cx).is_some_and(|agent| {
                let (own, runs_in) = agent.read(cx).conversation_here();
                is_it(own.as_ref(), runs_in, file, listed.as_deref())
            })
        })
    }

    /// The pane that follows the conversation `file` of the machine with the
    /// key `machine`.
    pub(super) fn conversation_pane_there(
        &self,
        file: &Path,
        machine: &str,
        cx: &App,
    ) -> Option<PaneId> {
        self.panes.keys().copied().find(|id| {
            self.pane_agent(*id, cx).is_some_and(|agent| {
                let (own, on) = agent.read(cx).conversation_there();
                own.as_deref() == Some(file) && on == Some(machine)
            })
        })
    }

    /// The pane that has the conversation `file` or is to have it, so that no
    /// second agent starts on it: its agent does (running, starting, or not
    /// able to), or it is one in a tab not shown since the app opened, which
    /// is built for this; else, with `canvases`, a canvas saved with it whose
    /// agent isn't open. With `None`, the server says whether it still runs it
    /// when it is asked to open that file.
    pub(super) fn holder(
        &mut self,
        file: &Path,
        canvases: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        let listed = listed_session(file, cx);
        let kinds: &[_] = match canvases {
            true => &[PaneKind::Agent, PaneKind::Canvas],
            false => &[PaneKind::Agent],
        };
        for kind in kinds {
            let built = |this: &Self, cx: &App| match kind {
                PaneKind::Agent => this.conversation_pane(file, cx),
                _ => this.panes.keys().copied().find(|id| {
                    let own = this.panes[id].session_file.as_ref();
                    own.is_some_and(|own| same_file(own, file) && own.exists())
                        && this.canvas_view(*id).is_some()
                        && this.pane_agent(*id, cx).is_none()
                }),
            };
            if let Some(id) = built(self, cx) {
                return Some(id);
            }
            let has = |tab: &Tab| {
                let saved = tab.state.unbuilt().map(|saved| saved.layout.leaves());
                saved.unwrap_or_default().iter().any(|pane| {
                    let (own, runs_in) = (pane.session.as_ref(), pane.served.as_deref());
                    pane.kind == *kind && is_it(own, runs_in, file, listed.as_deref())
                })
            };
            let mut spaces = self.spaces.iter().enumerate();
            let unbuilt =
                spaces.find_map(|(space, entry)| Some((space, entry.tabs.iter().position(has)?)));
            if let Some((space, tab)) = unbuilt {
                self.ensure_tab_built(space, tab, window, cx);
                if let Some(id) = built(self, cx) {
                    return Some(id);
                }
            }
        }
        None
    }

    /// Show the conversation `file` in `pane`, which has it ([`Self::holder`]):
    /// over a canvas, its agent opens on it; one that couldn't start tries
    /// again.
    pub(super) fn show_holder(
        &mut self,
        pane: PaneId,
        file: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_pane(pane, window, cx);
        if let Some(canvas) = self.canvas_view(pane) {
            let follow = self.untabbed_session(&file, cx);
            canvas.update(cx, |canvas, cx| canvas.show_agent(file, follow, window, cx));
        }
        if let Some(agent) = self.pane_agent(pane, cx) {
            agent.update(cx, |agent, cx| agent.retry_failed(window, cx));
        }
    }

    /// The session this machine's server lists with `file`, to follow: one a
    /// tab has goes on with another conversation by now.
    fn untabbed_session(&self, file: &Path, cx: &App) -> Option<String> {
        listed_session(file, cx).filter(|id| !self.served_here(cx).contains(id))
    }

    /// Each pane that waits gets its surface from the tab that has its
    /// conversation loaded.
    pub(super) fn fill_surface_panes(&self, cx: &mut App) {
        let panes = self.waiting_panes(cx).into_iter().map(|(_, view)| view);
        for view in panes.chain(self.waiting_windows(cx)) {
            self.fill_surface(&view, cx);
        }
    }

    /// The pane `saved` describes, with what the library keeps of it or
    /// waiting for its conversation, unless a tab has it loaded; `None` when
    /// it names no surface of the library nor of a conversation that is still
    /// there.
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
        let there = (file.as_ref()).is_some_and(|file| panes::may_resume(file, &saved.cwd));
        let title = saved.title.clone().unwrap_or_default();
        let view = cx.new(|cx| {
            let mut view = SurfacePane::new(id, file, title, cx);
            view.set_folder(saved.cwd.clone());
            view
        });
        if !view.update(cx, |view, cx| view.show_saved(cx)) && !there {
            return None;
        }
        // Once it is in its tab.
        cx.defer_in(window, |this, _, cx| this.fill_surface_panes(cx));
        Some(self.register_surface_pane(&view, saved.cwd.clone(), window, cx))
    }

    /// Show the conversation `file`, of the project `cwd`: what has it, or a
    /// new tab for it beside the pane `from`, one with its surface.
    pub(super) fn go_to_conversation(
        &mut self,
        file: PathBuf,
        cwd: PathBuf,
        from: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = self.holder(&file, true, window, cx) {
            return self.show_holder(pane, file, window, cx);
        }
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
                pane.had_messages = false;
            }
        }
        let follow = self.untabbed_session(&file, cx);
        let agent = self.new_agent_pane(cwd, None, Some(file), false, window, cx);
        if let Some(agent) = self.pane_agent(agent, cx) {
            agent.update(cx, |agent, _| agent.follow_served(follow));
        }
        if let Some(from) = from {
            self.reveal_pane(from, window, cx);
        }
        let room = from.and_then(|from| Some((from, self.room_beside(from, window)?)));
        match room {
            Some((from, axis)) => self.split_built_pane(from, agent, axis, true, window, cx),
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
    pub(super) fn room_beside(&self, pane: PaneId, window: &Window) -> Option<SplitAxis> {
        let (w, h) = self.measured_pane(pane, window)?;
        [SplitAxis::Horizontal, SplitAxis::Vertical]
            .into_iter()
            .find(|axis| fits_split(*axis, w, h))
    }
}

/// The session this machine's server lists with the conversation `file`.
fn listed_session(file: &Path, cx: &App) -> Option<String> {
    let mut machines = remote::get(cx)?.machines().iter();
    let here = machines.find(|machine| machine.saved.is_this_machine())?;
    let session = here.sessions.iter().find(|session| {
        let own = session.session_file.as_ref();
        own.is_some_and(|own| same_file(Path::new(own), file))
    })?;
    Some(session.id.clone())
}

/// Whether the conversation saved in `own`, which runs in the session
/// `runs_in`, is `file`'s: the session `listed` with that one tells while its
/// file isn't known.
fn is_it(own: Option<&PathBuf>, runs_in: Option<&str>, file: &Path, listed: Option<&str>) -> bool {
    match own {
        Some(own) => same_file(own, file),
        None => listed.is_some() && runs_in == listed,
    }
}

/// Whether two paths name one file: a conversation's server can spell it
/// another way than the one it was opened by.
pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    a == b || workspaces::root_key(a.to_path_buf()) == workspaces::root_key(b.to_path_buf())
}
