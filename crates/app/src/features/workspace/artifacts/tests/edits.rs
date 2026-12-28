//! The changes that weren't sent are the conversation's: the library shows them
//! as they are there, and closing whatever closes loses none.

use gentle_core::genui::Outcome;

use super::*;
use crate::features::genui::probe;

impl Test {
    /// What the record of `which` has: the column of its first card, and
    /// whether it says that something wasn't sent.
    fn kept(&self, which: &Key) -> (String, Option<Unsent>) {
        let column = &self.card(which, "one")["column"];
        let unsent = self.record(which).unsent;
        (column.as_str().unwrap().into(), unsent)
    }

    /// The board changed in its conversation, whose tab is open.
    fn changed(&mut self) -> (Key, Entity<SessionView>) {
        let which = self.board();
        let session = self.conv("pagos");
        self.move_card();
        (which, session)
    }

    /// The conversation `whose` keeps `entry` for the surface `id`.
    fn write_edits(&self, whose: &str, id: &str, entry: Value) {
        let file = self.file(whose).to_string_lossy().into_owned();
        let kept = json!({"sessions": {file: {id: entry}}});
        std::fs::write(self.data().join("genui-edits.json"), kept.to_string()).unwrap();
    }
}

fn moved() -> (String, Option<Unsent>) {
    ("doing".into(), Some(Unsent::Here))
}

fn as_it_was() -> (String, Option<Unsent>) {
    ("todo".into(), None)
}

/// The tab closes, or the app quits, right after a change: the conversation
/// has it, and so has the record.
#[gpui_kit::test]
fn a_change_just_made_outlives_its_tab(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (which, session) = t.changed();
    assert_eq!(t.kept(&which), as_it_was(), "not written yet");
    t.close_conv(session);
    assert_eq!((t.kept(&which), t.keeps(&which)), (moved(), true));
    let session = t.conv("pagos");
    assert_eq!(t.pending(&session, "plan"), 1);
}

#[gpui_kit::test]
fn a_change_just_made_outlives_quitting(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (which, _session) = t.changed();
    t.cx.quit();
    assert_eq!((t.kept(&which), t.keeps(&which)), (moved(), true));
}

/// What was discarded or sent isn't in the library either, at once.
fn done_with(sent: bool, cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (which, session) = t.changed();
    t.wait();
    assert_eq!(t.kept(&which), moved());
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
    drop(live);
    if sent {
        let mut spec = spec("kanban");
        spec["cards"][0]["column"] = json!("doing");
        let taken =
            json!({"id": "plan", "version": 2, "kind": "kanban", "title": "Plan", "spec": spec});
        session.update_in(&mut t.cx, |view, window, cx| {
            view.show_surface(taken, window, cx)
        });
    }
    t.close_conv(session);
    let column = if sent { "doing" } else { "todo" };
    assert_eq!(t.kept(&which), (column.into(), None));
    assert!(!t.keeps(&which));
    t.open(&which, None);
    assert!(!t.said().contains("no has enviado"));
}

#[gpui_kit::test]
fn what_was_discarded_is_not_in_it(cx: &mut TestAppContext) {
    done_with(false, cx);
}

#[gpui_kit::test]
fn what_was_sent_is_the_agents_in_it(cx: &mut TestAppContext) {
    done_with(true, cx);
}

/// A Send that the agent didn't take, and then it closes the board: the
/// record has the changes still.
#[gpui_kit::test]
fn what_could_not_be_sent_stays_when_the_agent_closes_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (which, session) = t.changed();
    let live = session.read_with(&t.cx, |view, _| view.surface_of("plan"));
    let live = live.expect("the live one");
    t.cx.update(|_, cx| probe::send(&live, Some(Err("busy".into())), cx));
    drop(live);
    let closed = json!({"id": "plan", "version": 2, "kind": "kanban", "title": "Plan",
        "spec": spec("kanban"), "closed": true});
    session.update_in(&mut t.cx, |view, window, cx| {
        view.show_surface(closed, window, cx)
    });
    t.close_conv(session);
    assert_eq!(t.kept(&which), moved());
    // Nor does reading the conversation again, which has it no more, take
    // them away; a version from before that it closed it is caught up with.
    let shown = |version: u64, title: &str| {
        let mut spec = spec("kanban");
        spec["cards"][1]["title"] = json!(title);
        json!({"id": "plan", "version": version, "kind": "kanban", "title": "Plan",
            "spec": spec})
    };
    let mut closed = shown(2, "Two");
    closed["closed"] = json!(true);
    conversation_of(&t.file("pagos"), &[shown(1, "Two"), closed.clone()]);
    let session = t.conv("pagos");
    t.wait();
    assert_eq!(t.kept(&which), moved());
    t.close_conv(session);
    closed["version"] = json!(3);
    conversation_of(&t.file("pagos"), &[shown(2, "By the agent"), closed]);
    t.conv("pagos");
    t.wait();
    assert_eq!(t.card(&which, "two")["title"], "By the agent");
    t.open(&which, None);
    assert!(t.drawn(SAVED) && t.drawn(CARD));
}

/// Discarded, and then the agent closes the board at once: they don't come
/// back in the library.
#[gpui_kit::test]
fn what_was_discarded_is_gone_when_the_agent_closes_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (which, session) = t.changed();
    t.wait();
    assert_eq!(t.kept(&which), moved());
    let live = session.read_with(&t.cx, |view, _| view.surface_panel("plan"));
    live.update(&mut t.cx, |panel, cx| panel.discard(cx));
    let closed = json!({"id": "plan", "version": 2, "kind": "kanban", "title": "Plan",
        "spec": spec("kanban"), "closed": true});
    session.update_in(&mut t.cx, |view, window, cx| {
        view.show_surface(closed, window, cx)
    });
    t.wait();
    assert_eq!(t.kept(&which), as_it_was());
}

/// The agent shows it again after closing it, and the tab closes with older
/// pages on screen before anybody looked for its record.
#[gpui_kit::test]
fn one_shown_again_is_followed_from_older_pages(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    let version = |version: u64, closed: bool| {
        json!({"id": "plan", "version": version, "kind": "kanban", "title": "Plan",
            "spec": spec("kanban"), "closed": closed})
    };
    let shown = [version(1, false), version(2, true)];
    conversation_of(&t.file("pagos"), &shown);
    let session = t.conv("pagos");
    t.wait();
    let agent = t.pane_of(&session);
    session.update_in(&mut t.cx, |view, window, cx| {
        view.show_surface(version(3, false), window, cx)
    });
    session.update(&mut t.cx, |view, cx| {
        let other = json!({"id": "x", "version": 1, "kind": "checklist", "title": "X",
            "spec": {"items": ["x"]}});
        view.read_older(Some(other), cx)
    });
    drop(session);
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_pane(agent, window, cx));
    t.wait();
    assert_eq!(t.record(&which).version, 3);
}

/// The conversation is deleted and another one's changes are written: what
/// it kept goes, and the record is as it was.
#[gpui_kit::test]
fn a_deleted_conversations_record_keeps_its_changes(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (which, session) = t.changed();
    t.close_conv(session);
    let record = t.record(&which);
    std::fs::remove_file(t.file("pagos")).unwrap();
    t.keep("plan", "kanban", "Otro", "otra");
    let other = t.conv("otra");
    t.move_card();
    t.close_conv(other);
    assert!(!t.keeps(&which));
    assert_eq!(t.record(&which), record);
    t.open(&which, None);
    assert!(t.said().contains("con cambios que no has enviado"));
}

/// The library was behind its conversation, which another copy of the app
/// went on with: looking at it changes nothing there, and opening the
/// conversation brings the record up to date.
#[gpui_kit::test]
fn an_old_record_catches_up_with_its_conversation(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    let mut base = spec("kanban");
    let cards = base["cards"].as_array_mut().unwrap();
    cards.push(json!({"id": "new", "title": "New", "column": "todo"}));
    let mut working = base.clone();
    working["cards"][3]["column"] = json!("done");
    let shown =
        json!({"id": "plan", "version": 2, "kind": "kanban", "title": "Plan", "spec": base});
    conversation(&t.file("pagos"), &shown);
    let entry = json!({"kind": "kanban", "version": 2, "base": base, "working": working});
    t.write_edits("pagos", "plan", entry);
    let own = std::fs::read(t.data().join("genui-edits.json")).unwrap();
    t.open(&which, None);
    t.wait();
    let pane = t.surface();
    t.close(pane);
    t.wait();
    let now = std::fs::read(t.data().join("genui-edits.json")).unwrap();
    assert_eq!((now, t.record(&which).version), (own, 1));
    let session = t.conv("pagos");
    assert_eq!(t.pending(&session, "plan"), 1);
    t.wait();
    let record = t.record(&which);
    assert_eq!((record.version, record.unsent), (2, Some(Unsent::Here)));
    assert_eq!(t.card(&which, "new")["column"], "done");
}

/// Changed in a pane, whose tab closes over a newer version of the agent's:
/// the pane shows what the conversation will.
#[gpui_kit::test]
fn the_pane_shows_what_the_conversation_will(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (which, session) = t.changed();
    t.open(&which, None);
    let mut next = spec("kanban");
    next["cards"][1]["title"] = json!("Two, by the agent");
    let next = json!({"id": "plan", "version": 2, "kind": "kanban", "title": "Plan", "spec": next});
    conversation(&t.file("pagos"), &next);
    session.update_in(&mut t.cx, |view, window, cx| {
        view.show_surface(next, window, cx)
    });
    t.close_conv(session);
    assert!(t.drawn(SAVED));
    let view = t.view();
    let drawn = view.read_with(&t.cx, |view, _| probe::of_pane(view).unwrap().0);
    let shows = t.cx.update(|_, cx| probe::state(&drawn, cx)).unwrap();
    assert_eq!(t.card(&which, "two")["title"], "Two, by the agent");
    assert_eq!(t.card(&which, "one")["column"], "doing");
    assert_eq!(shows.working, t.record(&which).spec);
    drop((view, drawn));
    let session = t.conv("pagos");
    let live = session.read_with(&t.cx, |view, _| view.surface_of("plan"));
    let live = t.cx.update(|_, cx| probe::state(&live.unwrap(), cx));
    assert_eq!(live.unwrap().working, shows.working);
}

/// Opened in a pane and in a window, it is one.
#[gpui_kit::test]
fn there_are_never_two(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    t.open(&which, Some(Where::Window));
    t.open(&which, Some(Where::Window));
    t.open(&which, None);
    assert_eq!((t.panes(PaneKind::Surface), t.windows()), (vec![], 2));
    t.open(&which, Some(Where::Pane));
    assert_eq!((t.panes(PaneKind::Surface).len(), t.windows()), (1, 1));
}

/// Asked for while its pane is being read, for its tab was closed just now.
#[gpui_kit::test]
fn there_are_never_two_while_it_is_read(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    let session = t.conv("pagos");
    t.open(&which, None);
    let agent = t.pane_of(&session);
    drop(session);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.close_pane(agent, window, cx);
        ws.open_artifact(&which, None, None, window, cx);
    });
    t.surface();
    assert!(t.drawn(SAVED));
}

/// Taken out with its pane open, and then its conversation goes on: it stays
/// out, and the conversation has its changes.
#[gpui_kit::test]
fn one_taken_out_stays_out(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (which, session) = t.changed();
    t.close_conv(session);
    t.open(&which, None);
    let before = std::fs::read(t.file("pagos")).unwrap();
    store::remove(&t.data(), &which).unwrap();
    t.cx.update(|_, cx| store::changed(cx));
    t.wait();
    assert!(t.drawn(CARD), "it can still be looked at");
    t.click(GO);
    let session = t.loaded();
    assert_eq!(t.pending(&session, "plan"), 1);
    t.click("genui-card-two");
    t.cx.simulate_keystrokes("alt-right");
    t.wait();
    t.close_conv(session);
    t.wait();
    assert_eq!(store::get(&t.data(), &which), None);
    assert_eq!(std::fs::read(t.file("pagos")).unwrap(), before);
}
