//! Move a stage's existing view between card and tree, never its page data.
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
