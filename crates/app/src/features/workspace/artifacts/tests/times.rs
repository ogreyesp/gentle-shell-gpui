//! The interface waits for nobody: how long its thread is held by a board of
//! 300 cards, with another copy of the app stopped halfway in the library.

use std::time::Instant;

use super::*;
use crate::features::genui::probe::{self, Act};

/// Another copy of the app holds the library until this is dropped.
fn held(t: &Test) -> std::fs::File {
    let lock = t.data().join("artifacts/lock");
    let lock = std::fs::File::options().write(true).open(lock).unwrap();
    lock.lock().unwrap();
    lock
}

fn cards(n: usize) -> Value {
    let card = |at: usize| {
        json!({"id": format!("c{at}"), "title": format!("The card number {at}"),
            "column": (["todo", "doing", "done"][at % 3]), "tags": ["a", "b"],
            "description": "What has to be done, and why, in as many words as it takes. ".repeat(3)})
    };
    let cards: Vec<_> = (0..n).map(card).collect();
    json!({"columns": ["Todo", "Doing", "Done"], "cards": cards})
}

/// The conversation of a board of 300 cards that is in the library.
fn large(t: &mut Test) -> (Key, Entity<SessionView>) {
    let mut kept = artifact("plan", "kanban", "Plan", "pagos", 3600);
    (kept.folder, kept.session) = (t.folder(), Some(t.file("pagos")));
    kept.spec = cards(300);
    t.keep_this(&kept);
    let shown = json!({"id": "plan", "version": 1, "kind": "kanban", "title": "Plan",
        "spec": kept.spec});
    conversation(&t.file("pagos"), &shown);
    let session = t.conv("pagos");
    t.wait();
    (kept.key(), session)
}

fn change(t: &mut Test, session: &Entity<SessionView>, card: &str) {
    let live = session.read_with(&t.cx, |view, _| view.surface_of("plan"));
    let act = Act::Put(card.into(), "done".into());
    assert!(
        t.cx.update(|_, cx| probe::act(&live.expect("the live one"), &act, cx)),
        "{card}"
    );
}

/// What the interface does by itself: less than a wait for the library.
const HELD: Duration = Duration::from_millis(1000);

#[gpui_kit::test]
fn a_change_and_closing_the_tab_hold_nothing(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (which, session) = large(&mut t);
    t.open(&which, None);
    let agent = t.pane_of(&session);
    let held = held(&t);
    let from = Instant::now();
    change(&mut t, &session, "c0");
    let changing = from.elapsed();
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(agent, window, cx)
    });
    drop(session);
    let from = Instant::now();
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_pane(agent, window, cx));
    let closing = from.elapsed();
    drop(held);
    println!("TIME a change {changing:?}, closing its tab {closing:?}");
    assert!(
        changing < HELD && closing < HELD,
        "{changing:?} {closing:?}"
    );
    t.wait();
    assert_eq!(t.card(&which, "c0")["column"], "done");
    assert!(t.drawn(SAVED));
}

/// Quitting waits for all of them together.
#[gpui_kit::test]
fn quitting_waits_for_nobody_for_long(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let names = ["a", "b", "c"];
    let mut open = Vec::new();
    for whose in names {
        let which = t.keep("plan", "kanban", whose, whose);
        let session = t.conv(whose);
        t.wait();
        change(&mut t, &session, "one");
        open.push((which, session));
    }
    let held = held(&t);
    let from = Instant::now();
    t.cx.quit();
    let took = from.elapsed();
    drop(held);
    println!("TIME quitting took {took:?}");
    assert!(took < Duration::from_millis(2800), "{took:?}");
    for (which, _) in open {
        assert_eq!(t.record(&which).unsent, Some(Unsent::Here));
    }
}
