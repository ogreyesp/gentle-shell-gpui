//! Move a stage's existing view between card and tree, never its page data;
//! and what a pane shows between its place and a window of its own.
use super::*;
use crate::features::browser::BrowserPanel;

impl Workspace {
    pub(super) fn promote_browser(
        &mut self,
        panel: &Entity<BrowserPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if panel.read(cx).pane().is_some() {
            return;
        }
        let item = BrowserPanel::pane_item(panel, cx);
        let pane = self.register_built_pane(item, self.active_cwd(cx), None, cx);
        panel.update(cx, |panel, cx| panel.set_pane(Some(pane), cx));
        let target = self.focused_pane().and_then(|focus| {
            let (w, h) = self.measured_pane(focus, window)?;
            Some((focus, tile_axis(w, h)?))
        });
        if let Some((focused, axis)) = target {
            self.split_built_pane(focused, pane, axis, false, window, cx);
        } else {
            self.push_pane_tab(pane, window, cx);
        }
        self.tile_stages(window, cx);
    }

    /// The size at 100 % of a pane of the shown tab, as the docks leave it.
    pub(super) fn measured_pane(&self, pane: PaneId, window: &Window) -> Option<(f32, f32)> {
        let (mut width, height) = self.pane_area(window);
        let (measured, _) = self.browser_dock_room.get();
        if measured > 0. {
            width = measured;
        }
        let scale = f32::from(window.rem_size()) / 16.;
        let mut leaves = Vec::new();
        leaf_sizes(
            self.tab()?.built_tree()?,
            width / scale,
            height / scale,
            &mut leaves,
        );
        let (_, w, h) = leaves.into_iter().find(|(id, ..)| *id == pane)?;
        Some((w, h))
    }

    pub(super) fn detach_browser(
        &mut self,
        panel: &Entity<BrowserPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = panel.read(cx).pane() else {
            return;
        };
        panel.update(cx, |p, cx| p.set_pane(None, cx));
        self.take_pane_out(pane, window, cx);
    }

    /// Where pane `id` is, to put back what it shows ([`Self::put_back`]).
    pub(super) fn seat_of(&self, id: PaneId) -> Seat {
        let space = self.pane_location(id).map(|(s, t)| (&self.spaces[s], t));
        let tab = space.and_then(|(space, tab)| {
            let tab = &space.tabs[tab];
            Some((tab.id, tab.built_tree()?.clone(), id))
        });
        Seat {
            space: space.map(|(space, _)| space.id),
            tab,
        }
    }

    /// Whether the tab of `seat` is still there: pane `id` goes to it then,
    /// beside what it had beside it.
    pub(super) fn sit_back(&mut self, id: PaneId, seat: &Seat) -> bool {
        let Some((tab, before, was)) = &seat.tab else {
            return false;
        };
        let mut tabs = self.spaces.iter_mut().flat_map(|space| &mut space.tabs);
        let own = tabs.find(|own| own.id == *tab);
        let Some(tree) = own.and_then(Tab::built_tree_mut) else {
            return false;
        };
        tree.put_back(before, was, id);
        true
    }

    /// Pane `id`, back from a window, shows where it was: in its tab or, when
    /// that one is gone, in one of its own in the workspace it left.
    pub(super) fn put_back(
        &mut self,
        id: PaneId,
        seat: Seat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sit_back(id, &seat) {
            let mut spaces = self.spaces.iter();
            if let Some(space) = spaces.position(|own| Some(own.id) == seat.space) {
                self.push_tab_in(space, id);
            } else if self.add_pane_tab(id, window, cx).is_none() {
                return;
            }
        }
        window.activate_window();
        self.uncover_pane(id, window, cx);
        self.schedule_save(cx);
    }

    /// Say which views share their tab, for their headers to have a way of
    /// closing them. Called on every render.
    pub(super) fn sync_sharing(&self, cx: &mut Context<Self>) {
        let tabs = self.spaces.iter().flat_map(|space| &space.tabs);
        let split = tabs.filter(|tab| tab.is_built() && tab.state.len() > 1);
        let panes = split.flat_map(Tab::leaves);
        let views = panes.filter_map(|id| {
            let pane = self.panes.get(&id)?;
            // An agent's header has none.
            (pane.session.is_none()).then(|| pane.item.view.entity_id())
        });
        crate::shared::pane::set_sharing(cx.entity_id(), views.collect(), cx);
    }

    /// Take the leaf out of its actual tab (not necessarily the shown one),
    /// what it shows being somewhere else. Removing its last leaf removes the
    /// tab, not the workspace. A surface can go by itself, while the person
    /// types somewhere else: the keyboard stays there.
    pub(super) fn take_pane_out(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((space, index)) = self.pane_location(pane) else {
            return;
        };
        let shown =
            self.home.is_none() && self.current == space && self.spaces[space].active == index;
        let elsewhere = window.focused(cx).filter(|_| {
            let surface = self.panes[&pane].surface_view();
            surface.is_some_and(|view| !view.read(cx).focus_handle().contains_focused(window, cx))
        });
        let emptied = !self.spaces[space].tabs[index].state.remove_pane(&pane);
        if emptied {
            self.spaces[space].tabs.remove(index);
            tab_panel::after_removal(&mut self.spaces[space], index);
            self.prune_tab_selection(cx);
        }
        self.panes.remove(&pane);
        if shown {
            if emptied && !self.spaces[space].tabs.is_empty() {
                self.activate(self.spaces[space].active, window, cx);
            } else {
                self.focus_active(window, cx);
            }
            if let Some(focus) = elsewhere {
                focus.focus(window, cx);
            }
        }
        self.schedule_save(cx);
        cx.notify();
    }
}
