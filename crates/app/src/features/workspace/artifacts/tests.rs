//! The library in the window: one list for each folder and the ways in; what
//! is opened from it, in a pane or a window, without its conversation; and
//! how the live one takes its place with nothing lost.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gentle_core::artifacts::{Artifact, Key, MERMAID, TABLE};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

use super::super::view::tests::agent_window;
use super::super::{PaneId, SavedState, Tab, TabState, Workspace};
use crate::features::artifacts::tests::{artifact, spec};
use crate::features::artifacts::{self, Where, store};
use crate::features::genui::{DiagramEvent, StoreDir, SurfacePane};
use crate::features::palette::PaletteAction;
use crate::features::session::{InertTestBackend, SessionView};
use crate::features::table_viewer;
use crate::features::table_viewer::snapshots::DataDir;
use crate::features::table_viewer::tests::Fake;
use crate::shared::language;
use crate::shared::pane::{PaneFactories, PaneKind};

mod edits;
mod elsewhere;

const SAVED: &str = "genui-saved";
const SAID: &str = "genui-saved-said";
const GO: &str = "genui-saved-open";
const NOTE: &str = "surface-pane-note";
const CARD: &str = "genui-card-one";
const SEND: &str = "genui-panel-send";
const NONE: [PaneId; 0] = [];

struct Test {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    agent: PaneId,
    fake: Arc<Fake>,
    /// The project, its conversations and the app's folder.
    dir: crate::TestDir,
}

fn start(cx: &mut TestAppContext) -> Test {
    let (ws, cx, _, agent) = agent_window(cx);
    let mut t = Test {
        ws,
        cx,
        agent,
        fake: Fake::new(),
        dir: crate::TestDir::new(),
    };
    let (data, door) = (t.data(), t.fake.door());
    std::fs::create_dir_all(t.folder()).unwrap();
    t.cx.update(|_, cx| {
        language::use_for_test("es", cx);
        cx.set_global(StoreDir(data.clone()));
        cx.set_global(DataDir(data));
        cx.set_global(PaneFactories {
            artifacts: Some(Rc::new(|folder, _, cx| artifacts::open(folder, cx))),
            table: Some(Rc::new(move |path, _, cx| {
                table_viewer::open(path, &door, cx)
            })),
            ..Default::default()
        });
    });
    t.cx.simulate_resize(size(px(1500.), px(900.)));
    t.settle();
    t
}

fn draw(cx: &mut VisualTestContext) {
    for _ in 0..2 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        });
    }
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    draw(cx);
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, Modifiers::none());
    draw(cx);
}

/// The same for what closes the window it is in.
fn click_away(cx: &mut VisualTestContext, selector: &'static str) {
    draw(cx);
    let at = cx.debug_bounds(selector).expect(selector).center();
    let press = |cx: &mut VisualTestContext, pressed: bool| {
        let (button, position) = (gpui_kit::MouseButton::Left, at);
        if pressed {
            cx.simulate_event(gpui_kit::MouseDownEvent {
                position,
                button,
                click_count: 1,
                ..Default::default()
            });
        } else {
            cx.simulate_event(gpui_kit::MouseUpEvent {
                position,
                button,
                click_count: 1,
                ..Default::default()
            });
        }
    };
    press(cx, true);
    press(cx, false);
    cx.run_until_parked();
}

/// A conversation in which the agent showed `details`.
fn conversation(file: &Path, details: &Value) {
    let args = json!({"action": "show", "id": details["id"], "kind": details["kind"]});
    let messages = [
        json!({"role": "user", "content": "plan it"}),
        json!({"role": "assistant", "stopReason": "toolUse", "content": [
            {"type": "toolCall", "id": "t1", "name": gentle_core::genui::TOOL, "arguments": args}]}),
        json!({"role": "toolResult", "toolCallId": "t1", "isError": false,
            "content": [{"type": "text", "text": "ok"}], "details": details}),
    ];
    let head = json!({"type": "session", "version": 3, "id": "a", "cwd": "/w",
        "timestamp": "2026-01-01T00:00:00.000Z"});
    let mut text = format!("{head}\n");
    for (ix, message) in messages.into_iter().enumerate() {
        let parent = ix.checked_sub(1).map(|ix| ix.to_string());
        let line = json!({"type": "message", "id": ix.to_string(), "parentId": parent,
            "message": message});
        text += &format!("{line}\n");
    }
    std::fs::write(file, text).unwrap();
}

impl Test {
    fn data(&self) -> PathBuf {
        self.dir.0.join("data")
    }

    fn folder(&self) -> PathBuf {
        self.dir.0.join("project")
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.0.join(format!("{name}.jsonl"))
    }

    /// Keep one of `kind` of the conversation `whose`, whose file is there.
    fn keep(&self, id: &str, kind: &str, title: &str, whose: &str) -> Key {
        let mut kept = artifact(id, kind, title, whose, 3600);
        kept.folder = self.folder();
        kept.session = Some(self.file(whose));
        self.keep_this(&kept);
        let shown = json!({"id": id, "version": 1, "kind": kind, "title": title,
            "spec": kept.spec});
        conversation(&self.file(whose), &shown);
        kept.key()
    }

    fn keep_this(&self, kept: &Artifact) {
        store::save(&self.data(), kept).unwrap();
    }

    fn board(&self) -> Key {
        self.keep("plan", "kanban", "Plan", "pagos")
    }

    /// The record's edits, and those the conversation keeps.
    fn edits(&self, which: &Key) -> (bool, bool) {
        let record = store::get(&self.data(), which).unwrap().edits.is_some();
        let kept = std::fs::read_to_string(self.data().join("genui-edits.json"));
        let kept: Value = serde_json::from_str(&kept.unwrap_or_default()).unwrap_or_default();
        let of = |file: &PathBuf| kept["sessions"][file.to_string_lossy().as_ref()].clone();
        let file = self.dir.0.join(&which.file);
        (record, !of(&file)[&which.id].is_null())
    }

    fn settle(&mut self) {
        draw(&mut self.cx);
    }

    /// Long enough for what waits to be written.
    fn wait(&mut self) {
        self.settle();
        self.cx.executor().advance_clock(Duration::from_secs(1));
        self.settle();
    }

    fn click(&mut self, selector: &'static str) {
        self.cx.update(|window, cx| window.clear_notifications(cx));
        self.wait();
        click(&mut self.cx, selector);
    }

    fn drawn(&mut self, selector: &'static str) -> bool {
        self.settle();
        self.cx.debug_bounds(selector).is_some()
    }

    fn notes(&mut self) -> usize {
        self.settle();
        self.cx.update(|window, cx| window.notifications(cx).len())
    }

    fn library(&mut self) -> PaneId {
        let folder = self.folder();
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.open_library(folder, window, cx)
        });
        let lists = self.panes(PaneKind::Artifacts);
        assert_eq!(lists.len(), 1, "one for the folder");
        lists[0]
    }

    /// Open `which` as its list asks.
    fn open(&mut self, which: &Key, place: Option<Where>) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.open_artifact(which, place, None, window, cx)
        });
        self.settle();
    }

    fn panes(&mut self, kind: PaneKind) -> Vec<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| {
            let of = ws.panes.iter().filter(|(_, pane)| pane.item.kind == kind);
            let mut ids: Vec<PaneId> = of.map(|(id, _)| *id).collect();
            ids.sort();
            ids
        })
    }

    /// The one pane with a surface.
    fn surface(&mut self) -> PaneId {
        let surfaces = self.panes(PaneKind::Surface);
        assert_eq!(surfaces.len(), 1, "one pane for it");
        surfaces[0]
    }

    fn view(&mut self) -> Entity<SurfacePane> {
        let pane = self.surface();
        self.ws
            .read_with(&self.cx, |ws, _| ws.surface_pane(pane).unwrap())
    }

    fn title(&mut self, pane: PaneId) -> String {
        self.settle();
        self.ws
            .read_with(&self.cx, |ws, _| ws.pane_title(pane).to_string())
    }

    fn windows(&mut self) -> usize {
        self.settle();
        self.cx.windows().len()
    }

    fn own_window(&mut self) -> VisualTestContext {
        self.settle();
        let main = self.cx.update(|window, _| window.window_handle());
        let own = self.cx.windows().into_iter().find(|w| *w != main);
        let mut own = VisualTestContext::from_window(own.expect("its window"), &self.cx);
        own.update(|window, _| window.activate_window());
        draw(&mut own);
        own
    }

    fn focused(&mut self) -> Option<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| ws.focused_pane())
    }

    fn close(&mut self, pane: PaneId) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.reveal_pane(pane, window, cx);
            ws.close_pane(pane, window, cx)
        });
        self.settle();
    }

    /// How many agents were started, and how many there are.
    fn agents(&mut self) -> (usize, usize) {
        self.settle();
        let started = self
            .cx
            .update(|_, cx| cx.global::<InertTestBackend>().0.get());
        let there = self.ws.read_with(&self.cx, |ws, _| ws.sessions().len());
        (started, there)
    }

    /// The agent the shown tab has, once it read its conversation.
    fn loaded(&mut self) -> Entity<SessionView> {
        self.settle();
        let session = self.ws.read_with(&self.cx, |ws, _| ws.active_session());
        let session = session.expect("an agent");
        session.update(&mut self.cx, |view, cx| {
            let file = view.session_file().expect("the conversation it resumes");
            view.load_saved(file, cx)
        });
        self.settle();
        session
    }

    /// Move the first card a column on.
    fn move_card(&mut self) {
        self.click(CARD);
        self.cx.simulate_keystrokes("alt-right");
        self.settle();
        assert!(self.drawn(SEND), "a change to send");
    }

    /// What the line over a saved one says.
    fn said(&mut self) -> String {
        self.cx.simulate_accessibility_activation();
        self.settle();
        let tree = self.cx.update(|window, _| window.debug_a11y_tree_json());
        let tree: Value = serde_json::from_str(&tree.expect("a tree")).unwrap();
        let mut nodes = tree["nodes"].as_object().unwrap().values();
        let said = nodes.find(|node| node["element_id"] == format!("Name({SAID:?})"));
        let said = said.expect("the line");
        said["aria"]["label"].as_str().unwrap().to_string()
    }

    fn undo(&mut self) {
        let undo = if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        };
        self.cx.simulate_keystrokes(undo);
        self.settle();
    }

    /// The app closes and opens again on what it saved.
    fn restart(&mut self) {
        self.wait();
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            let saved = serde_json::to_string(&ws.snapshot(cx)).unwrap();
            let state: SavedState = serde_json::from_str(&saved).unwrap();
            for id in ws.panes.keys().copied().collect::<Vec<_>>() {
                ws.drop_pane(id, cx);
            }
            for (space, saved) in state.workspaces.into_iter().enumerate() {
                ws.spaces[space].tabs.clear();
                ws.spaces[space].active = saved.active_tab;
                for saved in saved.tabs {
                    let id = ws.alloc_id();
                    ws.spaces[space].tabs.push(Tab {
                        id,
                        pinned: false,
                        state: TabState::Unbuilt(saved),
                    });
                }
            }
            ws.activate(ws.spaces[ws.current].active, window, cx);
        });
        self.settle();
    }
}

// ── The list ────────────────────────────────────────────────────────────────

#[gpui_kit::test]
fn there_is_one_list_for_each_folder(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let list = t.library();
    assert_eq!(t.focused(), Some(list));
    assert_eq!(t.title(list), "Biblioteca · project");
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(t.agent, window, cx)
    });
    assert_eq!((t.library(), t.focused()), (list, Some(list)));
    // For the agent's own folder, by the palette: another one.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(t.agent, window, cx);
        ws.run_palette_action(PaletteAction::Library, window, cx);
    });
    assert_eq!(t.panes(PaneKind::Artifacts).len(), 2);
    // Reopened once another one is open for the folder, that one shows.
    t.close(list);
    let open = {
        let folder = t.folder();
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            ws.open_library(folder, window, cx)
        });
        t.focused()
    };
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(t.agent, window, cx);
        ws.reopen_closed(window, cx);
    });
    assert_eq!((t.panes(PaneKind::Artifacts).len(), t.focused()), (2, open));
}

#[gpui_kit::test]
fn the_list_comes_back_with_its_folder(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.library();
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(t.agent, window, cx)
    });
    t.restart();
    assert_eq!(t.panes(PaneKind::Artifacts), NONE, "not shown yet");
    // Asked for, the saved one shows instead of a second one.
    t.library();
    t.ws.read_with(&t.cx, |ws, _| assert_eq!(ws.spaces[0].tabs.len(), 2));
}

#[gpui_kit::test]
fn the_list_goes_to_a_window_and_back(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.board();
    t.library();
    t.click("artifacts.kinds.kanban");
    t.click("artifacts-to-window");
    assert_eq!((t.panes(PaneKind::Artifacts), t.windows()), (vec![], 2));
    let mut own = t.own_window();
    assert!(own.debug_bounds("artifacts-row-plan").is_some());
    // Asked for again, that window is the one.
    t.cx.update(|window, _| window.activate_window());
    let folder = t.folder();
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_library(folder, window, cx)
    });
    assert_eq!((t.panes(PaneKind::Artifacts), t.windows()), (vec![], 2));
    assert!(own.update(|window, _| window.is_window_active()));
    // What it opens shows in the main one.
    click(&mut own, "artifacts-row-plan");
    assert!(t.drawn(SAVED) && t.cx.update(|window, _| window.is_window_active()));
    let mut own = t.own_window();
    click_away(&mut own, "artifacts-to-pane");
    let list = t.panes(PaneKind::Artifacts);
    assert_eq!((list.len(), t.windows()), (1, 1));
    assert_eq!(t.focused(), Some(list[0]));
}

#[gpui_kit::test]
fn the_rail_has_it_beside_the_projects(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let project = t.cx.debug_bounds("rail-project").expect("the project's");
    let button = t.cx.debug_bounds("rail-artifacts").expect("the library's");
    let apart = button.top() - project.bottom();
    assert!(apart >= px(0.) && apart < px(8.), "{apart:?}");
    t.click("rail-artifacts");
    let list = t.panes(PaneKind::Artifacts);
    assert_eq!(t.focused(), Some(list[0]));
    t.click("rail-artifacts");
    assert_eq!(t.panes(PaneKind::Artifacts), list, "it is still there");
}

#[gpui_kit::test]
fn the_menus_have_it_too(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let at = gpui_kit::point(px(200.), px(200.));
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_workspace_add_menu(0, at, window, cx)
    });
    t.settle();
    // Before what the project loads and the databases, the last one.
    t.cx.simulate_keystrokes("up up up enter");
    assert_eq!(t.panes(PaneKind::Artifacts).len(), 1, "the sidebar's +");
    let list = t.panes(PaneKind::Artifacts)[0];
    t.close(list);
    // The workspace's own menu, on another workspace.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_space_library(1, window, cx)
    });
    t.settle();
    assert_eq!(t.panes(PaneKind::Artifacts).len(), 1);
    t.ws.read_with(&t.cx, |ws, _| assert_eq!(ws.current, 1));
}

// ── Without its conversation ────────────────────────────────────────────────

/// A press shows it beside the list, from its record: no agent starts, no
/// tab opens, and it says from when it is.
#[gpui_kit::test]
fn a_press_opens_it_without_its_conversation(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.board();
    t.keep("other", "checklist", "Pasos", "otra");
    let before = t.agents();
    let list = t.library();
    t.click("artifacts-row-plan");
    let pane = t.surface();
    assert_eq!((t.title(pane), t.focused()), ("Plan".into(), Some(pane)));
    assert!(t.drawn(SAVED) && t.drawn(CARD) && t.drawn(GO) && !t.drawn(NOTE));
    let shown = t.ws.read_with(&t.cx, |ws, _| ws.tab().unwrap().leaves());
    assert_eq!(shown, [list, pane]);
    assert_eq!(t.agents(), before, "nobody else's agent");
    // Pressed again it is that one; another one takes its place.
    t.click("artifacts-row-plan");
    assert_eq!(t.surface(), pane);
    t.click("artifacts-row-other");
    let pane = t.surface();
    assert_eq!(t.title(pane), "Pasos");
    assert!(!t.drawn(CARD));
}

/// What needs the agent says to open the conversation, and nothing of the
/// session is asked for.
#[gpui_kit::test]
fn it_sends_nothing(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.move_card();
    t.click(SEND);
    assert!(t.drawn("genui-panel-send-error"), "it says why");
    assert!(t.drawn(SEND), "and keeps the change");
    let view = t.view();
    let ask = |t: &mut Test, event: DiagramEvent| {
        t.cx.update(|window, cx| window.clear_notifications(cx));
        t.wait();
        view.update(&mut t.cx, |view, cx| view.ask(event, cx));
        t.notes()
    };
    assert_eq!(ask(&mut t, DiagramEvent::Ask("About it".into())), 1);
    assert_eq!(ask(&mut t, DiagramEvent::Request("/x".into())), 1);
    assert_eq!(ask(&mut t, DiagramEvent::Expand), 0);
}

/// A page of the library runs, and what it tells the agent goes nowhere: a
/// message says so, and what it notes by itself doesn't.
#[gpui_kit::test]
fn a_page_is_refused_too(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let mut kept = artifact("page", "html", "Página", "pagos", 3600);
    (kept.folder, kept.session) = (t.folder(), Some(t.file("pagos")));
    kept.spec = json!({"html": "<p>hi</p>"});
    t.keep_this(&kept);
    std::fs::write(t.file("pagos"), "").unwrap();
    t.open(&kept.key(), None);
    assert!(t.drawn(SAVED) && t.drawn("genui-html-page"));
    let view = t.view();
    let send = |t: &mut Test, op: &str| {
        let change = json!({"op": op});
        let command =
            gentle_core::genui::event_command_json("page", 1, &[change], &[], &json!({}), None);
        view.update(&mut t.cx, |view, cx| {
            view.ask(DiagramEvent::Send(command), cx)
        });
        t.settle();
    };
    send(&mut t, "context");
    send(&mut t, "message");
    // Asking to be closed, it doesn't open anybody's conversation.
    let before = t.agents();
    view.update(&mut t.cx, |view, cx| {
        view.ask(DiagramEvent::Apart(false), cx)
    });
    assert_eq!((t.panes(PaneKind::Surface), t.agents()), (vec![], before));
}

#[gpui_kit::test]
fn it_goes_to_a_window_and_back(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, Some(Where::Window));
    assert_eq!((t.panes(PaneKind::Surface), t.windows()), (vec![], 2));
    let mut own = t.own_window();
    assert!(own.debug_bounds(SAVED).is_some() && own.debug_bounds(CARD).is_some());
    // Again: the same one. In a pane: it leaves the window.
    t.open(&which, None);
    assert_eq!(t.windows(), 2);
    click_away(&mut own, "genui-pane");
    let pane = t.surface();
    assert_eq!((t.windows(), t.focused()), (1, Some(pane)));
    assert!(t.drawn(SAVED));
    t.click("genui-window");
    assert_eq!((t.panes(PaneKind::Surface), t.windows()), (vec![], 2));
    t.open(&which, Some(Where::Pane));
    assert_eq!((t.panes(PaneKind::Surface).len(), t.windows()), (1, 1));
    // From its window, the conversation opens in the main one.
    t.open(&which, Some(Where::Window));
    let mut own = t.own_window();
    let (_, agents) = t.agents();
    click(&mut own, GO);
    assert_eq!((t.agents().1, t.windows()), (agents + 1, 2));
    // And its live board is drawn there, in the window it was.
    t.loaded();
    draw(&mut own);
    assert!(own.debug_bounds(CARD).is_some() && own.debug_bounds(SAVED).is_none());
    assert!(t.drawn("genui-window-here"), "the conversation says so");
    // The live one's own tool takes it to a pane too, pressed in its window.
    let mut own = t.own_window();
    click_away(&mut own, "genui-pane");
    let pane = t.surface();
    assert_eq!((t.windows(), t.focused()), (1, Some(pane)));
    assert!(t.drawn(CARD) && !t.drawn(SAVED));
    // Closed in a window, it goes back to its conversation.
    t.close(pane);
    t.open(&which, Some(Where::Window));
    assert_eq!(t.windows(), 2);
    let mut own = t.own_window();
    own.update(|window, _| window.remove_window());
    assert_eq!(t.windows(), 1);
    assert!(t.drawn(CARD) && !t.drawn("genui-window-here"));
}

#[gpui_kit::test]
fn a_table_of_an_answer_opens_in_the_viewer(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let orders = t.keep("orders", TABLE, "Pedidos", "pagos");
    let more = t.keep("more", TABLE, "Clientes", "pagos");
    t.open(&orders, None);
    let tables = t.panes(PaneKind::Table);
    assert_eq!(tables.len(), 1);
    let title = t.title(tables[0]);
    assert!(
        title.starts_with("Pedidos · "),
        "it says from when: {title}"
    );
    let source = t.fake.sources.lock().unwrap().last().cloned().unwrap();
    match source {
        gentle_core::table_query::Source::Rows { columns, rows, .. } => {
            assert_eq!(
                (columns, rows.len()),
                (vec!["Pedido".into(), "Total".into()], 3)
            );
        }
        other => panic!("{other:?}"),
    }
    // Once: again, it is that one.
    t.open(&orders, None);
    assert_eq!(
        (t.panes(PaneKind::Table), t.focused()),
        (tables.clone(), Some(tables[0]))
    );
    t.open(&more, Some(Where::Pane));
    assert_eq!(t.panes(PaneKind::Table).len(), 2);
    t.open(&orders, Some(Where::Window));
    assert_eq!((t.panes(PaneKind::Table).len(), t.windows()), (1, 2));
}

/// After a restart it is still that one, in a tab that was shown or not.
#[gpui_kit::test]
fn a_table_of_an_answer_has_one_viewer_after_a_restart(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let orders = t.keep("orders", TABLE, "Pedidos", "pagos");
    t.open(&orders, None);
    for shown in [true, false] {
        if !shown {
            t.library();
        }
        t.restart();
        t.ws.update(&mut t.cx, |ws, _| ws.libraries.tables.clear());
        t.open(&orders, None);
        assert_eq!(t.panes(PaneKind::Table).len(), 1, "shown {shown}");
    }
}

#[gpui_kit::test]
fn a_diagram_of_an_answer_opens_as_one(cx: &mut TestAppContext) {
    use crate::features::files::DiagramRendererState as Renderer;
    let mut t = start(cx);
    t.cx.update(|_, cx| Renderer::use_for_test(cx));
    let which = t.keep("app:mermaid:1", MERMAID, "Flujo", "pagos");
    t.open(&which, None);
    assert!(t.drawn(SAVED) && t.drawn("mermaid-picture"));
}

/// The table of an agent goes on to the viewer with the user's edits, as from
/// its conversation.
#[gpui_kit::test]
fn the_table_of_a_surface_goes_on_to_the_viewer(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.keep("risks", "table", "Riesgos", "pagos");
    t.open(&which, None);
    t.click("genui-table-viewer");
    let tables = t.panes(PaneKind::Table);
    assert_eq!(tables.len(), 1);
    assert_eq!(t.title(tables[0]), "Riesgos");
}

// ── Its edits and its conversation ──────────────────────────────────────────

/// The button opens the conversation beside it, and once it is loaded its
/// live surface is drawn in the same pane, with what was changed.
#[gpui_kit::test]
fn the_live_one_takes_its_place_with_the_edits(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    let pane = t.surface();
    t.move_card();
    t.wait();
    assert_eq!(
        t.edits(&which),
        (true, false),
        "the record's, until the live one has them"
    );
    let (_, agents) = t.agents();
    t.click(GO);
    assert_eq!(t.agents().1, agents + 1);
    assert!(t.drawn(SAVED), "until it is loaded");
    let session = t.loaded();
    assert_eq!(t.surface(), pane, "the same pane");
    assert!(!t.drawn(SAVED) && t.drawn(CARD) && t.drawn(SEND));
    assert!(
        t.drawn("genui-window-here"),
        "the conversation says where it is"
    );
    let live = session.read_with(&t.cx, |view, _| view.surface_panel("plan"));
    assert_eq!(live.read_with(&t.cx, |panel, _| panel.pending()), 1, "once");
    t.wait();
    assert_eq!(t.edits(&which), (false, true), "in its own file");
    // Its undo came too.
    t.click(CARD);
    t.undo();
    assert!(!t.drawn(SEND));
}

/// Changed again while the conversation was being read, or taken back: what
/// is in the pane is what counts.
#[gpui_kit::test]
fn what_was_done_while_it_loaded_isnt_lost(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.move_card();
    t.wait();
    t.click(GO);
    let pane = t.surface();
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.focus_pane(pane, window, cx));
    t.click("genui-card-two");
    t.cx.simulate_keystrokes("alt-right");
    let agent = t.ws.read_with(&t.cx, |ws, _| {
        let own = ws
            .panes
            .iter()
            .find(|(id, pane)| **id != t.agent && pane.session.is_some());
        *own.unwrap().0
    });
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.focus_pane(agent, window, cx));
    let session = t.loaded();
    let live = session.read_with(&t.cx, |view, _| view.surface_panel("plan"));
    assert_eq!(live.read_with(&t.cx, |panel, _| panel.pending()), 2);
    // Closed, the pane gives it back to the conversation with them.
    t.close(pane);
    assert_eq!(live.read_with(&t.cx, |panel, _| panel.pending()), 2);
    assert_eq!(t.panes(PaneKind::Surface), NONE);
}

/// Opened from the library while its conversation is open, it is the live
/// one: there is one editor only.
#[gpui_kit::test]
fn with_its_conversation_open_it_is_the_live_one(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.click(GO);
    t.loaded();
    let pane = t.surface();
    t.close(pane);
    let agents = t.agents();
    t.open(&which, None);
    // Alone in its tab, for no list asked for it.
    assert!(t.drawn(CARD) && !t.drawn(SAVED));
    t.surface();
    assert_eq!(t.agents(), agents);
}

/// The tab of the conversation is closed: the pane has what the library
/// keeps, with the changes not sent, instead of a note.
#[gpui_kit::test]
fn it_stays_when_its_conversation_is_closed(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.click(GO);
    let session = t.loaded();
    t.move_card();
    let pane = t.surface();
    let agent = t.ws.read_with(&t.cx, |ws, _| {
        let own = ws
            .panes
            .iter()
            .find(|(_, pane)| pane.session.as_ref() == Some(&session));
        *own.unwrap().0
    });
    drop(session);
    t.close(agent);
    assert_eq!(t.surface(), pane);
    assert!(t.drawn(SAVED) && t.drawn(SEND) && !t.drawn(NOTE));
    t.wait();
    assert_eq!(t.edits(&which), (false, true));
}

/// After a restart it is there again, saved, with its edits.
#[gpui_kit::test]
fn it_is_back_after_a_restart(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.move_card();
    let before = t.agents().1;
    t.restart();
    let pane = t.surface();
    assert_eq!(t.title(pane), "Plan");
    assert!(t.drawn(SAVED) && t.drawn(SEND) && !t.drawn(NOTE));
    assert!(t.agents().1 <= before, "its conversation stays closed");
    // Asked for, it is that one.
    t.open(&which, None);
    assert_eq!(t.surface(), pane);
}

/// A deleted conversation doesn't take the pane away: its edits are the
/// record's then, and come back from there.
#[gpui_kit::test]
fn a_deleted_conversation_leaves_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    std::fs::remove_file(t.file("pagos")).unwrap();
    t.move_card();
    t.wait();
    assert_eq!(t.edits(&which), (true, false));
    t.restart();
    let pane = t.surface();
    assert!(t.drawn(SAVED) && t.drawn(SEND));
    assert!(!t.drawn(GO), "there is no conversation to go to");
    // Without a record, there would be nothing to show.
    store::remove(&t.data(), &which).unwrap();
    t.restart();
    assert_eq!(t.panes(PaneKind::Surface), NONE);
    let _ = pane;
}

/// The conversation doesn't keep a diagram's edits: the record does.
#[gpui_kit::test]
fn a_diagrams_edits_are_the_records(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.keep("arch", "diagram", "Arquitectura", "pagos");
    t.open(&which, None);
    t.click("genui-add");
    t.cx.simulate_keystrokes("enter");
    assert!(t.drawn("genui-send"));
    t.wait();
    assert_eq!(t.edits(&which), (true, false));
    t.restart();
    assert!(t.drawn(SAVED) && t.drawn("genui-send"));
    // The live one has them, and so does the record.
    t.click(GO);
    t.loaded();
    assert!(!t.drawn(SAVED) && t.drawn("genui-send"));
    t.wait();
    assert_eq!(t.edits(&which), (true, false));
}

/// A form's answers are never written: closing it asks, and its live one
/// gets them as they were typed.
#[gpui_kit::test]
fn a_forms_answers_go_to_the_live_one(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let mut kept = artifact("ask", "form", "Preguntas", "pagos", 3600);
    (kept.folder, kept.session) = (t.folder(), Some(t.file("pagos")));
    kept.spec = json!({"fields": [{"id": "name", "label": "Name", "type": "text"}]});
    t.keep_this(&kept);
    let shown = json!({"id": "ask", "version": 1, "kind": "form", "title": "Preguntas",
        "spec": kept.spec});
    conversation(&t.file("pagos"), &shown);
    t.open(&kept.key(), None);
    t.click("genui-input-name");
    t.cx.simulate_input("Ana");
    let pane = t.surface();
    t.close(pane);
    assert!(t.cx.update(|window, cx| window.has_active_dialog(cx)));
    t.cx.update(|window, cx| window.close_all_dialogs(cx));
    t.wait();
    assert_eq!((t.surface(), t.edits(&kept.key())), (pane, (false, false)));
    t.click(GO);
    let session = t.loaded();
    let live = session.read_with(&t.cx, |view, _| view.surface_panel("ask"));
    let name = t.cx.update(|_, cx| live.read(cx).answer("name", cx));
    assert_eq!(name, Some(json!("Ana")));
}

/// Its conversation open without it (the agent closed it): the library's
/// stays, and its edits don't go where the open one writes its own.
#[gpui_kit::test]
fn one_the_agent_closed_stays_in_the_library(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    let closed = json!({"id": "plan", "version": 2, "kind": "kanban", "title": "Plan",
        "spec": spec("kanban"), "closed": true});
    conversation(&t.file("pagos"), &closed);
    t.open(&which, None);
    t.click(GO);
    t.loaded();
    let pane = t.surface();
    assert!(t.drawn(SAVED));
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.focus_pane(pane, window, cx));
    t.move_card();
    t.wait();
    assert_eq!(t.edits(&which), (true, false));
}

/// Nothing live is read: no command is asked about nor run, and it says that
/// the live part isn't there.
#[gpui_kit::test]
fn nothing_live_is_read(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let ran = t.dir.0.join("ran");
    let mut kept = artifact("live", "table", "En vivo", "pagos", 3600);
    (kept.folder, kept.session) = (t.folder(), Some(t.file("pagos")));
    let command = json!({"cmd": format!("touch {}", ran.display())});
    kept.spec = json!({"columns": ["name"], "rows": [{"id": "a", "name": "api"}],
        "live": {"source": "command", "command": command}});
    t.keep_this(&kept);
    t.open(&kept.key(), None);
    t.wait();
    assert!(t.drawn(SAVED) && t.drawn("genui-table-viewer"));
    assert!(!t.drawn("genui-live") && !t.drawn("genui-live-consent"));
    assert!(!ran.exists());
    let said = t.said();
    assert!(said.contains("sus datos en vivo no se guardan"), "{said}");
}

/// Its window asks as its pane does before a form's answers are lost, and
/// quitting counts them.
#[gpui_kit::test]
fn a_window_asks_for_a_forms_answers(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let mut kept = artifact("ask", "form", "Preguntas", "pagos", 3600);
    (kept.folder, kept.session) = (t.folder(), Some(t.file("pagos")));
    kept.spec = json!({"fields": [{"id": "name", "label": "Name", "type": "text"}]});
    t.keep_this(&kept);
    t.open(&kept.key(), Some(Where::Window));
    let mut own = t.own_window();
    let unsaved = |t: &Test| {
        t.ws.read_with(&t.cx, |ws, cx| ws.unsaved_surface_windows(cx))
    };
    assert_eq!(unsaved(&t), 0);
    click(&mut own, "genui-input-name");
    own.simulate_input("Ana");
    assert_eq!(unsaved(&t), 1);
    own.update(|window, cx| {
        window.dispatch_action(Box::new(super::super::ClosePane), cx);
    });
    own.run_until_parked();
    assert!(own.update(|window, cx| window.has_active_dialog(cx)));
    assert_eq!(t.windows(), 2);
}

/// What it says, whole and in a narrow pane.
#[gpui_kit::test]
fn it_says_from_when_it_is(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    let day = t.cx.update(|_, cx| {
        let kept = store::get(&store::data_dir(cx).unwrap(), &which).unwrap();
        artifacts::written_on(kept.updated, cx)
    });
    let expected = format!("De la biblioteca · versión del {day} · pagos");
    assert_eq!(t.said(), expected);
    for width in [1500., 700.] {
        t.cx.simulate_resize(size(px(width), px(900.)));
        t.settle();
        let [pane, go] = [SAVED, GO].map(|it| t.cx.debug_bounds(it).expect(it));
        assert!(
            go.right() <= pane.right() && go.left() >= pane.left(),
            "{width}"
        );
    }
}
