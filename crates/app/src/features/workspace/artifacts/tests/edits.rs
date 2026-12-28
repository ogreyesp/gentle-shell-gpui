//! Where the changes made in the library are at each moment, and who has them
//! next: the faults of the review of 2026-12-28, one test each at least.

use gentle_core::genui::Outcome;

use super::*;

impl Test {
    /// Open the conversation `name` in a tab of its own.
    fn conv(&mut self, name: &str) -> Entity<SessionView> {
        let (file, folder) = (self.file(name), self.folder());
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.go_to_conversation(file, folder, None, window, cx)
        });
        self.loaded()
    }

    /// Close the tab of `session`.
    fn close_conv(&mut self, session: Entity<SessionView>) {
        let agent = self.ws.read_with(&self.cx, |ws, _| {
            let mut panes = ws.panes.iter();
            let own = panes.find(|(_, pane)| pane.session.as_ref() == Some(&session));
            *own.unwrap().0
        });
        drop(session);
        self.close(agent);
    }

    fn close_surface(&mut self) {
        let pane = self.surface();
        self.close(pane);
    }

    /// The changes to be sent of the live surface `id`.
    fn pending(&mut self, session: &Entity<SessionView>, id: &str) -> usize {
        self.wait();
        let live = session.read_with(&self.cx, |view, _| view.surface_panel(id));
        live.read_with(&self.cx, |panel, _| panel.pending())
    }

    /// The conversation `whose` keeps `entry` for the surface `id`.
    fn write_edits(&self, whose: &str, id: &str, entry: Value) {
        let file = self.file(whose).to_string_lossy().into_owned();
        let kept = json!({"sessions": {file: {id: entry}}});
        std::fs::write(self.data().join("genui-edits.json"), kept.to_string()).unwrap();
    }

    fn raw_edits(&self) -> Value {
        let kept = std::fs::read_to_string(self.data().join("genui-edits.json"));
        serde_json::from_str(&kept.unwrap_or_default()).unwrap_or_default()
    }

    /// The conversation is deleted, and whoever writes next drops what was
    /// kept for it.
    fn delete(&self, whose: &str) {
        std::fs::remove_file(self.file(whose)).unwrap();
        std::fs::write(self.file("other"), "").unwrap();
        self.write_edits("other", "x", json!({"kind": "kanban"}));
    }

    fn asked(&mut self) -> bool {
        self.settle();
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    /// The folder of the project's records.
    #[cfg(unix)]
    fn shelf(&self) -> PathBuf {
        let root = std::fs::read_dir(self.data().join("artifacts")).unwrap();
        let mut root = root.flatten().map(|entry| entry.path());
        root.find(|path| path.is_dir()).unwrap()
    }

    fn move_second_card(&mut self) {
        self.click("genui-card-two");
        self.cx.simulate_keystrokes("alt-right");
        self.settle();
    }
}

/// The agent closed the board in its last word.
fn closed_board(t: &Test) {
    let closed = json!({"id": "plan", "version": 2, "kind": "kanban", "title": "Plan",
        "spec": spec("kanban"), "closed": true});
    conversation(&t.file("pagos"), &closed);
}

/// The conversation went on to a version 2 with one card more, moved by the
/// user; the record stayed at version 1.
fn behind(t: &Test) {
    let mut base = spec("kanban");
    let cards = base["cards"].as_array_mut().unwrap();
    cards.push(json!({"id": "new", "title": "New", "column": "todo"}));
    let last = cards.len() - 1;
    let mut working = base.clone();
    working["cards"][last]["column"] = json!("done");
    let shown = json!({"id": "plan", "version": 2, "kind": "kanban", "title": "Plan",
        "spec": base});
    conversation(&t.file("pagos"), &shown);
    t.write_edits(
        "pagos",
        "plan",
        json!({"kind": "kanban", "version": 2, "base": base, "working": working}),
    );
}

// ── 1: the agent closed it ──────────────────────────────────────────────────

#[gpui_kit::test]
fn changes_on_one_the_agent_closed_outlive_opening_its_conversation(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    closed_board(&t);
    t.open(&which, None);
    t.move_card();
    t.wait();
    t.close_surface();
    let session = t.conv("pagos");
    t.wait();
    t.close_conv(session);
    t.open(&which, None);
    assert!(t.drawn(SAVED) && t.drawn(SEND));
}

/// The same with its pane open all along.
#[gpui_kit::test]
fn a_pane_of_one_the_agent_closed_keeps_its_changes(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    closed_board(&t);
    t.open(&which, None);
    t.move_card();
    t.wait();
    t.click(GO);
    t.loaded();
    t.wait();
    assert!(t.drawn(SAVED) && t.drawn(SEND), "still there");
    t.close_surface();
    t.wait();
    t.open(&which, None);
    assert!(t.drawn(SEND));
}

/// The changes made in the conversation itself, which the library has.
fn conversations_changes_when_the_agent_closes_it(open: bool, cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    let mut working = spec("kanban");
    working["cards"][0]["column"] = json!("done");
    let entry = json!({"kind": "kanban", "version": 1, "base": spec("kanban"),
        "working": working});
    t.write_edits("pagos", "plan", entry);
    closed_board(&t);
    if open {
        t.open(&which, None);
        assert!(t.drawn(SEND));
    }
    let session = t.conv("pagos");
    t.wait();
    t.close_conv(session);
    if open {
        t.close_surface();
    }
    t.open(&which, None);
    assert!(t.drawn(SAVED) && t.drawn(SEND));
}

#[gpui_kit::test]
fn a_conversations_changes_stay_when_the_agent_closes_it(cx: &mut TestAppContext) {
    conversations_changes_when_the_agent_closes_it(false, cx);
}

#[gpui_kit::test]
fn they_stay_with_the_pane_open_too(cx: &mut TestAppContext) {
    conversations_changes_when_the_agent_closes_it(true, cx);
}

// ── 2: the conversation is deleted ──────────────────────────────────────────

#[gpui_kit::test]
fn changes_outlive_the_conversation(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.move_card();
    t.wait();
    t.close_surface();
    t.delete("pagos");
    t.open(&which, None);
    assert!(t.drawn(SAVED) && t.drawn(SEND));
}

#[gpui_kit::test]
fn changes_outlive_the_conversation_with_the_pane_open(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.move_card();
    t.wait();
    t.delete("pagos");
    t.restart();
    assert!(t.drawn(SAVED) && t.drawn(SEND));
}

/// Those the conversation had, seen in the library once it is deleted, are
/// the record's.
#[gpui_kit::test]
fn a_deleted_conversations_changes_go_to_the_record(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    let session = t.conv("pagos");
    t.move_card();
    t.wait();
    assert_eq!(t.edits(&which), (false, true));
    t.close_conv(session);
    std::fs::remove_file(t.file("pagos")).unwrap();
    t.open(&which, None);
    assert!(t.drawn(SEND));
    t.wait();
    assert!(t.edits(&which).0);
}

// ── 3: a diagram's ──────────────────────────────────────────────────────────

#[gpui_kit::test]
fn a_diagrams_changes_outlive_its_conversation(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.keep("arch", "diagram", "Arquitectura", "pagos");
    t.open(&which, None);
    t.click("genui-add");
    t.cx.simulate_keystrokes("enter");
    t.wait();
    t.click(GO);
    let session = t.loaded();
    assert!(!t.drawn(SAVED) && t.drawn("genui-send"));
    t.close_surface();
    t.wait();
    t.close_conv(session);
    t.wait();
    t.open(&which, None);
    assert!(t.drawn(SAVED) && t.drawn("genui-send"));
    // Undone in its conversation, they are undone.
    t.click(GO);
    let session = t.loaded();
    t.wait();
    t.click("genui-discard");
    t.wait();
    assert_eq!(t.edits(&which), (false, false));
    t.close_surface();
    t.close_conv(session);
    t.open(&which, None);
    assert!(t.drawn(SAVED) && !t.drawn("genui-send"));
}

// ── 4: while the conversation loads ─────────────────────────────────────────

#[gpui_kit::test]
fn a_change_made_while_it_loads_gets_there(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.move_card();
    t.wait();
    t.click(GO);
    let pane = t.surface();
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.focus_pane(pane, window, cx));
    t.move_second_card();
    t.wait();
    let agent = t.ws.read_with(&t.cx, |ws, _| {
        let mut panes = ws.panes.iter();
        let own = panes.find(|(id, pane)| **id != t.agent && pane.session.is_some());
        *own.unwrap().0
    });
    t.close(pane);
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.focus_pane(agent, window, cx));
    let session = t.loaded();
    assert_eq!(t.pending(&session, "plan"), 2);
    // And its own file has them both, so the record needs none.
    assert_eq!(t.edits(&which), (false, true));
    t.close_conv(session);
    let session = t.conv("pagos");
    assert_eq!(t.pending(&session, "plan"), 2);
}

// ── 5: a record behind its conversation ─────────────────────────────────────

/// Only looking at it changes nothing.
#[gpui_kit::test]
fn looking_at_an_old_record_touches_nothing(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    behind(&t);
    let before = t.raw_edits();
    t.open(&which, None);
    t.wait();
    t.close_surface();
    t.wait();
    assert_eq!((t.raw_edits(), t.edits(&which).0), (before, false));
    let session = t.conv("pagos");
    assert_eq!(t.pending(&session, "plan"), 1);
}

#[gpui_kit::test]
fn a_conversation_opened_over_an_old_record_keeps_its_changes(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    behind(&t);
    t.open(&which, None);
    t.click(GO);
    let session = t.loaded();
    assert_eq!(t.pending(&session, "plan"), 1);
}

/// Changed there too, both are.
fn a_change_on_an_old_record(close: bool, cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    behind(&t);
    t.open(&which, None);
    t.move_card();
    let session = if close {
        t.wait();
        t.close_surface();
        t.conv("pagos")
    } else {
        t.click(GO);
        t.loaded()
    };
    assert_eq!(t.pending(&session, "plan"), 2);
}

#[gpui_kit::test]
fn a_change_on_an_old_record_joins_the_conversations(cx: &mut TestAppContext) {
    a_change_on_an_old_record(true, cx);
}

#[gpui_kit::test]
fn it_joins_them_from_its_open_pane(cx: &mut TestAppContext) {
    a_change_on_an_old_record(false, cx);
}

// ── 6: a form ───────────────────────────────────────────────────────────────

/// "Ana" typed as `name` in the saved form, then its conversation, which has
/// `fields` by now: the notices, and what the live form has.
fn answers_on(fields: &[&str], cx: &mut TestAppContext) -> (usize, Option<Value>) {
    let field = |id: &&str| json!({"id": id, "label": id, "type": "text"});
    let fields: Vec<Value> = fields.iter().map(field).collect();
    let mut t = start(cx);
    let mut kept = artifact("ask", "form", "Preguntas", "pagos", 3600);
    (kept.folder, kept.session) = (t.folder(), Some(t.file("pagos")));
    kept.spec = json!({"fields": [field(&"name")]});
    t.keep_this(&kept);
    let shown = json!({"id": "ask", "version": 2, "kind": "form", "title": "Preguntas",
        "spec": {"fields": fields}});
    conversation(&t.file("pagos"), &shown);
    t.open(&kept.key(), None);
    t.click("genui-input-name");
    t.cx.simulate_input("Ana");
    t.click(GO);
    let session = t.loaded();
    let told = t.notes();
    let live = session.read_with(&t.cx, |view, _| view.surface_panel("ask"));
    let name = t.cx.update(|_, cx| live.read(cx).answer("name", cx));
    (told, name)
}

#[gpui_kit::test]
fn a_forms_answers_go_to_a_newer_form(cx: &mut TestAppContext) {
    let there = answers_on(&["name", "age"], cx);
    assert_eq!(there, (0, Some(json!("Ana"))));
}

#[gpui_kit::test]
fn an_answer_without_its_field_is_told(cx: &mut TestAppContext) {
    assert_eq!(answers_on(&["age"], cx), (1, None));
}

// ── 7: they can't be written ────────────────────────────────────────────────

#[cfg(unix)]
#[gpui_kit::test]
fn changes_that_cannot_be_written_are_told(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    std::fs::remove_file(t.file("pagos")).unwrap();
    let shelf = t.shelf();
    let allow =
        |mode| std::fs::set_permissions(&shelf, std::fs::Permissions::from_mode(mode)).unwrap();
    allow(0o555);
    t.move_card();
    t.wait();
    let told = t.notes();
    t.close_surface();
    let asked = t.asked();
    allow(0o755);
    assert_eq!((told, asked), (1, true));
    // Once it can, they are written with the next one, and nothing is asked.
    t.cx.update(|window, cx| window.close_all_dialogs(cx));
    t.wait();
    t.move_second_card();
    t.wait();
    assert!(t.edits(&which).0);
    t.close_surface();
    assert!(!t.asked());
    assert_eq!(t.panes(PaneKind::Surface), NONE);
}

/// Taken out of the library while it is open.
#[gpui_kit::test]
fn changes_on_one_that_was_taken_out_are_told(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    std::fs::remove_file(t.file("pagos")).unwrap();
    t.open(&which, None);
    store::remove(&t.data(), &which).unwrap();
    t.cx.update(|_, cx| store::changed(cx));
    t.move_card();
    t.wait();
    assert_eq!(t.notes(), 1);
    t.close_surface();
    assert!(t.asked());
}

/// The app quits right after a change: in the pane, and in one closed while
/// it was on its way.
#[gpui_kit::test]
fn quitting_keeps_what_was_just_changed(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.move_card();
    t.cx.quit();
    assert!(t.edits(&which).0);
}

/// A note to the agent isn't kept: closing asks.
#[gpui_kit::test]
fn a_note_that_was_not_sent_is_asked_about(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.move_card();
    t.click("genui-panel-note");
    t.cx.simulate_input("Not before Monday");
    t.close_surface();
    assert!(t.asked());
    // It goes to the live one.
    t.cx.update(|window, cx| window.close_all_dialogs(cx));
    t.click(GO);
    let session = t.loaded();
    let live = session.read_with(&t.cx, |view, _| view.surface_panel("plan"));
    let note = live.read_with(&t.cx, |panel, cx| panel.note_text(cx));
    assert_eq!(note.as_deref(), Some("Not before Monday"));
}

// ── 8: what was discarded or sent ───────────────────────────────────────────

/// Neither what was discarded nor what was sent in the conversation comes
/// back from what is still in the files, at once or `later`.
fn done_with_in_the_conversation(sent: bool, later: bool, cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.move_card();
    t.wait();
    t.click(GO);
    let session = t.loaded();
    t.close_surface();
    assert_eq!(t.pending(&session, "plan"), 1);
    let live = session.read_with(&t.cx, |view, _| view.surface_panel("plan"));
    live.update(&mut t.cx, |panel, cx| {
        if sent {
            panel.send(cx);
            let taken = Outcome {
                id: "plan".into(),
                version: 1,
                result: Ok(2),
            };
            panel.outcome(&taken, cx);
        } else {
            panel.discard(cx);
        }
    });
    if later {
        t.wait();
    }
    t.open(&which, None);
    assert_eq!(t.pending(&session, "plan"), 0);
    assert_eq!(t.edits(&which), (false, false));
}

#[gpui_kit::test]
fn what_was_discarded_does_not_come_back(cx: &mut TestAppContext) {
    done_with_in_the_conversation(false, false, cx);
}

#[gpui_kit::test]
fn what_was_discarded_does_not_come_back_later(cx: &mut TestAppContext) {
    done_with_in_the_conversation(false, true, cx);
}

#[gpui_kit::test]
fn what_was_sent_does_not_come_back(cx: &mut TestAppContext) {
    done_with_in_the_conversation(true, false, cx);
}

#[gpui_kit::test]
fn what_was_sent_does_not_come_back_later(cx: &mut TestAppContext) {
    done_with_in_the_conversation(true, true, cx);
}

/// The conversation's own, discarded in the library.
fn discarded_in_the_library(close: bool, cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    let session = t.conv("pagos");
    t.move_card();
    t.wait();
    t.close_conv(session);
    assert_eq!(t.edits(&which), (false, true));
    t.open(&which, None);
    t.click("genui-panel-discard");
    assert!(!t.drawn(SEND));
    let session = if close {
        t.wait();
        t.close_surface();
        t.conv("pagos")
    } else {
        t.click(GO);
        t.loaded()
    };
    assert_eq!(t.pending(&session, "plan"), 0);
    assert_eq!(t.edits(&which), (false, false));
}

#[gpui_kit::test]
fn what_was_discarded_in_the_library_is_in_the_conversation(cx: &mut TestAppContext) {
    discarded_in_the_library(true, cx);
}

#[gpui_kit::test]
fn it_is_from_its_open_pane_too(cx: &mut TestAppContext) {
    discarded_in_the_library(false, cx);
}

// ── What held ───────────────────────────────────────────────────────────────

/// A change that adds, on a newer version: once, not twice.
#[gpui_kit::test]
fn an_added_card_is_added_once(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    let base = spec("kanban");
    let mut working = base.clone();
    let cards = working["cards"].as_array_mut().unwrap();
    cards.push(json!({"id": "mine", "title": "Mine", "column": "todo"}));
    let mut newer = base.clone();
    newer["cards"][0]["title"] = json!("Renamed by the agent");
    let shown = json!({"id": "plan", "version": 2, "kind": "kanban", "title": "Plan",
        "spec": newer});
    conversation(&t.file("pagos"), &shown);
    let entry = json!({"kind": "kanban", "version": 1, "base": base, "working": working});
    t.write_edits("pagos", "plan", entry);
    t.open(&which, None);
    t.move_card();
    t.wait();
    t.click(GO);
    let session = t.loaded();
    assert_eq!(t.pending(&session, "plan"), 2);
    let live = session.read_with(&t.cx, |view, _| view.surface_panel("plan"));
    let kept = live.read_with(&t.cx, |panel, _| panel.kept());
    let kept = kept.expect("changes");
    let cards = kept["working"]["cards"].as_array().unwrap();
    assert_eq!(cards.len(), base["cards"].as_array().unwrap().len() + 1);
    assert_eq!(t.notes(), 0);
}

/// Another takes its place right after a change.
#[gpui_kit::test]
fn one_that_gives_its_place_keeps_its_changes(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.keep("other", "checklist", "Pasos", "otra");
    t.library();
    t.click("artifacts-row-plan");
    t.click(CARD);
    t.cx.simulate_keystrokes("alt-right");
    click(&mut t.cx, "artifacts-row-other");
    let pane = t.surface();
    assert_eq!(t.title(pane), "Pasos");
    t.open(&which, None);
    assert!(t.drawn(SAVED) && t.drawn(SEND));
}

/// Opened in a pane and in a window, with a change in it: one editor.
#[gpui_kit::test]
fn there_are_never_two_editors(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.move_card();
    t.open(&which, Some(Where::Window));
    t.open(&which, Some(Where::Window));
    t.open(&which, None);
    assert_eq!((t.panes(PaneKind::Surface), t.windows()), (vec![], 2));
    let mut own = t.own_window();
    assert!(own.debug_bounds(SEND).is_some(), "with its change");
    t.open(&which, Some(Where::Pane));
    assert_eq!((t.panes(PaneKind::Surface).len(), t.windows()), (1, 1));
    assert!(t.drawn(SEND));
}

/// The conversation's own file is never written by any of it.
#[gpui_kit::test]
fn the_conversations_file_is_never_written(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    let before = std::fs::read(t.file("pagos")).unwrap();
    t.open(&which, None);
    t.move_card();
    t.wait();
    t.click(GO);
    let session = t.loaded();
    t.wait();
    t.close_conv(session);
    t.wait();
    store::remove(&t.data(), &which).unwrap();
    t.cx.update(|_, cx| store::changed(cx));
    t.wait();
    assert_eq!(std::fs::read(t.file("pagos")).unwrap(), before);
}

// ── 12: the interface waits for nobody ──────────────────────────────────────

/// Another copy of the app holds the library while one is changed and closed.
#[gpui_kit::test]
fn a_change_does_not_wait_for_another_app(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    std::fs::remove_file(t.file("pagos")).unwrap();
    t.open(&which, None);
    t.move_card();
    let pane = t.surface();
    let lock = t.data().join("artifacts/lock");
    let lock = std::fs::File::options().write(true).open(lock).unwrap();
    lock.lock().unwrap();
    t.click(CARD);
    t.cx.simulate_keystrokes("alt-right");
    let before = std::time::Instant::now();
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_pane(pane, window, cx));
    let took = before.elapsed();
    drop(lock);
    assert!(
        took.as_millis() < 1000,
        "{took:?} on the interface's thread"
    );
    // Opened again before it is written, it has it.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_artifact(&which, None, None, window, cx)
    });
    assert!(t.drawn(SAVED) && t.drawn(SEND));
    t.wait();
    assert!(t.edits(&which).0);
}
