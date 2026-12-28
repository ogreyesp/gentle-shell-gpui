//! What the library keeps of a conversation that isn't in this folder, or in
//! this computer, any more or at all.

use gentle_core::artifacts::Machine;

use super::*;
use crate::features::remote::{OpenSession, SessionRef};

const THERE: &str = "/home/other/sessions/r.jsonl";

impl Test {
    /// The board of a conversation of the machine "studio".
    fn remote_board(&self) -> Key {
        let mut kept = artifact("plan", "kanban", "Plan", "pagos", 3600);
        (kept.folder, kept.session) = (self.folder(), Some(THERE.into()));
        kept.machine = Some(Machine {
            key: "SHA256:studio".into(),
            name: "studio".into(),
        });
        self.keep_this(&kept);
        kept.key()
    }

    /// Follow that conversation in a tab, where the agent shows the board.
    fn follow_remote(&mut self) -> (PaneId, Entity<SessionView>) {
        let at = SessionRef {
            machine: "SHA256:studio".into(),
            machine_name: "studio".into(),
            session: "s1".into(),
            title: "app".into(),
        };
        let before = self.panes(PaneKind::Agent);
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.on_open_remote_session(&OpenSession(at), window, cx)
        });
        let now = self.panes(PaneKind::Agent);
        let pane = now.into_iter().find(|id| !before.contains(id)).unwrap();
        let session = self
            .ws
            .read_with(&self.cx, |ws, _| ws.panes[&pane].session.clone().unwrap());
        let shown = json!({"id": "plan", "version": 1, "kind": "kanban", "title": "Plan",
            "spec": spec("kanban"), "inserted": true});
        session.update_in(&mut self.cx, |view, window, cx| {
            view.show_surface(shown, window, cx);
            view.saved_in(Some(THERE.into()), cx);
        });
        self.wait();
        (pane, session)
    }
}

/// It says where its conversation is, and never that it is gone: nobody
/// here knows.
#[gpui_kit::test]
fn one_of_another_machine_says_whose_it_is(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.remote_board();
    t.open(&which, None);
    let said = t.said();
    assert!(said.contains("studio"), "{said}");
    assert!(!said.contains("ya no está"), "{said}");
    assert!(!t.drawn(GO));
    t.move_card();
    t.click(SEND);
    t.cx.simulate_accessibility_activation();
    t.settle();
    let tree = t.cx.update(|window, _| window.debug_a11y_tree_json());
    let tree = tree.expect("a tree");
    assert!(t.drawn("genui-panel-send-error"));
    assert!(!tree.contains("no hay ningún agente"));
}

/// Taking it out doesn't say that it is the only copy left.
#[gpui_kit::test]
fn taking_out_one_of_another_machine_says_what_is_known(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.remote_board();
    t.library();
    t.wait();
    click(&mut t.cx, "artifacts-menu-plan");
    t.cx.simulate_keystrokes("up enter");
    t.settle();
    assert!(t.cx.update(|window, cx| window.has_active_dialog(cx)));
    t.cx.simulate_accessibility_activation();
    t.settle();
    let tree = t.cx.update(|window, _| window.debug_a11y_tree_json());
    let tree = tree.expect("a tree");
    assert!(!tree.contains("única copia"), "{tree}");
    assert!(tree.contains("studio"));
}

/// Its tab gives it the live one, with what was changed, and leaves it the
/// saved one again as it closes.
#[gpui_kit::test]
fn the_tab_of_another_machine_gives_the_live_one(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.remote_board();
    t.open(&which, None);
    t.move_card();
    t.wait();
    let (tab, session) = t.follow_remote();
    let pane = t.surface();
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reveal_pane(pane, window, cx));
    assert!(!t.drawn(SAVED) && t.drawn(SEND));
    let live = session.read_with(&t.cx, |view, _| view.surface_panel("plan"));
    assert_eq!(live.read_with(&t.cx, |panel, _| panel.pending()), 1);
    // Asked for in the library, it is that one.
    t.open(&which, None);
    assert_eq!(t.surface(), pane);
    drop(live);
    drop(session);
    t.close(tab);
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reveal_pane(pane, window, cx));
    assert!(t.drawn(SAVED) && t.drawn(SEND));
    // And with its tab open first, there is one editor too.
    t.close(pane);
    let (_, session) = t.follow_remote();
    t.open(&which, None);
    assert!(!t.drawn(SAVED));
    t.surface();
    drop(session);
}

/// The conversation goes on in another folder: what is open of it, and what
/// was changed in it, go along.
#[gpui_kit::test]
fn a_pane_follows_its_record_to_another_folder(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    let mut moved = store::get(&t.data(), &which).unwrap();
    moved.folder = t.dir.0.join("worktree");
    std::fs::create_dir(&moved.folder).unwrap();
    store::save(&t.data(), &moved).unwrap();
    t.move_card();
    t.wait();
    assert_eq!(t.edits(&moved.key()), (true, false));
    let pane = t.surface();
    t.open(&moved.key(), None);
    assert_eq!(t.surface(), pane);
    t.restart();
    assert!(t.drawn(SAVED) && t.drawn(SEND));
}
