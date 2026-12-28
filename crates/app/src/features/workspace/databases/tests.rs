//! One screen of databases for the app: the ways in, its window, what comes
//! back when the app starts again, and where a question about its rows goes.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};

use super::super::view::tests::{agent_window, assert_seated, seat_at_left};
use super::super::{PaneId, SavedState, Tab, TabState, Workspace};
use crate::features::database::tests::{Fake, saved, with_connection};
use crate::features::database::{self, DatabaseEvent, DatabaseView};
use crate::features::palette::PaletteAction;
use crate::features::session::SessionView;
use crate::shared::language;
use crate::shared::pane::{PaneFactories, PaneKind};

struct Test {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    session: Entity<SessionView>,
    agent: PaneId,
    fake: Arc<Fake>,
    _dir: crate::TestDir,
}

fn start(cx: &mut TestAppContext) -> Test {
    cx.executor().allow_parking();
    let (ws, cx, session, agent) = agent_window(cx);
    let (fake, dir) = (Fake::new(), crate::TestDir::new());
    with_connection(&dir.0, &saved());
    let mut t = Test {
        ws,
        cx,
        session,
        agent,
        fake: fake.clone(),
        _dir: dir,
    };
    let data = t._dir.0.clone();
    t.cx.update(|_, cx| {
        cx.set_global(PaneFactories {
            database: Some(Rc::new(move |_, _, cx| {
                let (doors, data) = (fake.doors(), data.clone());
                let view = cx.new(|cx| DatabaseView::with(doors, Some(data), cx));
                database::pane_item(view, cx)
            })),
            ..Default::default()
        });
    });
    t.cx.simulate_resize(size(px(1500.), px(900.)));
    t.settle();
    t
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        // Cleared, as a real frame: what it drew holds the screen.
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    draw(cx);
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

impl Test {
    fn settle(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            draw(&mut self.cx);
        }
    }

    fn act(&mut self, action: PaletteAction) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.run_palette_action(action, window, cx)
        });
        self.settle();
    }

    /// The pane that has them, one at most.
    fn pane(&mut self) -> Option<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| {
            let panes = ws.panes.iter();
            let mut own = panes.filter(|(_, pane)| pane.item.kind == PaneKind::Database);
            let found = own.next().map(|(id, _)| *id);
            assert!(own.next().is_none(), "one for the app");
            found
        })
    }

    fn view(&mut self) -> Entity<DatabaseView> {
        let pane = self.pane().expect("its pane");
        self.ws
            .read_with(&self.cx, |ws, _| ws.panes[&pane].database_view().unwrap())
    }

    fn focused(&mut self) -> Option<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| ws.focused_pane())
    }

    fn reveal(&mut self, pane: PaneId) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.reveal_pane(pane, window, cx)
        });
        self.settle();
    }

    fn click(&mut self, selector: &'static str) {
        self.cx.update(|window, cx| window.clear_notifications(cx));
        self.cx.executor().advance_clock(Duration::from_secs(1));
        self.settle();
        click(&mut self.cx, selector);
        self.settle();
    }

    fn drawn(&mut self, selector: &'static str) -> bool {
        self.settle();
        self.cx.debug_bounds(selector).is_some()
    }

    fn own_window(&mut self) -> VisualTestContext {
        self.settle();
        let main = self.cx.update(|window, _| window.window_handle());
        let own = self.cx.windows().into_iter().find(|w| *w != main);
        let mut own = VisualTestContext::from_window(own.expect("its window"), &self.cx);
        own.update(|window, _| window.activate_window());
        own.run_until_parked();
        draw(&mut own);
        own
    }

    fn until(&mut self, said: &str, done: impl Fn(&mut Self) -> bool) {
        let limit = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < limit, "never: {said}");
            std::thread::sleep(Duration::from_millis(5));
            self.settle();
        }
    }
}

#[gpui_kit::test]
fn there_is_one_whatever_the_way_in(cx: &mut TestAppContext) {
    let mut t = start(cx);
    assert!(t.drawn("rail-database"));
    t.click("rail-database");
    let pane = t.pane().expect("a pane");
    assert_eq!(t.focused(), Some(pane));
    let agent = t.agent;
    t.reveal(agent);
    t.act(PaletteAction::Database);
    assert_eq!((t.pane(), t.focused()), (Some(pane), Some(pane)));
    t.reveal(agent);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_space_databases(0, window, cx)
    });
    assert_eq!((t.pane(), t.focused()), (Some(pane), Some(pane)));
    // Split, there is no second one: the other half is an agent.
    t.act(PaletteAction::SplitRight);
    assert_eq!(t.pane(), Some(pane));
}

/// The menus of the sidebar and of a workspace have it by its name.
#[gpui_kit::test]
fn the_menus_have_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let label =
        t.cx.update(|_, cx| language::text(cx, "workspace.menu.databases"));
    let heard = |t: &mut Test| {
        t.settle();
        t.cx.simulate_accessibility_activation();
        t.settle();
        let tree = t.cx.update(|window, _| window.debug_a11y_tree_json());
        tree.expect("a tree").matches(&format!("{label:?}")).count()
    };
    // The button at the right has the same name.
    let before = heard(&mut t);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_workspace_menu(
            0,
            super::super::menu::WorkspaceMenuSource::SidebarRow,
            Default::default(),
            window,
            cx,
        )
    });
    assert!(heard(&mut t) > before, "the workspace's menu");
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.close_menu(window, cx);
        ws.open_workspace_add_menu(0, Default::default(), window, cx)
    });
    assert!(heard(&mut t) > before, "the + of the sidebar");
    // The last one.
    t.cx.simulate_keystrokes("up enter");
    assert!(t.pane().is_some());
}

#[gpui_kit::test]
fn it_comes_back_after_a_restart_without_connecting(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.act(PaletteAction::Database);
    t.click("database-connect-c-1");
    t.until("its tables", |t| t.drawn("database-row-0"));
    t.click("database-query-new");
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        let saved = serde_json::to_string(&ws.snapshot(cx)).unwrap();
        assert!(saved.contains(r#""kind":"database""#), "{saved}");
        assert!(!saved.contains("empresa"), "nothing of the connection");
        let state: SavedState = serde_json::from_str(&saved).unwrap();
        for id in ws.panes.keys().copied().collect::<Vec<_>>() {
            ws.drop_pane(id, cx);
        }
        for (space, saved) in state.workspaces.into_iter().enumerate() {
            (ws.spaces[space].tabs, ws.spaces[space].active) = (Vec::new(), 0);
            for saved in saved.tabs {
                let id = ws.alloc_id();
                ws.spaces[space].tabs.push(Tab {
                    id,
                    pinned: false,
                    state: TabState::Unbuilt(saved),
                });
            }
        }
        ws.activate(0, window, cx);
    });
    t.until("it was left", |t| t.fake.is_open() == 0);
    assert_eq!(t.pane(), None, "its tab wasn't shown yet");
    t.act(PaletteAction::Database);
    assert!(t.pane().is_some());
    t.ws.read_with(&t.cx, |ws, _| assert_eq!(ws.spaces[0].tabs.len(), 2));
    assert!(t.drawn("database-connect") && t.drawn("database-tab-query-1"));
    t.cx.executor().advance_clock(Duration::from_secs(5));
    t.settle();
    assert_eq!(t.fake.connects.lock().unwrap().len(), 1);
}

#[gpui_kit::test]
fn it_goes_to_a_window_and_back_connected(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.act(PaletteAction::Database);
    t.click("database-connect-c-1");
    t.until("its tables", |t| t.drawn("database-row-0"));
    let view = t.view();
    t.click("database-to-window");
    assert_eq!((t.pane(), t.cx.windows().len()), (None, 2));
    let mut own = t.own_window();
    assert!(own.debug_bounds("database-row-0").is_some(), "as it was");
    // Asked for again, that window is the one.
    t.cx.update(|window, _| window.activate_window());
    t.act(PaletteAction::Database);
    assert_eq!((t.pane(), t.cx.windows().len()), (None, 2));
    assert!(own.update(|window, _| window.is_window_active()));
    click(&mut own, "database-to-pane");
    assert_eq!(t.cx.windows().len(), 1);
    assert_eq!(t.view(), view);
    assert_eq!(t.focused(), t.pane());
    assert!(t.drawn("database-row-0"));
    assert_eq!(t.fake.connects.lock().unwrap().len(), 1);
    assert_eq!(t.fake.is_open(), 1);
}

#[gpui_kit::test]
fn beside_a_pane_it_comes_back_there_and_closes(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.act(PaletteAction::Database);
    assert!(!t.drawn("pane-close"), "alone in its tab");
    let pane = t.pane().unwrap();
    seat_at_left(&t.ws, &mut t.cx, t.agent, pane);
    t.click("database-to-window");
    let mut own = t.own_window();
    assert!(own.debug_bounds("pane-close").is_none());
    click(&mut own, "database-to-pane");
    let pane = t.pane().unwrap();
    assert_seated(&t.ws, &mut t.cx, t.agent, pane);
    t.click("pane-close");
    assert_eq!((t.pane(), t.focused()), (None, Some(t.agent)));
}

#[gpui_kit::test]
fn closing_its_pane_or_its_window_leaves_the_database(cx: &mut TestAppContext) {
    let mut t = start(cx);
    for in_window in [false, true] {
        t.act(PaletteAction::Database);
        if t.drawn("database-connect-c-1") {
            t.click("database-connect-c-1");
        } else {
            t.click("database-connect");
        }
        t.until("its tables", |t| t.drawn("database-row-0"));
        assert_eq!(t.fake.is_open(), 1);
        if in_window {
            t.click("database-to-window");
            let mut own = t.own_window();
            own.update(|window, cx| {
                window.dispatch_action(Box::new(super::super::ClosePane), cx);
            });
            own.run_until_parked();
            assert_eq!(t.cx.windows().len(), 1);
        } else {
            let pane = t.pane().unwrap();
            t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_pane(pane, window, cx));
        }
        assert_eq!(t.pane(), None);
        let said = format!("it is left, in a window: {in_window}");
        t.until(&said, |t| t.fake.is_open() == 0);
    }
    t.act(PaletteAction::Database);
    assert!(t.pane().is_some(), "and it opens again");
}

/// In the composer, for the user to finish: it is never sent.
#[gpui_kit::test]
fn a_question_goes_to_the_composer(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.act(PaletteAction::Database);
    let view = t.view();
    view.update(&mut t.cx, |_, cx| {
        cx.emit(DatabaseEvent::Ask("Consulta 1: 3 filas".into()))
    });
    t.settle();
    let composer = t.session.read_with(&t.cx, |session, _| session.composer());
    let written = composer.read_with(&t.cx, |composer, _| composer.value().to_string());
    assert!(written.contains("Consulta 1: 3 filas"), "{written}");
    let agent = t.agent;
    assert_eq!(t.focused(), Some(agent), "and it is in sight");
    let sent = t
        .session
        .read_with(&t.cx, |session, _| session.is_running());
    assert!(!sent);
}
