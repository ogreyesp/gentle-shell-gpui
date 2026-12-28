//! The databases' screen in the window: how it is entered and left, what
//! goes on behind, its own window, what an older version saved of it, and
//! where a question about its rows goes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AppContext as _, Bounds, Entity, FocusHandle, Modifiers, Pixels, TestAppContext,
    VisualTestContext, WindowOptions, px, size,
};

use super::super::command_center::tests::{change_saved, launched, nodes};
use super::super::view::new_tab_menu;
use super::super::view::tests::{agent_window, isolated, workspace_window};
use super::super::{Overlay, PaneId, Workspace};
use crate::features::database::tests::{Fake, saved, with_connection};
use crate::features::database::{DatabaseEvent, DatabaseView};
use crate::features::palette::PaletteAction;
use crate::features::session::SessionView;
use crate::shared::language;
use crate::shared::pane::PaneKind;
use crate::shared::themes;

struct Test {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    fake: Arc<Fake>,
    _dir: crate::TestDir,
}

/// With a conversation open, its tab the only one.
fn start(cx: &mut TestAppContext) -> Test {
    let (ws, cx, ..) = agent_window(cx);
    in_window(ws, cx)
}

fn in_window(ws: Entity<Workspace>, mut cx: VisualTestContext) -> Test {
    cx.executor().allow_parking();
    let (fake, dir) = (Fake::new(), crate::TestDir::new());
    with_connection(&dir.0, &saved());
    cx.update(|_, cx| fake.is_the_one(&dir.0, cx));
    let mut t = Test {
        ws,
        cx,
        fake,
        _dir: dir,
    };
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

    fn view(&mut self) -> Entity<DatabaseView> {
        self.settle();
        let view = |ws: &Workspace| ws.databases.view();
        self.ws.read_with(&self.cx, |ws, _| view(ws)).expect("made")
    }

    fn drawn(&mut self, selector: &'static str) -> bool {
        self.settle();
        self.cx.debug_bounds(selector).is_some()
    }

    fn at(&mut self, selector: &'static str) -> Bounds<Pixels> {
        self.settle();
        self.cx.debug_bounds(selector).expect(selector)
    }

    /// Whether it is on screen, and its icon says the same.
    fn shows(&mut self) -> bool {
        let shows = self.drawn("database");
        let icon = &nodes("rail-database", &mut self.cx)[0]["aria"];
        assert_eq!(icon["toggled"] == "True", shows, "{icon}");
        shows
    }

    /// The tabs of each project, and the panes there are.
    fn tabs(&mut self) -> (Vec<usize>, usize) {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| {
            let tabs = ws.spaces.iter().map(|space| space.tabs.len());
            (tabs.collect(), ws.panes.len())
        })
    }

    fn focused(&mut self) -> Option<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| ws.focused_pane())
    }

    fn keyboard(&mut self) -> FocusHandle {
        self.settle();
        let on = self.cx.update(|window, cx| window.focused(cx));
        on.expect("someone has the keyboard")
    }

    fn click(&mut self, selector: &'static str) {
        self.cx.update(|window, cx| window.clear_notifications(cx));
        self.cx.executor().advance_clock(Duration::from_secs(1));
        self.settle();
        click(&mut self.cx, selector);
        self.settle();
    }

    fn write(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.settle();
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
            self.cx.executor().advance_clock(Duration::from_millis(60));
            self.settle();
        }
    }

    /// Shown, and with its connection made.
    fn connect(&mut self) {
        self.act(PaletteAction::Database);
        self.click("database-connect-c-1");
        self.until("its tables", |t| t.drawn("database-row-0"));
    }

    /// The same, with a query written.
    fn query(&mut self, text: &str) {
        self.connect();
        self.click("database-query-new");
        self.click("database-editor");
        self.write(text);
        self.cx.simulate_keystrokes("escape");
        self.settle();
    }

    fn connects(&self) -> usize {
        self.fake.connects.lock().unwrap().len()
    }

    fn label(&mut self, id: &str) -> String {
        self.settle();
        let node = nodes(id, &mut self.cx);
        let label = node.first().and_then(|node| node["aria"]["label"].as_str());
        label.unwrap_or_default().to_owned()
    }

    fn text(&mut self, key: &'static str) -> String {
        self.cx.update(|_, cx| language::text(cx, key))
    }

    /// A conversation called `name`, in a tab of its own; or the pane's.
    fn talk(&mut self, name: &str, pane: Option<PaneId>) -> (PaneId, Entity<SessionView>) {
        if pane.is_none() {
            self.act(PaletteAction::NewTab);
        }
        let pane = pane.or(self.focused()).unwrap();
        let session = self.ws.update(&mut self.cx, |ws, cx| {
            let session = ws.panes[&pane].session.clone().unwrap();
            session.update(cx, |session, cx| {
                session.set_restored_title(Some(name.into()), cx)
            });
            ws.refresh_titles(cx);
            session
        });
        self.settle();
        (pane, session)
    }

    fn reveal(&mut self, pane: PaneId) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.reveal_pane(pane, window, cx)
        });
        self.settle();
    }

    fn close(&mut self, pane: PaneId) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            let (space, tab) = ws.pane_location(pane).unwrap();
            let tab = ws.spaces[space].tabs[tab].id;
            ws.close_tab_by_id(tab, window, cx)
        });
        self.settle();
    }

    fn asks(&mut self, text: &str) {
        let view = self.view();
        view.update(&mut self.cx, |_, cx| {
            cx.emit(DatabaseEvent::Ask(text.into()))
        });
        self.settle();
    }
}

fn written(session: &Entity<SessionView>, cx: &VisualTestContext) -> String {
    let composer = session.read_with(cx, |session, _| session.composer());
    composer.read_with(cx, |composer, _| composer.value().to_string())
}

// ── Entering and leaving ────────────────────────────────────────────────────

#[gpui_kit::test]
fn it_shows_over_the_panes_of_any_project_and_is_of_none(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let before = t.tabs();
    assert!(!t.shows());
    t.click("rail-database");
    assert!(t.shows());
    assert_eq!(t.tabs(), before, "neither a tab nor a pane");
    assert_eq!(t.at("databases"), t.at("sidebar-adjacent-body"));
    t.ws.read_with(&t.cx, |ws, cx| {
        let shown = ws.sidebar_tabs(0, cx).iter().any(|tab| tab.shown);
        assert!(!shown && !ws.workspace_selected(0), "nothing at the left");
        let saved = serde_json::to_string(&ws.snapshot(cx)).unwrap();
        assert!(!saved.contains("database"), "{saved}");
    });
    // From another project it is the same one.
    let view = t.view();
    t.act(PaletteAction::SwitchWorkspace(1));
    assert!(!t.shows());
    t.act(PaletteAction::Database);
    assert!(t.shows());
    t.act(PaletteAction::Database);
    assert!(t.shows(), "its command only shows it");
    assert_eq!((t.view(), t.tabs()), (view, before));
}

#[gpui_kit::test]
fn its_icon_again_brings_back_what_was_behind(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let agent = t.focused().unwrap();
    t.act(PaletteAction::SplitRight);
    t.act(PaletteAction::NewTab);
    t.reveal(agent);
    let (tabs, keyboard) = (t.tabs(), t.keyboard());
    t.click("rail-database");
    assert!(t.shows() && t.focused().is_none());
    let view = t.view();
    let there = view.read_with(&t.cx, |view, _| view.focus());
    let on = t.cx.update(|window, cx| there.contains_focused(window, cx));
    assert!(on, "the keyboard goes with it");
    // A screen over it: the icon goes back to it.
    t.act(PaletteAction::Settings);
    t.click("rail-database");
    assert!(t.shows());
    t.click("rail-database");
    assert!(!t.shows());
    assert_eq!((t.focused(), t.tabs()), (Some(agent), tabs));
    assert_eq!(t.keyboard(), keyboard);
    // Over the Command center, that is what is behind.
    t.act(PaletteAction::CommandCenter);
    t.click("rail-database");
    assert!(t.shows() && !t.drawn("command-center"));
    t.click("rail-database");
    assert!(!t.shows() && t.drawn("command-center"));
    // With its tab gone, the one there is.
    t.reveal(agent);
    t.click("rail-database");
    t.close(agent);
    assert!(t.shows(), "closing shows nothing else");
    t.click("rail-database");
    assert!(!t.shows() && t.focused().is_some());
}

#[gpui_kit::test]
fn whatever_is_chosen_leaves_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let tab = t.ws.read_with(&t.cx, |ws, _| ws.spaces[0].tabs[0].id);
    for leave in [
        PaletteAction::GoToTab(tab),
        PaletteAction::ActivateTab(1),
        PaletteAction::SwitchWorkspace(1),
        PaletteAction::SwitchWorkspace(0),
        PaletteAction::NewTab,
        PaletteAction::CommandCenter,
    ] {
        t.act(PaletteAction::Database);
        assert!(t.shows(), "before {leave:?}");
        t.act(leave.clone());
        assert!(!t.shows(), "{leave:?}");
    }
    // The keys of the Command center show it, and go back to the tab.
    t.act(PaletteAction::GoToTab(tab));
    let pane = t.focused();
    t.act(PaletteAction::Database);
    for home in [true, false] {
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            ws.toggle_command_center(window, cx)
        });
        assert!(!t.shows());
        assert_eq!(t.drawn("command-center"), home);
    }
    assert_eq!(t.focused(), pane);
}

#[gpui_kit::test]
fn it_goes_on_behind_and_is_found_as_it_was_left(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let agent = t.focused();
    t.query("SELECT uno");
    let view = t.view();
    t.fake.hold();
    t.click("database-run");
    t.until("it runs", |t| t.drawn("database-stop"));
    t.click("database-editor");
    let keyboard = t.keyboard();
    t.click("rail-database");
    assert_eq!((t.shows(), t.focused()), (false, agent));
    t.cx.executor().advance_clock(Duration::from_secs(5));
    t.settle();
    assert_eq!((t.fake.is_open(), t.fake.stops()), (1, 0), "it goes on");
    t.fake.let_go();
    t.click("rail-database");
    t.until("its rows", |t| t.drawn("table-cell-0-0"));
    assert!(t.drawn("database-row-0") && t.drawn("database-tab-query-1"));
    assert_eq!((t.view(), t.keyboard()), (view, keyboard.clone()));
    assert_eq!((t.fake.ran(), t.connects()), (vec!["SELECT uno".into()], 1));
    // A screen over it gives the keyboard back too.
    t.act(PaletteAction::Settings);
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_overlay(window, cx));
    assert_eq!(t.keyboard(), keyboard);
    // So is the diagram.
    t.click("database-tab-diagram");
    assert!(t.drawn("db-diagram"));
    t.act(PaletteAction::ActivateTab(1));
    assert!(!t.drawn("db-diagram"));
    t.act(PaletteAction::Database);
    assert!(t.drawn("db-diagram"));
}

/// What has the keyboard goes: it stays on the screen.
#[gpui_kit::test]
fn a_field_that_goes_leaves_the_keyboard_there(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        let watching = Workspace::watch_lost_focus(window, cx);
        ws._lifecycle.push(watching);
    });
    t.act(PaletteAction::Database);
    let view = t.view();
    let there = view.read_with(&t.cx, |view, _| view.focus());
    t.click("database-new");
    t.click("database-field-name");
    assert_ne!(t.keyboard(), there);
    t.click("database-form-cancel");
    assert_eq!(t.keyboard(), there);
}

#[gpui_kit::test]
fn it_takes_the_room_of_the_panes_at_every_size(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.connect();
    for zoom in [80, 100, 150] {
        t.cx.update(|_, cx| themes::set_interface_size(zoom, cx));
        for width in [520., 720., 1000., 1500.] {
            t.cx.simulate_resize(size(px(width), px(700.)));
            let (room, screen) = (t.at("sidebar-adjacent-body"), t.at("databases"));
            assert_eq!(screen, room, "{width} at {zoom}");
            for way in ["database-list", "database-disconnect", "database-to-window"] {
                let at = t.at(way);
                let inside = at.left() >= room.left() && at.right() <= room.right();
                assert!(inside, "{way} in {width} at {zoom}: {at:?} of {room:?}");
            }
            let icon = t.at("rail-database");
            assert!(icon.right() <= px(width), "the way out: {width} at {zoom}");
        }
    }
}

/// What a project offers is of the project: only the rail and the commands
/// have them.
#[gpui_kit::test]
fn no_menu_of_a_project_has_them(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let label = t.text("database.title");
    let heard = |t: &mut Test| {
        t.settle();
        t.cx.simulate_accessibility_activation();
        t.settle();
        let tree = t.cx.update(|window, _| window.debug_a11y_tree_json());
        tree.expect("a tree").matches(&label).count()
    };
    let before = heard(&mut t);
    assert!(before > 0, "the icon's");
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        let source = super::super::menu::WorkspaceMenuSource::SidebarRow;
        ws.open_workspace_menu(0, source, Default::default(), window, cx)
    });
    assert_eq!(heard(&mut t), before, "the workspace's menu");
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.close_menu(window, cx);
        ws.open_workspace_add_menu(0, Default::default(), window, cx)
    });
    assert_eq!(heard(&mut t), before, "the + of the sidebar");
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_menu(window, cx));
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        let weak = cx.entity().downgrade();
        ws.open_owned_menu(
            "new-tab",
            Default::default(),
            move |menu, window, cx| new_tab_menu(menu, weak, window, cx),
            window,
            cx,
        )
    });
    let library = t.text("workspace.new_tab.library").leak();
    assert!(t.drawn(library));
    assert_eq!(heard(&mut t), before, "the + of the tabs");
}

/// Splitting and opening the last closed are of the tabs, also from there.
#[gpui_kit::test]
fn nothing_makes_a_pane_of_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.act(PaletteAction::NewTab);
    let closed = t.focused().unwrap();
    t.close(closed);
    t.act(PaletteAction::Database);
    t.act(PaletteAction::ReopenClosed);
    assert!(!t.shows());
    t.act(PaletteAction::Database);
    t.act(PaletteAction::SplitRight);
    assert!(!t.shows(), "an agent's tab, as from the Command center");
    t.ws.read_with(&t.cx, |ws, _| {
        let agents = |pane: &super::super::Pane| pane.item.kind == PaneKind::Agent;
        assert!(ws.panes.len() == 3 && ws.panes.values().all(agents));
    });
}

// ── Its window ──────────────────────────────────────────────────────────────

#[gpui_kit::test]
fn it_goes_to_a_window_and_back_connected(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (agent, tabs) = (t.focused(), t.tabs());
    t.connect();
    let view = t.view();
    assert!(!t.drawn("pane-close"), "it shares no tab");
    t.click("database-to-window");
    assert_eq!((t.shows(), t.cx.windows().len()), (false, 2));
    assert_eq!((t.focused(), t.tabs()), (agent, tabs.clone()));
    let mut own = t.own_window();
    assert!(own.debug_bounds("database-row-0").is_some(), "as it was");
    assert!(own.debug_bounds("pane-close").is_none());
    // Asked for again, that window is the one.
    for by_icon in [true, false] {
        t.cx.update(|window, _| window.activate_window());
        match by_icon {
            true => t.click("rail-database"),
            false => t.act(PaletteAction::Database),
        }
        assert_eq!((t.shows(), t.cx.windows().len()), (false, 2));
        assert!(own.update(|window, _| window.is_window_active()));
    }
    // A question from there shows its conversation here.
    t.act(PaletteAction::CommandCenter);
    t.asks("Consulta 1: 3 filas");
    assert_eq!((t.focused(), t.tabs()), (agent, tabs.clone()));
    assert!(t.cx.update(|window, _| window.is_window_active()));
    click(&mut own, "database-to-main");
    assert_eq!((t.shows(), t.cx.windows().len()), (true, 1));
    assert_eq!((t.view(), t.tabs()), (view, tabs));
    assert!(t.drawn("database-row-0"));
    assert_eq!((t.connects(), t.fake.is_open()), (1, 1));
    t.click("rail-database");
    assert_eq!(t.focused(), agent);
}

#[gpui_kit::test]
fn closing_its_window_leaves_the_database(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.connect();
    t.click("database-to-window");
    let mut own = t.own_window();
    own.update(|window, cx| {
        window.dispatch_action(Box::new(super::super::ClosePane), cx);
    });
    own.run_until_parked();
    assert_eq!((t.shows(), t.cx.windows().len()), (false, 1));
    t.until("it is left", |t| t.fake.is_open() == 0);
    t.click("rail-database");
    assert!(t.shows() && t.drawn("database-connect"), "and opens again");
    assert_eq!(t.connects(), 1);
}

// ── What is kept ────────────────────────────────────────────────────────────

/// A file as 98f39eb1 wrote it, with them in a tab of their own, in one they
/// share, and alone in a project.
#[gpui_kit::test]
fn an_older_file_loses_only_the_databases(cx: &mut TestAppContext) {
    if isolated("features::workspace::databases::tests::an_older_file_loses_only_the_databases") {
        return;
    }
    crate::features::setup::mark_done();
    let folder = crate::TestDir::new();
    let pane = |kind: &str, title: Option<&str>| {
        let mut pane = serde_json::json!({"kind": kind, "cwd": folder.0});
        if let Some(title) = title {
            pane["title"] = title.into();
        }
        pane
    };
    let leaf = |kind, title| serde_json::json!({ "leaf": pane(kind, title) });
    let split = |first, second| {
        serde_json::json!({"split": {
            "axis": "horizontal", "ratio": 0.4, "first": first, "second": second,
        }})
    };
    let shared = split(
        leaf("agent", Some("Uno")),
        split(leaf("database", None), leaf("agent", Some("Dos"))),
    );
    let file = serde_json::json!({
        "version": 1, "current": 0, "sidebar": true, "sidebar_width": 240.0,
        "workspaces": [
            {"name": "A", "root": folder.0, "active_tab": 2, "tabs": [
                {"layout": leaf("database", None), "pinned": true, "focused": 0},
                {"layout": shared, "focused": 2},
                {"layout": leaf("agent", Some("Tres")), "focused": 0},
            ]},
            {"name": "B", "root": folder.0.join("b"), "active_tab": 0, "tabs": [
                {"layout": leaf("database", None), "focused": 0},
            ]},
        ],
        "command_center": [{"text": "sigue", "name": "Dos", "to": {"tab": {
            "workspace": 0, "tab": 1, "leaf": 2, "pane": pane("agent", Some("Dos")),
        }}}],
    });
    let data = crate::shared::data_dir::app().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("workspaces.json"), file.to_string()).unwrap();

    let (_, mut cx) = workspace_window(cx);
    cx.update(|window, cx| {
        cx.set_global(crate::features::session::InertTestBackend(
            Default::default(),
        ));
        window.remove_window();
    });
    cx.run_until_parked();
    let opening = cx.cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Workspace::new(None, None, None, window, cx))
        })
    });
    let opened = cx.foreground_executor().block_test(opening);
    let (window, ws) = opened.unwrap();
    let mut t = in_window(ws, VisualTestContext::from_window(window, &cx));
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        if matches!(ws.overlay, Some((Overlay::Onboarding(_), _))) {
            ws.close_overlay(window, cx);
        }
        let titles = |tab: &super::super::Tab| {
            let leaves = tab.state.unbuilt().unwrap().layout.leaves();
            let titles = leaves
                .into_iter()
                .map(|pane| pane.title.unwrap_or_default());
            titles.collect::<Vec<_>>()
        };
        let tabs: Vec<_> = ws.spaces[0].tabs.iter().map(titles).collect();
        assert_eq!(tabs, [vec!["Uno", "Dos"], vec!["Tres"]]);
        let focused = ws.spaces[0].tabs[0].state.unbuilt().unwrap().focused;
        assert_eq!((focused, ws.spaces[0].active), (1, 1));
        assert!(ws.spaces.len() == 2 && ws.spaces[1].tabs.is_empty());
        ws.save_now(cx);
    });
    assert!(!t.drawn("database"), "it comes back closed");
    assert_eq!(t.connects(), 0);
    // What an older version finds: nothing it doesn't know.
    let file = std::fs::read_to_string(data.join("workspaces.json")).unwrap();
    assert!(!file.contains("database"), "{file}");
    let file: serde_json::Value = serde_json::from_str(&file).unwrap();
    let to = &file["command_center"][0]["to"]["tab"];
    assert_eq!((&to["tab"], &to["leaf"]), (&0.into(), &1.into()), "{to}");
    // And it opens as ever, also with no rail (Minimal, as older files open).
    t.act(PaletteAction::Database);
    assert!(t.drawn("database-connect-c-1") && !t.drawn("rail-database"));
}

// ── Asking the agent ────────────────────────────────────────────────────────

/// It says to whom before it is pressed, and is left for the user to send.
#[gpui_kit::test]
fn a_question_goes_to_the_last_conversation_shown(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let first = t.focused();
    let (one, first) = t.talk("Uno", first);
    let (two, second) = t.talk("Dos", None);
    t.reveal(one);
    t.query("SELECT uno");
    t.click("database-run");
    t.until("its rows", |t| t.drawn("table-cell-0-0"));
    let to = t.text("tables.ask.to");
    assert_eq!(t.label("table-ask-to"), to.replace("{title}", "Uno"));
    // The label follows what is shown behind, and what it is called.
    t.reveal(two);
    t.act(PaletteAction::Database);
    assert_eq!(t.label("table-ask-to"), to.replace("{title}", "Dos"));
    let tabs = t.tabs();
    t.click("table-ask");
    t.until("it goes there", |t| !t.shows());
    assert_eq!((t.focused(), t.tabs()), (Some(two), tabs));
    let text = written(&second, &t.cx);
    assert!(text.contains("Fila 2"), "{text}");
    assert_eq!(written(&first, &t.cx), "");
    let sent = second.read_with(&t.cx, |session, _| session.is_running());
    assert!(!sent, "the user sends it");
    // Closed, it is the one shown before.
    t.act(PaletteAction::Database);
    t.close(two);
    assert_eq!(t.label("table-ask-to"), to.replace("{title}", "Uno"));
}

#[gpui_kit::test]
fn with_no_conversation_it_says_so_and_makes_none(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let agent = t.focused().unwrap();
    t.query("SELECT uno");
    t.click("database-run");
    t.until("its rows", |t| t.drawn("table-cell-0-0"));
    t.close(agent);
    assert!(t.shows());
    let nobody = t.text("tables.ask.to.nobody");
    assert_eq!(t.label("table-ask-to"), nobody);
    let tabs = t.tabs();
    t.click("table-ask");
    t.asks("Consulta 1: 3 filas");
    assert!(t.shows());
    assert_eq!(t.tabs(), tabs);
}

/// Since the app opened none was shown: the one that was when it closed,
/// built only when it is asked.
#[gpui_kit::test]
fn a_conversation_not_opened_yet_is_asked_too(cx: &mut TestAppContext) {
    let (ws, cx, started) = launched(cx);
    let mut t = in_window(ws, cx);
    t.ws.update(&mut t.cx, |ws, _| {
        change_saved(ws, 12, |pane| pane.title = Some("Guardada".into()))
    });
    t.query("SELECT uno");
    t.click("database-run");
    t.until("its rows", |t| t.drawn("table-cell-0-0"));
    let to = t.text("tables.ask.to");
    assert_eq!(t.label("table-ask-to"), to.replace("{title}", "Guardada"));
    assert_eq!((t.tabs().1, started.get()), (0, 0));
    t.asks("Consulta 1: 3 filas");
    assert!(!t.shows());
    let (tab, session) = t.ws.read_with(&t.cx, |ws, _| {
        (ws.tab().unwrap().id, ws.active_session().unwrap())
    });
    assert_eq!(tab, 12);
    assert!(written(&session, &t.cx).contains("Consulta 1: 3 filas"));
}
