//! The databases ([`DatabaseView`]): one screen for the app, of no project.
//! It shows over the panes as the Command center does ([`Home`]), or in a
//! window of its own; behind something else it goes on. What an older version
//! saved of it as a pane goes away here, and the questions about its rows go
//! to the conversation last shown.

use std::cmp::Reverse;

use super::*;
use crate::features::database::{self, AskTo, DatabaseEvent, DatabaseView, Place};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Databases {
    /// Made the first time it shows, and kept.
    screen: Option<Screen>,
    /// While it is in a window of its own; that one is none as it opens.
    apart: Option<Option<AnyWindowHandle>>,
    behind: Behind,
    /// Who had the keyboard there.
    keyboard: Option<WeakFocusHandle>,
}

struct Screen {
    view: Entity<DatabaseView>,
    /// What it asks, and the keyboard going somewhere else.
    _heard: [Subscription; 2],
}

/// What was on screen when they showed.
enum Behind {
    /// None: there was no tab.
    Tab(Option<CameFrom>),
    CommandCenter,
}

impl Default for Behind {
    fn default() -> Self {
        Self::Tab(None)
    }
}

impl Databases {
    #[cfg(test)]
    fn view(&self) -> Option<Entity<DatabaseView>> {
        self.screen.as_ref().map(|screen| screen.view.clone())
    }

    /// The tab behind them, for the Command center shown over them to go back
    /// to; none when it was the Command center.
    pub(super) fn tab_behind(&self) -> Option<Option<CameFrom>> {
        match &self.behind {
            Behind::Tab(from) => Some(from.clone()),
            Behind::CommandCenter => None,
        }
    }

    /// Who had the keyboard there is gone.
    pub(super) fn forget_keyboard(&mut self) {
        self.keyboard = None;
    }
}

/// Take out of `state` the panes that 98f39eb1 and older saved of them, with
/// the tabs that had nothing else. The rest is told by its place: what points
/// at one follows it.
pub(super) fn take_out(state: &mut SavedState) {
    use gentle_core::workspaces::active_after_removals;
    let is_it = |pane: &SavedPane| pane.kind == PaneKind::Database;
    for (at, space) in state.workspaces.iter_mut().enumerate() {
        let mut gone = Vec::new();
        let tabs = std::mem::take(&mut space.tabs);
        let before = tabs.len();
        for (place, mut tab) in tabs.into_iter().enumerate() {
            let panes = tab.layout.leaves();
            let own: Vec<usize> = (0..panes.len()).filter(|ix| is_it(&panes[*ix])).collect();
            let now = place - gone.len();
            for message in &mut state.command_center {
                if let SavedRecipient::Tab {
                    workspace,
                    tab,
                    leaf,
                    ..
                } = &mut message.to
                    && (*workspace, *tab) == (at, place)
                {
                    // Only later places are left to look at: it isn't met twice.
                    (*tab, *leaf) = (now, *leaf - own.iter().filter(|ix| *ix < leaf).count());
                }
            }
            let mut left = |pane: &SavedPane| (!is_it(pane)).then(|| pane.clone());
            match tab.layout.filter_map(&mut left) {
                Some(layout) => {
                    tab.layout = layout;
                    tab.focused = active_after_removals(panes.len(), tab.focused, &own);
                    space.tabs.push(tab);
                }
                None => gone.push(place),
            }
        }
        space.active_tab = active_after_removals(before, space.active_tab, &gone);
    }
}

impl Workspace {
    // ── Entering and leaving ────────────────────────────────────────────────

    /// Show the databases: their window when they are in one, else over the
    /// panes.
    pub(super) fn open_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Closing none would take the keyboard from who has it.
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
        }
        if let Some(own) = self.databases.apart {
            if let Some(own) = own {
                cx.defer(move |cx| {
                    let _ = own.update(cx, |_, window, _| window.activate_window());
                });
            }
            return;
        }
        self.show_databases(window, cx);
    }

    fn show_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.home {
            None => self.databases.behind = Behind::Tab(self.shown_now(window, cx)),
            Some((Home::CommandCenter, _)) => self.databases.behind = Behind::CommandCenter,
            Some((Home::Databases, _)) => {}
        }
        if self.databases.screen.is_none() {
            let view = database::open(cx);
            let focus = view.read(cx).focus();
            self.databases.screen = Some(Screen {
                _heard: [
                    cx.subscribe_in(&view, window, Self::on_database_event),
                    cx.on_focus_out(&focus, window, |this, left, _, _| {
                        this.databases.keyboard = Some(left.blurred);
                    }),
                ],
                view,
            });
        }
        self.show_home(Home::Databases, window, cx);
    }

    /// Whether they are on screen.
    pub(super) fn shows_databases(&self) -> bool {
        self.shows_home(Home::Databases)
    }

    /// Go back from them to what was on screen, with the keyboard where it
    /// was.
    pub(super) fn leave_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.databases.behind {
            Behind::CommandCenter => return self.show_command_center(window, cx),
            Behind::Tab(Some(from)) => self.go_back_to(from.clone(), window, cx),
            Behind::Tab(None) => {}
        }
        // Still there with that tab closed: to the one there is.
        self.leave_home(window, cx);
    }

    /// The keyboard goes to who had it there.
    pub(super) fn focus_databases(&self, window: &mut Window, cx: &mut App) {
        let Some(screen) = &self.databases.screen else {
            return;
        };
        let own = screen.view.read(cx).focus();
        if !own.contains_focused(window, cx) {
            let had = self.databases.keyboard.as_ref();
            let had = had.and_then(|had| had.upgrade());
            had.unwrap_or(own).focus(window, cx);
        }
    }

    pub(super) fn render_databases(&self, cx: &App) -> AnyElement {
        let view = self.databases.screen.as_ref();
        let view = view.map(|screen| AnyView::from(screen.view.clone()));
        // The panel a pane has.
        div()
            .debug_selector(|| "databases".into())
            .size_full()
            .min_w_0()
            .rounded_xl()
            .bg(ui::panel())
            .border_1()
            .border_color(crate::shared::panel_borders::edge(cx))
            .overflow_hidden()
            .children(view.map(|view| view.cached(StyleRefinement::default().size_full())))
            .into_any_element()
    }

    fn on_database_event(
        &mut self,
        _: &Entity<DatabaseView>,
        event: &DatabaseEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DatabaseEvent::ToWindow => self.databases_to_window(window, cx),
            DatabaseEvent::ToMain => self.databases_to_main(window, cx),
            DatabaseEvent::Ask(text) => {
                // From a window of its own, the conversation is in this one;
                // the rows' own may be in front too.
                window.activate_window();
                self.ask_about_rows(text, window, cx);
            }
        }
    }

    // ── Its window ──────────────────────────────────────────────────────────

    fn databases_to_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(screen) = &self.databases.screen else {
            return;
        };
        let view = screen.view.clone();
        self.databases.apart = Some(None);
        if self.shows_databases() {
            self.leave_databases(window, cx);
        }
        view.update(cx, |view, cx| view.set_place(Place::Window, cx));
        let (made, gone) = (cx.weak_entity(), cx.weak_entity());
        let opened = move |own: AnyWindowHandle, cx: &mut App| {
            let wanted = made.update(cx, |this, _| {
                let there = this.databases.apart.as_mut();
                there.map(|there| *there = Some(own)).is_some()
            });
            if !wanted.unwrap_or(false) {
                database::close_window(own, cx);
            }
        };
        let closed = move |own: WindowId, cx: &mut App| {
            let _ = gone.update(cx, |this, _| {
                let there = this.databases.apart.flatten();
                // With it goes the screen, and with that its connections.
                if there.is_some_and(|there| there.window_id() == own) {
                    this.databases = Databases::default();
                }
            });
        };
        let opening = database::open_window(view, window, opened, closed, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Err(error) = opening.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let failed = language::text(cx, "session.events.no_window");
                let note = Notification::warning(format!("{failed}: {error:#}"));
                window.push_notification(note, cx);
                this.databases_to_main(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// They come back over the panes, and their window goes.
    fn databases_to_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(own) = self.databases.apart.take() else {
            return;
        };
        if let Some(own) = own {
            database::close_window(own, cx);
        }
        if let Some(screen) = &self.databases.screen {
            let view = screen.view.clone();
            view.update(cx, |view, cx| view.set_place(Place::Main, cx));
        }
        window.activate_window();
        self.show_databases(window, cx);
    }

    // ── Asking the agent ────────────────────────────────────────────────────

    /// The conversation in `tab`, once it is built: the one last used there.
    fn talk_in(&self, tab: &Tab) -> Option<PaneId> {
        let panes = tab.leaves();
        let used = self.projects.used.iter().copied();
        let used = used.filter(|id| panes.contains(id)).chain(tab.focused());
        used.chain(panes.iter().copied())
            .find(|id| self.panes.get(id).is_some_and(|it| it.session.is_some()))
    }

    /// The tab of the conversation last shown. Before any was since the app
    /// opened, of the one there was when it closed.
    fn last_talk(&self) -> Option<&Tab> {
        let used = self.projects.used.iter();
        let used = used.filter_map(|id| self.pane_location(*id));
        let used = used.map(|(space, tab)| &self.spaces[space].tabs[tab]);
        let mut spaces: Vec<_> = self.spaces.iter().enumerate().collect();
        spaces.sort_by_key(|(at, space)| Reverse((*at == self.current, space.last_active)));
        let others = spaces.into_iter().flat_map(|(_, space)| {
            let mut tabs: Vec<_> = space.tabs.iter().enumerate().collect();
            tabs.sort_by_key(|(at, tab)| {
                let stamps = self.tab_stamps(tab.id);
                Reverse((*at == space.active, stamps.active.max(stamps.opened)))
            });
            tabs.into_iter().map(|(_, tab)| tab)
        });
        used.chain(others).find(|tab| self.tab_has_agent(tab))
    }

    /// Have the rows say who a question about them goes to.
    pub(super) fn tell_who_is_asked(&self, cx: &mut App) {
        let Some(screen) = &self.databases.screen else {
            return;
        };
        let title = self.last_talk().map(|tab| match tab.state.unbuilt() {
            None => self.talk_in(tab).map_or_default(|id| self.pane_title(id)),
            Some(saved) => {
                let panes = saved.layout.leaves();
                let shown = panes.get(saved.focused).into_iter();
                let talk = shown.chain(&panes).find(|it| it.kind == PaneKind::Agent);
                talk.map_or_default(|talk| sidebars::saved_title(talk, cx))
            }
        });
        let to = title.map_or(AskTo::Nobody, AskTo::Conversation);
        screen.view.update(cx, |view, cx| view.set_ask_to(to, cx));
    }

    /// Leave `text` in the message of the conversation last shown, in sight
    /// and for the user to finish. With none it makes none.
    fn ask_about_rows(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let of = |this: &Self, id: usize| {
            this.spaces.iter().enumerate().find_map(|(space, entry)| {
                let tab = entry.tabs.iter().position(|tab| tab.id == id)?;
                Some((space, tab))
            })
        };
        let last = self.last_talk().map(|tab| tab.id);
        if let Some((space, tab)) = last.and_then(|id| of(self, id)) {
            self.ensure_tab_built(space, tab, window, cx);
        }
        let there = last.and_then(|id| of(self, id));
        let pane = there.and_then(|(space, tab)| self.talk_in(&self.spaces[space].tabs[tab]));
        let talk = pane.and_then(|id| Some((id, self.panes.get(&id)?.session.clone()?)));
        let Some((pane, session)) = talk else {
            let none = language::text(cx, "workspace.table.no_agent");
            window.push_notification(Notification::info(none), cx);
            return;
        };
        self.uncover_pane(pane, window, cx);
        self.leave_in_composer(&session, text, window, cx);
    }
}
