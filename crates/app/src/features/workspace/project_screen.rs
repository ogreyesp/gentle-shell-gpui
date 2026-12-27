//! The project's screen of a folder ([`ProjectView`]): one for each, in a
//! pane or in a window of its own. The window finds it wherever it is, moves
//! it from one to the other, tells it the conversations open in its folder,
//! and starts that folder's agents again once its switches were written.

use super::*;
use crate::features::project::{self, Conversation, Place, ProjectEvent, ProjectView};
use crate::features::remote;
use crate::shared::language;
use gentle_core::project_inventory::Scope;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Projects {
    /// Those in a window of their own.
    windows: Vec<InWindow>,
    /// The panes that had the keyboard, the last one first.
    used: Vec<PaneId>,
    /// What each screen asks, heard until it is gone: one closed while it
    /// writes its switches tells how that went after its place is.
    heard: Vec<(WeakEntity<ProjectView>, Subscription)>,
}

struct InWindow {
    view: Entity<ProjectView>,
    /// `None` while it opens.
    window: Option<AnyWindowHandle>,
    /// The workspace its pane was in, by its id.
    space: Option<u64>,
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || workspaces::root_key(a.to_path_buf()) == workspaces::root_key(b.to_path_buf())
}

impl Pane {
    pub(super) fn project_view(&self) -> Option<Entity<ProjectView>> {
        (self.item.kind == PaneKind::Project)
            .then(|| self.item.view.clone().downcast().ok())
            .flatten()
    }
}

impl Workspace {
    /// The project of what is in front: its agent's folder, else the
    /// workspace's. A file's or a terminal's own folder isn't one.
    pub(super) fn open_shown_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Its files are another machine's.
        if self.refuse_for_remote(None, window, cx) {
            return;
        }
        let agent = self.shown_session();
        let folder = agent.map_or_else(|| self.root(), |agent| agent.read(cx).cwd().clone());
        self.open_project(folder, window, cx);
    }

    /// The screen of `folder`: the one open, wherever it is, else a new tab.
    pub(super) fn open_project(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlay(window, cx);
        let mut windows = self.projects.windows.iter();
        if let Some(there) = windows.find(|it| same_folder(it.view.read(cx).folder(), &folder)) {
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
            panes
                .unwrap_or_default()
                .iter()
                .any(|pane| pane.kind == PaneKind::Project && same_folder(&pane.cwd, &folder))
        };
        let mut spaces = self.spaces.iter().enumerate();
        let unbuilt =
            spaces.find_map(|(space, entry)| Some((space, entry.tabs.iter().position(saved)?)));
        if self.project_pane(&folder, cx).is_none()
            && let Some((space, tab)) = unbuilt
        {
            self.ensure_tab_built(space, tab, window, cx);
        }
        match self.project_pane(&folder, cx) {
            Some(pane) => self.reveal_pane(pane, window, cx),
            None => self.open_tab(PaneKind::Project, folder, None, None, window, cx),
        }
    }

    /// The screen of the workspace at `index`. One already open shows where it
    /// is; a new one opens in that workspace.
    pub(super) fn open_space_project(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.spaces.get(index).map(|space| space.root.clone()) else {
            return;
        };
        if !self.has_project(&root, cx) {
            self.switch_workspace(index, window, cx);
        }
        self.open_project(root, window, cx);
    }

    /// Whether a project's screen is in the tab on screen.
    pub(super) fn shows_project(&self) -> bool {
        let tab = self.tab().filter(|_| self.home.is_none());
        tab.is_some_and(|tab| {
            tab.leaves().into_iter().any(|id| {
                let pane = self.panes.get(&id);
                pane.is_some_and(|pane| pane.item.kind == PaneKind::Project)
            })
        })
    }

    /// The pane that has the screen of `folder`.
    fn project_pane(&self, folder: &Path, cx: &App) -> Option<PaneId> {
        let mut panes = self.panes.iter();
        panes.find_map(|(id, pane)| {
            let view = pane.project_view()?;
            same_folder(view.read(cx).folder(), folder).then_some(*id)
        })
    }

    /// Whether the screen of `folder` is open: there is one for each.
    pub(super) fn has_project(&self, folder: &Path, cx: &App) -> bool {
        let mut windows = self.projects.windows.iter();
        windows.any(|it| same_folder(it.view.read(cx).folder(), folder))
            || self.project_pane(folder, cx).is_some()
    }

    /// Hear what the screen in pane `id` asks.
    pub(super) fn follow_project(&mut self, id: PaneId, window: &Window, cx: &mut Context<Self>) {
        let view = self.panes.get(&id).and_then(|pane| pane.project_view());
        let Some(view) = view else {
            return;
        };
        let heard = &mut self.projects.heard;
        heard.retain(|(view, _)| view.upgrade().is_some());
        if heard.iter().all(|(known, _)| *known != view) {
            let events = cx.subscribe_in(&view, window, Self::on_project_event);
            heard.push((view.downgrade(), events));
        }
    }

    fn on_project_event(
        &mut self,
        view: &Entity<ProjectView>,
        event: &ProjectEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ProjectEvent::ToWindow => self.project_to_window(view, window, cx),
            ProjectEvent::ToPane => self.project_to_pane(view, window, cx),
            ProjectEvent::Open(path) => {
                // From a window of its own, the file shows in this one.
                if view.read(cx).place() == Place::Window {
                    window.activate_window();
                }
                self.open_file(path.clone(), window, cx);
            }
            ProjectEvent::Conversations => self.tell_conversations(view, cx),
            ProjectEvent::NotApplied => {
                // Shown, it says so itself.
                let shown = self.project_views().any(|shown| shown == *view);
                if let Some(why) = view.read(cx).not_applied(cx).filter(|_| !shown) {
                    let title = view.read(cx).title(cx);
                    let note = Notification::warning(why).title(title).autohide(false);
                    window.push_notification(note, cx);
                }
            }
            ProjectEvent::Applied(scope) => {
                let folder = view.read(cx).folder().to_path_buf();
                let only = (*scope == Scope::Project).then_some(folder.as_path());
                for (_, agent) in self.agents_in(only, cx) {
                    agent.update(cx, |agent, cx| agent.reload_models(window, cx));
                }
            }
        }
    }

    /// The agents that run in `folder`, or in any with none, on this computer,
    /// each with its pane; a canvas's too.
    fn agents_in(&self, folder: Option<&Path>, cx: &App) -> Vec<(PaneId, Entity<SessionView>)> {
        let mut agents: Vec<_> = self
            .panes
            .keys()
            .filter_map(|id| Some((*id, self.pane_agent(*id, cx)?)))
            .filter(|(_, agent)| {
                let agent = agent.read(cx);
                let within = |cwd: &Path| folder.is_none_or(|folder| same_folder(cwd, folder));
                match agent.remote_session() {
                    None => within(agent.cwd()),
                    Some(at) => {
                        at.machine == gentle_core::remote_machines::THIS_MACHINE
                            && remote::session_cwd(at, cx).is_some_and(|cwd| within(&cwd))
                    }
                }
            })
            .collect();
        agents.sort_by_key(|(id, _)| *id);
        agents
    }

    /// Keep which pane has the keyboard. Called on every render.
    pub(super) fn note_used_pane(&mut self) {
        let Some(id) = self.focused_pane() else {
            return;
        };
        if self.projects.used.first() != Some(&id) {
            let panes = &self.panes;
            self.projects
                .used
                .retain(|used| *used != id && panes.contains_key(used));
            self.projects.used.insert(0, id);
        }
    }

    /// The conversations open in the screen's folder, the one last used
    /// first. The screen never reads a session itself: it can be in another
    /// window.
    fn tell_conversations(&self, view: &Entity<ProjectView>, cx: &mut App) {
        let folder = view.read(cx).folder().to_path_buf();
        let used = |id: PaneId| {
            let place = self.projects.used.iter().position(|used| *used == id);
            place.unwrap_or(usize::MAX)
        };
        let mut agents = self.agents_in(Some(&folder), cx);
        agents.sort_by_key(|(id, _)| used(*id));
        let open = agents
            .into_iter()
            .map(|(id, agent)| {
                let agent = agent.read(cx);
                let state = agent.scene_app();
                let window = state.window.filter(|window| *window > 0);
                let share = state.context;
                Conversation {
                    id,
                    title: agent.title().into(),
                    file: agent.conversation_here().0,
                    context: window.and_then(|window| {
                        let of_share = || share.map(|share| (share * window as f64) as u64);
                        let used = state.tokens.or_else(of_share)?;
                        Some((used as usize, window as usize))
                    }),
                }
            })
            .collect();
        view.update(cx, |view, cx| view.set_conversations(open, cx));
    }

    fn project_views(&self) -> impl Iterator<Item = Entity<ProjectView>> {
        let windows = self.projects.windows.iter().map(|it| it.view.clone());
        self.panes
            .values()
            .filter_map(Pane::project_view)
            .chain(windows)
    }

    /// The screens on a conversation follow what the sessions tell: once a
    /// second, with the titles.
    pub(super) fn refresh_projects(&self, cx: &mut App) {
        for view in self.project_views().collect::<Vec<_>>() {
            if view.read(cx).follows_conversations() {
                self.tell_conversations(&view, cx);
            }
        }
    }

    /// Tell each screen in a pane whether its tab is the one shown. Only
    /// changes do anything.
    pub(super) fn sync_projects(&self, cx: &mut App) {
        let tab = self.tab();
        for (id, pane) in &self.panes {
            if let Some(view) = pane.project_view() {
                let shown = tab.is_some_and(|tab| tab.state.contains(id));
                view.update(cx, |view, cx| view.set_on_screen(shown, cx));
            }
        }
    }

    /// Screens in windows of their own with switches not applied: the app
    /// quitting loses them as those in panes.
    pub(super) fn unsaved_project_windows(&self, cx: &App) -> usize {
        let windows = self.projects.windows.iter();
        windows.filter(|it| it.view.read(cx).unsaved()).count()
    }

    fn project_to_window(
        &mut self,
        view: &Entity<ProjectView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own = |pane: &Pane| pane.item.view.entity_id() == view.entity_id();
        let pane = self.panes.iter().find(|(_, pane)| own(pane));
        let Some(id) = pane.map(|(id, _)| *id) else {
            return;
        };
        let space = self
            .pane_location(id)
            .map(|(space, _)| self.spaces[space].id);
        self.projects.windows.push(InWindow {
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
                let mut windows = this.projects.windows.iter_mut();
                let there = windows.find(|it| it.view.entity_id() == which);
                there.map(|it| it.window = Some(own)).is_some()
            });
            if !wanted.unwrap_or(false) {
                project::close_window(own, cx);
            }
        };
        let closed = move |own: WindowId, cx: &mut App| {
            let _ = gone.update(cx, |this, _| {
                let is_it = |it: &InWindow| it.window.is_some_and(|it| it.window_id() == own);
                this.projects.windows.retain(|it| !is_it(it));
            });
        };
        let opening = project::open_window(view.clone(), window, opened, closed, cx);
        let view = view.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Err(error) = opening.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let failed = language::text(cx, "session.events.no_window");
                let note = Notification::warning(format!("{failed}: {error:#}"));
                window.push_notification(note, cx);
                this.project_to_pane(&view, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// The screen comes back to a pane, a tab of its own in the workspace it
    /// left, and its window goes.
    fn project_to_pane(
        &mut self,
        view: &Entity<ProjectView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut windows = self.projects.windows.iter();
        let Some(at) = windows.position(|it| it.view.entity_id() == view.entity_id()) else {
            return;
        };
        let was = self.projects.windows.remove(at);
        if let Some(own) = was.window {
            project::close_window(own, cx);
        }
        view.update(cx, |view, cx| view.set_place(Place::Pane, cx));
        let folder = view.read(cx).folder().to_path_buf();
        let item = project::pane_item(view.clone(), cx);
        let id = self.register_built_pane(item, folder, None, cx);
        self.follow_project(id, window, cx);
        let space = self
            .spaces
            .iter()
            .position(|space| Some(space.id) == was.space);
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
