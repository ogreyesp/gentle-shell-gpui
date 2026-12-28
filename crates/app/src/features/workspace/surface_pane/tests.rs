//! A surface in a pane: the way there and back, the pane beside its
//! session, and what comes back when the app starts again.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

use super::super::layout::DropZone;
use super::super::view::tests::{agent_window, assert_seated, isolated, seat_at_left};
use super::super::{PaneId, SavedState, Tab, TabState, Workspace};
use crate::features::genui::SurfacePane;
use crate::features::session::SessionView;
use crate::shared::pane::{PaneDirection, PaneKind, PaneTree, SplitAxis};

mod mermaid;
mod one_agent;
mod page;

const PANE: &str = "genui-pane";
const WINDOW: &str = "genui-window";
const BACK: &str = "genui-window-back";
const HERE: &str = "genui-window-here";
const CARD: &str = "genui-card-one";

struct Test {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    session: Entity<SessionView>,
    agent: PaneId,
}

fn start(cx: &mut TestAppContext) -> Test {
    let (ws, cx, session, agent) = agent_window(cx);
    cx.simulate_resize(size(px(1500.), px(900.)));
    cx.run_until_parked();
    Test {
        ws,
        cx,
        session,
        agent,
    }
}

fn board(version: u64) -> Value {
    json!({"id": "plan", "version": version, "kind": "kanban", "title": "Plan",
        "inserted": version == 1, "spec": {"columns": ["Todo", "Done"], "cards": [
            {"id": "one", "title": "One", "column": "todo", "ref": "Cargo.toml"}]}})
}

impl Test {
    /// The agent of the conversation shows `details`.
    fn show(&mut self, details: Value) {
        self.session.update_in(&mut self.cx, |view, window, cx| {
            view.show_surface(details, window, cx)
        });
        self.settle();
    }

    fn settle(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            self.cx.update(|window, _| window.refresh());
        }
        self.cx.run_until_parked();
    }

    fn notes(&mut self) -> usize {
        self.settle();
        self.cx.update(|window, cx| window.notifications(cx).len())
    }

    fn clear_notes(&mut self) {
        self.cx.update(|window, cx| window.clear_notifications(cx));
        self.cx.executor().advance_clock(Duration::from_secs(1));
        assert_eq!(self.notes(), 0);
    }

    /// With no notice over what a test clicks.
    fn click(&mut self, selector: &'static str) {
        self.clear_notes();
        let at = self.cx.debug_bounds(selector).expect(selector).center();
        self.cx.simulate_click(at, Modifiers::none());
        self.settle();
    }

    fn drawn(&mut self, selector: &'static str) -> bool {
        self.settle();
        self.cx.debug_bounds(selector).is_some()
    }

    /// The panes of the shown tab, in reading order.
    fn leaves(&mut self) -> Vec<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| {
            ws.tab().map(|tab| tab.leaves()).unwrap_or_default()
        })
    }

    /// The one pane without a session, wherever it is.
    fn pane(&mut self) -> PaneId {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| {
            let others = ws.panes.iter().filter(|(_, pane)| pane.session.is_none());
            let others: Vec<PaneId> = others.map(|(id, _)| *id).collect();
            assert_eq!(others.len(), 1, "one pane for the surface");
            others[0]
        })
    }

    fn panes(&mut self) -> usize {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| ws.panes.len())
    }

    fn windows(&mut self) -> usize {
        self.settle();
        self.cx.windows().len()
    }

    fn close(&mut self, pane: PaneId) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.reveal_pane(pane, window, cx);
            ws.close_pane(pane, window, cx)
        });
        self.settle();
    }

    fn focused(&mut self) -> Option<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| ws.focused_pane())
    }

    fn own_window(&mut self) -> VisualTestContext {
        self.settle();
        let main = self.cx.update(|window, _| window.window_handle());
        let own = self.cx.windows().into_iter().find(|w| *w != main);
        VisualTestContext::from_window(own.expect("its window"), &self.cx)
    }
}

/// The tool takes the surface to a pane on the right of its session; the
/// conversation says so, and each way back closes the pane.
#[gpui::test]
fn a_surface_goes_to_a_pane_and_back(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(board(1));
    for back in [HERE, BACK] {
        t.click(PANE);
        let pane = t.pane();
        assert_eq!(t.leaves(), [t.agent, pane]);
        assert_eq!(t.focused(), Some(pane));
        t.ws.read_with(&t.cx, |ws, cx| {
            let tree = ws.tab().unwrap().built_tree().unwrap();
            let axis = match tree {
                PaneTree::Split { axis, .. } => *axis,
                _ => panic!("a split"),
            };
            assert_eq!(axis, SplitAxis::Horizontal);
            assert_eq!(ws.pane_title(pane), "Plan");
            assert!(ws.pane_agent(pane, cx).is_none(), "never the agent's own");
        });
        // Drawn there only, with no Pin or Expand.
        let here = t.cx.debug_bounds(HERE).expect("where it went");
        assert!(t.cx.debug_bounds(CARD).unwrap().left() > here.right());
        assert!(!t.drawn("genui-pin") && !t.drawn("genui-panel-expand") && !t.drawn(PANE));
        t.click(back);
        assert_eq!(t.leaves(), [t.agent], "{back}");
        assert_eq!(t.panes(), 1);
        assert!(t.drawn(CARD) && !t.drawn(HERE));
        assert_eq!(t.focused(), Some(t.agent));
    }
}

/// On the right with room for both, else below, else a tab of its own.
#[gpui::test]
fn the_pane_goes_where_it_fits(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(board(1));
    for (width, height, expected) in [
        (1100., 900., Some(SplitAxis::Horizontal)),
        (900., 900., Some(SplitAxis::Vertical)),
        (900., 380., None),
    ] {
        t.cx.simulate_resize(size(px(width), px(height)));
        let panel = t
            .session
            .read_with(&t.cx, |view, _| view.surface_panel("plan"));
        panel.update(&mut t.cx, |_, cx| {
            cx.emit(crate::features::genui::DiagramEvent::Pane)
        });
        let pane = t.pane();
        t.ws.read_with(&t.cx, |ws, _| {
            let axis = match ws.tab().unwrap().built_tree().unwrap() {
                PaneTree::Split { axis, .. } => Some(*axis),
                PaneTree::Leaf(leaf) => {
                    assert_eq!(*leaf, pane);
                    assert_eq!(ws.space().unwrap().tabs.len(), 2);
                    None
                }
            };
            assert_eq!(axis, expected, "{width} x {height}");
        });
        t.close(pane);
        assert_eq!((t.leaves(), t.panes()), (vec![t.agent], 1));
    }
}

/// Pinned or expanded, it leaves there and returns there; from the pane it
/// goes on to a window and from the window to a pane, one at a time.
#[gpui::test]
fn it_is_in_one_place_at_a_time(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(board(1));
    t.click("genui-pin");
    assert!(t.drawn("genui-pinned"));
    t.click(PANE);
    let pane = t.pane();
    assert!(!t.drawn("genui-pinned") && t.drawn(HERE) && t.drawn(CARD));
    t.close(pane);
    assert!(t.drawn("genui-pinned") && t.drawn(CARD));
    t.click("genui-unpin-here");

    let place = |t: &mut Test| {
        t.settle();
        t.cx.debug_bounds("genui-panel-expand")
    };
    let inline = place(&mut t);
    t.click("genui-panel-expand");
    let expanded = place(&mut t);
    assert!(!t.drawn("genui-pinned") && expanded.is_some() && expanded != inline);
    t.click(PANE);
    assert!(t.drawn(HERE), "the conversation is back");
    t.click(BACK);
    assert_eq!(place(&mut t), expanded);
    // By way of a window too.
    t.click(PANE);
    t.click(WINDOW);
    let mut own = t.own_window();
    own.update(|window, _| window.remove_window());
    assert_eq!((t.windows(), t.drawn(HERE)), (1, false));
    assert_eq!(place(&mut t), expanded);
    t.click(PANE);

    // On to a window, where the pane was goes.
    t.click(WINDOW);
    assert_eq!((t.windows(), t.panes(), t.leaves()), (2, 1, vec![t.agent]));
    assert!(!t.drawn(CARD));
    let mut own = t.own_window();
    assert!(own.debug_bounds(CARD).is_some() && own.debug_bounds(WINDOW).is_none());
    // And from it to a pane, which comes forward with its session's tab.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.switch_workspace(1, window, cx);
        ws.open_docs(window, cx);
    });
    own.update(|window, _| window.activate_window());
    own.run_until_parked();
    let at = own.debug_bounds(PANE).expect("the tool").center();
    own.simulate_click(at, Modifiers::none());
    assert_eq!((t.windows(), t.panes()), (1, 2));
    let pane = t.pane();
    assert_eq!(t.leaves(), [t.agent, pane]);
    assert!(t.cx.update(|window, _| window.is_window_active()));
    assert!(t.ws.read_with(&t.cx, |ws, _| ws.current == 0 && ws.overlay.is_none()));
    assert!(t.drawn(CARD));
    // Back where it was before both.
    t.click(BACK);
    assert_eq!((t.windows(), t.panes()), (1, 1));
    assert!(t.drawn(CARD) && !t.drawn(HERE));
}

/// From its window it goes to the pane it left, where it was; back in the
/// conversation, the next one opens as the first.
#[gpui::test]
fn from_its_window_it_goes_back_to_its_place(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(board(1));
    t.click(PANE);
    let pane = t.pane();
    seat_at_left(&t.ws, &mut t.cx, t.agent, pane);
    t.click(WINDOW);
    let mut own = t.own_window();
    let at = own.debug_bounds(PANE).expect("the tool").center();
    own.simulate_click(at, Modifiers::none());
    let pane = t.pane();
    assert_seated(&t.ws, &mut t.cx, t.agent, pane);
    // Its way of closing is the one it had.
    assert!(t.drawn(BACK) && !t.drawn("pane-close"));
    for window in [false, true] {
        if window {
            t.click(WINDOW);
            let mut own = t.own_window();
            own.update(|window, _| window.remove_window());
        } else {
            t.click(BACK);
        }
        t.click(PANE);
        let pane = t.pane();
        assert_eq!(t.leaves(), [t.agent, pane], "{window}");
    }
}

/// With the Command center in the place of the tabs, the agent closing the
/// surface takes its pane out behind it, and the window's tool leaves it for
/// the session's tab, with the pane beside it.
#[gpui::test]
fn a_surface_moves_behind_the_command_center(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let home = |t: &mut Test| {
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            ws.show_command_center(window, cx)
        });
        t.settle();
    };
    let at_home = |t: &Test| t.ws.read_with(&t.cx, |ws, _| ws.home.is_some());
    t.show(board(1));
    t.click(PANE);
    home(&mut t);
    t.show(closed(2));
    assert_eq!((t.panes(), at_home(&t)), (1, true));
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(t.agent, window, cx)
    });
    t.show(board(3));
    t.click(WINDOW);
    home(&mut t);
    let mut own = t.own_window();
    own.update(|window, _| window.activate_window());
    own.run_until_parked();
    let at = own.debug_bounds(PANE).expect("the tool").center();
    own.simulate_click(at, Modifiers::none());
    let pane = t.pane();
    assert_eq!((t.windows(), at_home(&t)), (1, false));
    assert_eq!(t.leaves(), [t.agent, pane]);
}

/// Closing the pane is Back here: the agent goes on, asked nothing, with
/// what was being done in it.
#[gpui::test]
fn closing_the_pane_leaves_the_agent_alone(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(board(1));
    t.click(PANE);
    t.click("genui-card-one");
    t.cx.simulate_keystrokes("alt-right");
    t.settle();
    assert!(t.drawn("genui-panel-send"), "a change to send");
    let (pane, session) = (t.pane(), t.session.clone());
    t.session.update(&mut t.cx, |view, cx| view.run_a_turn(cx));
    t.close(pane);
    assert!(!t.cx.update(|window, cx| window.has_active_dialog(cx)));
    assert_eq!((t.leaves(), t.panes()), (vec![t.agent], 1));
    assert!(t.drawn(CARD) && t.drawn("genui-panel-send"));
    t.ws.read_with(&t.cx, |ws, cx| {
        assert!(ws.pane_agent(t.agent, cx) == Some(session.clone()));
        assert!(session.read(cx).is_running());
    });
}

/// Asking about a card brings its session forward from wherever the pane
/// is; the pane alone in a workspace asks there too.
#[gpui::test]
fn asking_in_the_pane_brings_the_session_forward(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(board(1));
    t.click(PANE);
    let pane = t.pane();
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.drop_pane_on_workspace(pane, 1, window, cx);
        ws.switch_workspace(1, window, cx);
    });
    assert_eq!(t.leaves(), [pane]);
    t.click(CARD);
    t.click("genui-card-ask");
    assert_eq!(t.leaves(), [t.agent]);
    let composer = t.session.read_with(&t.cx, |view, _| view.composer());
    assert!(composer.read_with(&t.cx, |c, _| c.value().contains("“One”")));
    let keyboard = composer.read_with(&t.cx, gpui_kit::Focusable::focus_handle);
    assert!(t.cx.update(|window, _| keyboard.is_focused(window)));
}

/// The task board, from the island: its button shows the pane it is in.
#[gpui::test]
fn the_task_board_goes_to_a_pane_too(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.session
        .update(&mut t.cx, |view, cx| view.plan_tasks(&["Ship"], cx));
    t.click("todo-island-board");
    assert!(t.drawn("genui-pinned"));
    t.click(PANE);
    let pane = t.pane();
    assert!(!t.drawn("genui-pinned") && t.drawn("genui-card-ship"));
    t.session
        .update(&mut t.cx, |view, cx| view.plan_tasks(&["Read"], cx));
    assert!(t.drawn("genui-card-read") && !t.drawn("genui-card-ship"));
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.focus_pane(t.agent, window, cx)
    });
    t.click("todo-island-board");
    assert_eq!((t.focused(), t.panes()), (Some(pane), 2));
    t.close(pane);
    assert!(t.drawn("genui-pinned") && t.drawn("genui-card-read"));
}

const NOTE: &str = "surface-pane-note";
const OPEN: &str = "surface-pane-open";

/// A session file of its own; nothing reads what is in it here.
fn file(dir: &crate::TestDir, name: &str) -> PathBuf {
    let file = dir.0.join(name);
    std::fs::write(&file, "").unwrap();
    file
}

fn closed(version: u64) -> Value {
    json!({"id": "plan", "version": version, "kind": "kanban", "title": "Plan",
        "spec": {}, "closed": true})
}

impl Test {
    /// The conversation is saved in `file`, with the board in a pane.
    fn saved_with_pane(&mut self, file: &Path) -> PaneId {
        self.session.update(&mut self.cx, |view, cx| {
            view.saved_in(Some(file.into()), cx)
        });
        self.show(board(1));
        self.click(PANE);
        self.pane()
    }

    /// The agent the shown tab has now.
    fn agent_now(&mut self) -> Entity<SessionView> {
        self.settle();
        let session = self.ws.read_with(&self.cx, |ws, _| ws.active_session());
        session.expect("an agent")
    }

    fn agents(&mut self) -> usize {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| ws.sessions().len())
    }

    /// The surface is drawn in the pane, not in the conversation.
    fn assert_in_pane(&mut self, pane: PaneId) {
        assert!(self.drawn(CARD) && !self.drawn(NOTE), "in the pane");
        assert!(self.drawn(HERE), "the conversation says where it is");
        assert_eq!(self.pane(), pane);
    }
}

/// With its session behind another tab, or in another workspace, the pane
/// follows the agent: a version, another kind, and a close, after which it is
/// shown again in the conversation.
#[gpui::test]
fn the_pane_follows_the_agent_with_its_tab_behind(cx: &mut TestAppContext) {
    let mut t = start(cx);
    for space in [0, 1] {
        t.show(board(1));
        t.click(PANE);
        let pane = t.pane();
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            if space == 0 {
                ws.move_pane_to_new_tab(pane, None, window, cx);
            } else {
                ws.drop_pane_on_workspace(pane, 1, window, cx);
                ws.switch_workspace(1, window, cx);
            }
        });
        assert_eq!(t.leaves(), [pane]);
        t.show(
            json!({"id": "plan", "version": 2, "kind": "checklist", "title": "Steps",
            "spec": {"items": ["First"]}}),
        );
        assert!(t.drawn("genui-item-first") && !t.drawn(CARD));
        let title = t.ws.read_with(&t.cx, |ws, _| ws.pane_title(pane));
        assert_eq!(title, "Steps");
        assert!(t.drawn(BACK) && t.drawn(WINDOW) && !t.drawn(PANE));
        // The keyboard goes on in the new view.
        t.cx.update(|window, cx| {
            let focus = &t.ws.read(cx).panes[&pane].item.focus;
            assert!(focus.contains_focused(window, cx) && !focus.is_focused(window));
        });
        t.show(closed(3));
        assert_eq!(t.panes(), 1, "the agent closed it");
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            ws.reveal_pane(t.agent, window, cx)
        });
        t.show(board(4));
        assert!(t.drawn(CARD) && !t.drawn(HERE));
        assert_eq!(t.leaves(), [t.agent]);
        t.show(closed(5));
    }
    // A page too, there and back to a board.
    t.show(board(1));
    t.click(PANE);
    let pane = t.pane();
    t.show(
        json!({"id": "plan", "version": 2, "kind": "html", "title": "Page",
        "spec": {"html": "<p>hi</p>"}}),
    );
    assert_eq!((t.pane(), t.drawn(HERE)), (pane, true));
    assert!(t.drawn("genui-html-page") && !t.drawn(CARD));
    t.show(board(3));
    assert!(t.drawn(CARD) && !t.drawn("genui-html-page"));
}

/// Its session's tab is closed: the pane says so, and its button opens the
/// conversation again beside it, with the surface in the pane.
#[gpui::test]
fn the_pane_waits_for_its_closed_session(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let pane = t.saved_with_pane(&saved);
    t.session = t.agent_now();
    t.close(t.agent);
    assert_eq!((t.leaves(), t.agents()), (vec![pane], 0));
    assert!(t.drawn(NOTE) && !t.drawn(CARD));
    let title = t.ws.read_with(&t.cx, |ws, _| ws.pane_title(pane));
    assert_eq!(title, "Plan");

    let closed = t.cx.debug_bounds(OPEN).unwrap().size;
    t.click(OPEN);
    let leaves = t.leaves();
    assert_eq!((leaves.len(), leaves[1]), (2, pane), "beside it");
    t.session = t.agent_now();
    assert_eq!(
        t.session.read_with(&t.cx, |view, _| view.session_file()),
        Some(saved.clone())
    );
    // Until the conversation loads, the note stays, with its button: it
    // isn't known yet whether the surface is in it.
    assert!(t.drawn(NOTE) && t.drawn(OPEN));
    assert_eq!(t.cx.debug_bounds(OPEN).unwrap().size, closed);
    t.show(board(1));
    t.assert_in_pane(pane);
    // Loaded, what isn't in it is a note as well, whose button goes there.
    t.click(HERE);
    assert_eq!(t.panes(), 1);
}

/// The same closed tab brought back by Reopen closed.
#[gpui::test]
fn reopening_the_session_fills_its_pane(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let pane = t.saved_with_pane(&saved);
    t.close(t.agent);
    assert!(t.drawn(NOTE));
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reopen_closed(window, cx));
    t.session = t.agent_now();
    t.show(board(1));
    t.assert_in_pane(pane);
}

/// A conversation with no file can't be opened again: the pane goes with it.
#[gpui::test]
fn the_pane_goes_with_a_session_never_saved(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(board(1));
    t.click(PANE);
    // Not the last tab there, which asks about the workspace.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_agent_tab(ws.root(), window, cx)
    });
    let agent = t.agent;
    let own = std::mem::replace(
        &mut t.session,
        t.ws.read_with(&t.cx, |ws, _| ws.active_session().unwrap()),
    );
    drop(own);
    t.close(agent);
    assert_eq!((t.panes(), t.agents()), (1, 1));
}

/// The tab turns to another conversation (a resume, a new one): the pane
/// waits for its own, wherever that one shows next.
#[gpui::test]
fn the_pane_waits_while_its_tab_shows_another_conversation(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let (first, second) = (file(&dir, "a.jsonl"), file(&dir, "b.jsonl"));
    let mut t = start(cx);
    let pane = t.saved_with_pane(&first);
    for other in [Some(second), None] {
        t.session
            .update(&mut t.cx, |view, cx| view.turn_to(other, cx));
        // The same id is another surface there.
        t.show(
            json!({"id": "plan", "version": 1, "kind": "checklist", "title": "Else",
            "inserted": true, "spec": {"items": ["First"]}}),
        );
        assert!(t.drawn(NOTE) && t.drawn("genui-item-first") && !t.drawn(HERE));
        t.session
            .update(&mut t.cx, |view, cx| view.turn_to(Some(first.clone()), cx));
        assert!(t.drawn(NOTE), "nothing loaded yet");
        t.show(board(1));
        t.assert_in_pane(pane);
    }
    // Its button goes to the tab that has it, though the surface isn't in
    // the part that is loaded.
    t.session
        .update(&mut t.cx, |view, cx| view.turn_to(Some(first.clone()), cx));
    t.show(
        json!({"id": "other", "version": 1, "kind": "checklist", "title": "Other",
        "inserted": true, "spec": {"items": ["First"]}}),
    );
    assert!(t.drawn(NOTE));
    let missing = t.cx.debug_bounds(OPEN).unwrap().size;
    t.click(OPEN);
    assert_eq!((t.agents(), t.focused()), (1, Some(t.agent)));
    // With that tab gone, it is about a conversation to open again.
    t.close(t.agent);
    assert_ne!(t.cx.debug_bounds(OPEN).unwrap().size, missing);
    t.click(OPEN);
    t.session = t.agent_now();
    t.agent = t.focused().unwrap();
    // The agent closed it meanwhile: nothing to wait for.
    t.show(closed(2));
    assert_eq!(t.leaves(), [t.agent]);
}

/// The tab learns that it shows another conversation while it is drawn: the
/// note is drawn all the same, without anything else asking for a frame.
#[gpui::test]
fn a_change_seen_while_drawing_is_drawn(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    t.saved_with_pane(&saved);
    t.session.update(&mut t.cx, |view, cx| view.forget_all(cx));
    t.cx.run_until_parked();
    assert!(t.cx.debug_bounds(NOTE).is_some());
}

/// A fork leaves the pane with the original conversation, in its tab.
#[gpui::test]
fn a_fork_leaves_the_pane_with_the_original(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let (original, forked) = (file(&dir, "a.jsonl"), file(&dir, "b.jsonl"));
    let mut t = start(cx);
    let pane = t.saved_with_pane(&original);
    t.session.update(&mut t.cx, |view, cx| {
        view.turn_to(None, cx);
        cx.emit(crate::features::session::SessionEvent::ForkCreated {
            original: original.clone(),
        });
        view.saved_in(Some(forked), cx);
    });
    t.show(board(1));
    assert!(t.drawn(CARD) && !t.drawn(HERE), "the fork has its own");
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reveal_pane(pane, window, cx));
    let leaves = t.leaves();
    assert_eq!((leaves.len(), leaves[1]), (2, pane));
    assert!(t.drawn(NOTE));
    t.session =
        t.ws.read_with(&t.cx, |ws, _| ws.panes[&leaves[0]].session.clone().unwrap());
    t.show(board(1));
    t.assert_in_pane(pane);
}

/// Reopen closed brings back the pane, with the surface in it again, unless
/// it went somewhere else since.
#[gpui::test]
fn a_closed_pane_can_be_brought_back(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let pane = t.saved_with_pane(&saved);
    let reopen = |t: &mut Test| {
        t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reopen_closed(window, cx));
        t.settle();
    };
    t.close(pane);
    assert!(!t.drawn(HERE));
    reopen(&mut t);
    let pane = t.pane();
    assert_eq!(t.leaves(), [t.agent, pane]);
    t.assert_in_pane(pane);

    t.close(pane);
    t.click(PANE);
    let another = t.pane();
    reopen(&mut t);
    t.assert_in_pane(another);
}

/// The task board isn't in the conversation: its pane comes back as well.
#[gpui::test]
fn the_task_boards_pane_comes_back(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    t.session.update(&mut t.cx, |view, cx| {
        view.saved_in(Some(saved.clone()), cx);
        view.plan_tasks(&["Ship"], cx)
    });
    t.show(board(1));
    t.click("todo-island-board");
    let tool = t.cx.debug_bounds("genui-pinned").unwrap();
    assert!(tool.contains(&t.cx.debug_bounds(PANE).unwrap().center()));
    t.click(PANE);
    let pane = t.pane();
    t.close(pane);
    t.click("genui-unpin-app:todo-board");
    assert!(!t.drawn("genui-card-ship"));
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reopen_closed(window, cx));
    assert!(t.drawn("genui-card-ship") && t.panes() == 2);
}

/// A pane that can't be brought back (its conversation has no file) closes
/// without a word: the notice would name what was closed before it.
#[gpui::test]
fn closing_it_never_offers_to_reopen_something_else(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_agent_tab(ws.root(), window, cx);
        ws.close_pane(ws.focused_pane().unwrap(), window, cx);
    });
    t.show(board(1));
    t.click(PANE);
    let pane = t.pane();
    t.clear_notes();
    t.close(pane);
    assert_eq!(t.notes(), 0);
    assert!(t.drawn(CARD) && t.panes() == 1);
}

/// Nor does closing its tab, or several at once.
#[gpui::test]
fn closing_its_tab_never_offers_it_either(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_agent_tab(ws.root(), window, cx);
        ws.close_pane(ws.focused_pane().unwrap(), window, cx);
    });
    t.show(board(1));
    for several in [false, true] {
        t.click(PANE);
        let pane = t.pane();
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            ws.move_pane_to_new_tab(pane, None, window, cx)
        });
        t.clear_notes();
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            let id = ws.tab().unwrap().id;
            if several {
                ws.close_selected_tabs(0, vec![id], window, cx);
            } else {
                ws.close_tab_by_id(id, window, cx);
            }
        });
        assert_eq!((t.notes(), t.panes()), (0, 1), "several: {several}");
        assert!(t.drawn(CARD));
    }
}

/// The agent closes the surface while the person types somewhere else: the
/// keyboard stays there, with the pane beside the agent or in its own tab.
#[gpui::test]
fn the_agents_close_leaves_the_keyboard_where_it_is(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let search = t.ws.read_with(&t.cx, |ws, _| ws.tab_search.clone());
    let search = search.read_with(&t.cx, gpui_kit::Focusable::focus_handle);
    for own_tab in [false, true] {
        for typing in [true, false] {
            t.show(board(1));
            t.click(PANE);
            let pane = t.pane();
            if own_tab {
                t.ws.update_in(&mut t.cx, |ws, window, cx| {
                    ws.move_pane_to_new_tab(pane, None, window, cx)
                });
            }
            if typing {
                t.cx.update(|window, cx| window.focus(&search, cx));
            }
            t.settle();
            t.show(closed(2));
            assert_eq!(t.leaves(), [t.agent]);
            let composer = t.session.read_with(&t.cx, |view, _| view.composer());
            let composer = composer.read_with(&t.cx, gpui_kit::Focusable::focus_handle);
            let at = if typing { &search } else { &composer };
            assert!(
                t.cx.update(|window, _| at.is_focused(window)),
                "own tab: {own_tab}, typing: {typing}"
            );
        }
    }
}

/// Reading older pages says nothing of what is in the conversation now: the
/// pane waits for its end.
#[gpui::test]
fn older_pages_never_fill_a_pane(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let pane = t.saved_with_pane(&saved);
    t.close(pane);
    let old = json!({"id": "plan", "version": 1, "kind": "checklist", "title": "Old",
        "inserted": true, "spec": {"items": ["First"]}});
    t.session
        .update(&mut t.cx, |view, cx| view.read_older(Some(old), cx));
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reopen_closed(window, cx));
    assert!(t.drawn(NOTE) && !t.drawn(HERE));
    t.session
        .update(&mut t.cx, |view, cx| view.read_older(None, cx));
    let pane = t.pane();
    t.assert_in_pane(pane);
}

/// The agent made a page of the surface while its pane waited: the pane shows
/// the page.
#[gpui::test]
fn a_pane_that_waits_gets_what_is_a_page_by_now(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    t.saved_with_pane(&saved);
    t.close(t.agent);
    t.click(OPEN);
    t.session = t.agent_now();
    t.show(
        json!({"id": "plan", "version": 2, "kind": "html", "title": "Page",
        "inserted": true, "spec": {"html": "<p>hi</p>"}}),
    );
    assert_eq!((t.panes(), t.drawn(HERE)), (2, true));
    assert!(t.drawn("genui-html-page") && !t.drawn(NOTE));
}

/// A saved conversation in which the agent showed the board.
fn conversation(file: &Path) {
    conversation_with(file, board(1));
}

/// The same, showing `details`.
fn conversation_with(file: &Path, details: Value) {
    let args = json!({"action": "show", "id": "plan", "kind": details["kind"]});
    let messages = [
        json!({"role": "user", "content": "plan it"}),
        json!({"role": "assistant", "stopReason": "toolUse", "content": [
            {"type": "toolCall", "id": "t1", "name": gentle_core::genui::TOOL, "arguments": args}]}),
        json!({"role": "toolResult", "toolCallId": "t1", "isError": false,
            "content": [{"type": "text", "text": "ok"}], "details": details}),
    ];
    let mut text = format!(
        "{}\n",
        json!({"type": "session", "version": 3, "id": "a", "cwd": "/w",
            "timestamp": "2026-01-01T00:00:00.000Z"})
    );
    for (ix, message) in messages.into_iter().enumerate() {
        let parent = ix.checked_sub(1).map(|ix| ix.to_string());
        let line = json!({"type": "message", "id": ix.to_string(), "parentId": parent,
            "message": message});
        text += &format!("{line}\n");
    }
    std::fs::write(file, text).unwrap();
}

impl Test {
    /// The app closes and opens again on what it saved, after `change`.
    fn restart(&mut self, change: impl Fn(String) -> String) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            let saved = serde_json::to_string_pretty(&ws.snapshot(cx)).unwrap();
            let state: SavedState = serde_json::from_str(&change(saved)).unwrap();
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

    /// The shown tab's agent reads its conversation from its file.
    fn load(&mut self) {
        self.session = self.agent_now();
        self.session.update(&mut self.cx, |view, cx| {
            let file = view.session_file().expect("the conversation it resumes");
            view.load_saved(file, cx)
        });
        self.settle();
    }
}

/// After a restart the pane is where it was, saying what it waits for until
/// its session, in its tab or in another, loads the conversation.
#[gpui::test]
fn the_pane_is_back_after_a_restart(cx: &mut TestAppContext) {
    if isolated("features::workspace::surface_pane::tests::the_pane_is_back_after_a_restart") {
        return;
    }
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    conversation(&saved);
    let mut t = start(cx);
    t.saved_with_pane(&saved);
    t.restart(|saved| saved);
    let pane = t.pane();
    let leaves = t.leaves();
    assert_eq!((leaves.len(), leaves[1]), (2, pane));
    assert!(t.drawn(NOTE) && t.drawn(OPEN));
    let title = t.ws.read_with(&t.cx, |ws, _| ws.pane_title(pane));
    assert_eq!(title, "Plan");
    t.load();
    t.assert_in_pane(pane);

    // In a tab of its own, with its session's not shown yet.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.move_pane_to_new_tab(pane, None, window, cx)
    });
    t.restart(|saved| saved);
    let pane = t.pane();
    assert_eq!((t.leaves(), t.agents()), (vec![pane], 0));
    assert!(t.drawn(NOTE));
    t.click(OPEN);
    assert_eq!(
        (t.agents(), t.panes()),
        (1, 2),
        "the tab it has, not another"
    );
    t.load();
    assert!(t.drawn(HERE) && !t.drawn(CARD));
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reveal_pane(pane, window, cx));
    assert!(t.drawn(CARD) && !t.drawn(NOTE));
}

/// Pinned as well, the surface goes from the note to the pane: it is never
/// drawn at the side in between.
#[gpui::test]
fn a_pinned_surface_goes_straight_to_its_pane(cx: &mut TestAppContext) {
    if isolated(
        "features::workspace::surface_pane::tests::a_pinned_surface_goes_straight_to_its_pane",
    ) {
        return;
    }
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    conversation(&saved);
    let mut t = start(cx);
    t.session
        .update(&mut t.cx, |view, cx| view.saved_in(Some(saved.clone()), cx));
    t.show(board(1));
    t.click("genui-pin");
    t.click(PANE);
    t.restart(|saved| saved);
    let pane = t.pane();
    t.session = t.agent_now();
    let filled = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = filled.clone();
    t.cx.update(|_, cx| {
        cx.subscribe(&t.session, move |_, event, _| {
            if matches!(
                event,
                crate::features::session::SessionEvent::SurfacesChanged
            ) {
                seen.set(seen.get().or(Some(SessionView::draws())));
            }
        })
        .detach()
    });
    let before = SessionView::draws();
    t.session
        .update(&mut t.cx, |view, cx| view.load_saved(saved, cx));
    t.assert_in_pane(pane);
    assert_eq!(filled.get(), Some(before), "before it is drawn");
}

/// An entry that says too little, points nowhere or comes twice is left out,
/// with the rest of its tab as it was.
#[gpui::test]
fn an_entry_that_leads_nowhere_is_ignored(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    t.saved_with_pane(&saved);
    let id = r#""surface": "plan""#;
    for (from, to) in [
        (id, r#""surface": 7"#),
        (id, r#""surface": """#),
        (id, r#""surface": "app:other""#),
        (id, r#""other": "plan""#),
        ("a.jsonl", "gone.jsonl"),
    ] {
        t.restart(|saved| {
            assert!(saved.contains(from));
            saved.replace(from, to)
        });
        assert_eq!((t.panes(), t.agents()), (1, 1), "{to}");
        let agent = t.leaves();
        t.session = t.agent_now();
        t.session
            .update(&mut t.cx, |view, cx| view.saved_in(Some(saved.clone()), cx));
        t.show(board(1));
        t.click(PANE);
        assert_eq!(t.leaves()[0], agent[0]);
    }
    // Twice: the first to be filled stays.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        let pane = ws.focused_pane().unwrap();
        let saved = ws.saved_pane(pane, cx).unwrap();
        let twin = ws.restore_pane_in_space(0, &saved, window, cx).unwrap();
        ws.push_pane_tab(twin, window, cx);
    });
    t.settle();
    assert_eq!((t.panes(), t.leaves().len()), (2, 2));
    assert!(t.drawn(CARD));
}

/// A pane is no conversation of its own: it doesn't keep its file from being
/// deleted, nor takes the name the conversation is given.
#[gpui::test]
fn the_pane_is_no_conversation(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let pane = t.saved_with_pane(&saved);
    t.session
        .update(&mut t.cx, |view, cx| view.rename("Mine".into(), cx));
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        assert_eq!(ws.pane_title(pane), "Plan");
        assert_eq!(ws.open_conversations(cx).len(), 1);
        ws.move_pane_to_new_tab(pane, None, window, cx);
        ws.start_tab_rename(1, window, cx);
        assert!(ws.renaming.is_none());
        ws.activate(0, window, cx);
    });
    t.close(t.agent);
    t.ws.read_with(&t.cx, |ws, cx| {
        assert_eq!(ws.open_conversations(cx).len(), 0, "it only waits");
    });
    // Not built yet, either: shown is the other workspace's tab.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.switch_workspace(1, window, cx);
        ws.open_agent_tab(ws.root(), window, cx);
    });
    t.restart(|saved| saved);
    t.ws.update_in(&mut t.cx, |ws, _, cx| {
        assert!(!ws.spaces[0].tabs[0].is_built());
        assert_eq!(ws.open_conversations(cx).len(), 0);
        ws.show_renamed(std::slice::from_ref(&saved), "Mine", cx);
        let pane = ws.spaces[0].tabs[0].state.saved_focused().unwrap();
        assert_eq!(pane.title.as_deref(), Some("Plan"));
    });

    // Its file deleted meanwhile, the button opens nothing.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.switch_workspace(0, window, cx)
    });
    assert!(t.drawn(NOTE));
    std::fs::remove_file(&saved).unwrap();
    let agents = t.agents();
    t.click(OPEN);
    assert_eq!((t.agents(), t.panes()), (agents, agents + 1));
    assert_eq!(t.notes(), 1);
}

/// Focus, zoom, a split of its own and a drag to another place: as any pane,
/// with the surface alive in it all along.
#[gpui::test]
fn the_pane_moves_like_the_others(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(board(1));
    t.click(PANE);
    let (pane, agent) = (t.pane(), t.agent);
    let entry = |t: &Test| {
        t.ws.read_with(&t.cx, |ws, cx| {
            let tab = ws.sidebar_tabs(0, cx).remove(0);
            (tab.kind, tab.title.to_string())
        })
    };
    assert_eq!(entry(&t), (PaneKind::Surface, "Plan".into()));
    // The keyboard goes from one to the other, and into the surface.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.focus_neighbour(PaneDirection::Left, window, cx);
        assert_eq!(ws.focused_pane(), Some(agent));
        ws.focus_neighbour(PaneDirection::Right, window, cx);
        assert_eq!(ws.focused_pane(), Some(pane));
    });
    t.click(CARD);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.focus_pane(agent, window, cx);
        ws.focus_pane(pane, window, cx);
    });
    t.cx.simulate_keystrokes("alt-right");
    assert!(t.drawn("genui-panel-send"), "its keys act on the card");
    // Esc there leaves it where it is.
    t.cx.simulate_keystrokes("escape");
    t.cx.simulate_keystrokes("escape");
    assert_eq!(t.leaves(), [agent, pane]);

    let zoom = |t: &mut Test| {
        t.ws.update_in(&mut t.cx, |ws, window, cx| ws.toggle_pane_zoom(window, cx));
    };
    zoom(&mut t);
    assert!(t.drawn(CARD) && !t.drawn(HERE));
    zoom(&mut t);
    assert!(t.drawn(CARD) && t.drawn(HERE));

    // Another of the same kind is an agent, in the conversation's folder.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.split(SplitAxis::Vertical, None, false, window, cx)
    });
    let new = t.focused().unwrap();
    t.ws.read_with(&t.cx, |ws, cx| {
        let cwd = |id| ws.pane_cwd(&ws.panes[&id], cx);
        assert_eq!(ws.panes[&new].item.kind, PaneKind::Agent);
        assert_eq!((cwd(new), cwd(pane)), (cwd(agent), cwd(agent)));
    });
    t.close(new);

    // To the other side, to a tab of its own, and back beside the agent.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.move_pane(pane, agent, DropZone::Left, window, cx)
    });
    assert_eq!(t.leaves(), [pane, agent]);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.drop_pane_on_tab_list(pane, 1, window, cx)
    });
    assert_eq!(t.leaves(), [pane]);
    assert!(t.drawn(CARD) && t.drawn("genui-panel-send"));
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        let tab = ws.tab().unwrap().id;
        ws.activate(0, window, cx);
        ws.drop_tab_on_pane(tab, agent, DropZone::Right, window, cx);
    });
    assert_eq!(t.leaves(), [agent, pane]);
    t.click(BACK);
    assert!(t.drawn(CARD) && t.drawn("genui-panel-send") && t.panes() == 1);
}

/// Next and previous agent still find the tab whose surface has the focus,
/// and not one with a surface alone.
#[gpui::test]
fn its_tab_is_still_its_agents(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(board(1));
    t.click(PANE);
    let pane = t.pane();
    t.ws.read_with(&t.cx, |ws, _| assert_eq!(ws.agent_tabs(), [true]));
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.move_pane_to_new_tab(pane, None, window, cx);
        assert_eq!(ws.agent_tabs(), [true, false]);
    });
}

/// Alone with the keyboard, a pane that waits opens its conversation.
#[gpui::test]
fn enter_opens_the_conversation_it_waits_for(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let pane = t.saved_with_pane(&saved);
    t.close(t.agent);
    assert_eq!((t.focused(), t.agents()), (Some(pane), 0));
    t.cx.simulate_keystrokes("enter");
    assert_eq!((t.agents(), t.panes()), (1, 2));
}

impl Test {
    /// Size the window so the one pane shown is `width` x `height`.
    fn size_pane(&mut self, width: f32, height: f32) {
        let mut window = (width + 60., height + 60.);
        for _ in 0..4 {
            self.cx.simulate_resize(size(px(window.0), px(window.1)));
            self.settle();
            let pane = self.cx.debug_bounds("workspace-sibling-pane").unwrap();
            window.0 += width - f32::from(pane.size.width);
            window.1 += height - f32::from(pane.size.height);
        }
        let pane = self.cx.debug_bounds("workspace-sibling-pane").unwrap();
        assert!((f32::from(pane.size.width) - width).abs() < 1.);
    }

    fn assert_inside(&mut self, controls: &[&'static str], what: &str) {
        let pane = self.cx.debug_bounds("workspace-sibling-pane").unwrap();
        for control in controls {
            let at = self.cx.debug_bounds(control).expect(control);
            assert!(
                at.left() >= pane.left()
                    && at.right() <= pane.right()
                    && at.bottom() <= pane.bottom(),
                "{control} of {what}: {at:?} in {pane:?}"
            );
        }
    }
}

/// At the smallest a pane is, 320 x 200 px at any interface size, nothing to
/// press is out of it: the tools of the conversation's card and of the pane,
/// and the button of the note.
#[gpui::test]
fn its_controls_fit_the_smallest_pane(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    t.session
        .update(&mut t.cx, |view, cx| view.saved_in(Some(saved), cx));
    let nodes = json!({"nodes": [{"id": "a", "label": "A"}]});
    let review = json!({"files": [{"path": "a.rs", "hunks": [
        {"id": "h", "oldStart": 1, "newStart": 1, "lines": ["+a"]}]}]});
    let mut version = 10;
    for scale in [0.8, 1., 1.5] {
        t.cx.update(|window, cx| {
            gpui_kit::component::Theme::global_mut(cx).font_size = px(16. * scale);
            window.refresh();
        });
        for (kind, spec, expand) in [
            ("diagram", nodes.clone(), "genui-expand"),
            ("kanban", board(1)["spec"].clone(), "genui-panel-expand"),
            ("review", review.clone(), "genui-panel-expand"),
        ] {
            let what = format!("{kind} at {scale}");
            version += 2;
            t.show(
                json!({"id": "plan", "version": version, "kind": kind, "spec": spec,
                "title": "A long title for a map of it all", "inserted": true}),
            );
            t.size_pane(320. * scale, 1600.);
            t.assert_inside(&["genui-pin", "genui-export", WINDOW, PANE, expand], &what);
            t.click(PANE);
            let pane = t.pane();
            t.ws.update_in(&mut t.cx, |ws, window, cx| {
                ws.move_pane_to_new_tab(pane, None, window, cx)
            });
            t.size_pane(320. * scale, 200. * scale);
            t.assert_inside(&["genui-export", WINDOW, BACK], &what);
            t.click(BACK);
            t.show(closed(version + 1));
        }
    }
    t.show(board(version + 2));
    t.size_pane(700., 1600.);
    t.click(PANE);
    t.close(t.agent);
    t.cx.update(|window, cx| {
        crate::shared::language::use_for_test("es", cx);
        window.refresh();
    });
    t.size_pane(480., 300.);
    t.assert_inside(&[NOTE, OPEN], "the note");
}

/// A surface found again in an older part of its conversation goes to the
/// pane that waits for it, not to a second one.
#[gpui::test]
fn a_waiting_pane_takes_the_surface_opened_again(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let pane = t.saved_with_pane(&saved);
    t.close(t.agent);
    assert!(t.drawn(NOTE));
    let new = |id: &str, t: &mut Test| {
        let (id, file) = (id.to_string(), Some(saved.clone()));
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            let view = cx.new(|cx| SurfacePane::new(id, file, "Again".into(), cx));
            ws.show_surface_pane(pane, &view, window, cx);
        });
    };
    new("plan", &mut t);
    assert_eq!((t.pane(), t.focused()), (pane, Some(pane)));
    let title = t.ws.read_with(&t.cx, |ws, _| ws.pane_title(pane));
    assert_eq!(title, "Again");
    new("other", &mut t);
    assert_eq!(t.panes(), 2);
}
