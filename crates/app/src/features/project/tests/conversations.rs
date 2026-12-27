//! "This conversation": which one, what it takes, and what it says without
//! one.

use super::super::view::adjusted;
use super::*;

fn conversation(id: usize, context: Option<(usize, usize)>) -> Conversation {
    Conversation {
        id,
        title: format!("Charla {id}").into(),
        file: Some(format!("/s/{id}.jsonl").into()),
        context,
    }
}

impl Screen {
    fn open(&mut self, open: Vec<Conversation>) {
        self.view
            .update(&mut self.cx, |view, cx| view.set_conversations(open, cx));
        self.settle();
    }

    /// Turn to "This conversation" with the keyboard's way of it.
    fn turn(&mut self) {
        let at = self.cx.debug_bounds("project-header").unwrap();
        let subject = self.nodes("project-subject");
        assert!(!subject.is_empty() && at.size.width > px(0.));
        self.view.update_in(&mut self.cx, |_, window, cx| {
            window.focus_next(cx);
        });
        self.cx.simulate_keystrokes("right");
        self.settle();
    }
}

#[gpui_kit::test]
fn it_shows_the_conversation_last_used_and_the_one_chosen(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.turn();
    assert_eq!(*s.asked.lock().unwrap(), [ProjectEvent::Conversations]);
    assert_eq!(
        s.says("project-context"),
        "No hay ninguna conversación de este proyecto abierta."
    );
    s.open(vec![conversation(7, Some((710_000, 1_000_000)))]);
    assert_eq!(
        s.says("project-context"),
        "710 k tokens de 1 M · 71 % del contexto ocupado"
    );
    assert!(
        s.says("project-bar")
            .contains("La conversación 660,4 k, Herramientas 23,7 k")
    );
    assert!(s.shows("project-conversation-only") && !s.shows("project-conversation"));

    // Two: the last one used, until one is chosen.
    let two = |first, second| {
        vec![
            conversation(first, Some((first * 10_000, 200_000))),
            conversation(second, Some((second * 10_000, 200_000))),
        ]
    };
    s.open(two(8, 7));
    assert!(s.says("project-context").starts_with("80 k"));
    assert_eq!(s.says("project-conversation"), "Charla 8");
    s.click("project-conversation");
    s.cx.simulate_keystrokes("down down enter");
    s.settle();
    assert!(s.says("project-context").starts_with("70 k"));
    s.open(two(8, 7));
    assert!(s.says("project-context").starts_with("70 k"), "it stays");
    s.open(vec![conversation(8, Some((80_000, 200_000)))]);
    assert!(
        s.says("project-context").starts_with("80 k"),
        "it was closed"
    );
}

#[gpui_kit::test]
fn its_parts_are_read_when_it_changes(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.turn();
    let of = |used| vec![conversation(1, Some((used, 200_000)))];
    s.open(of(60_000));
    s.open(of(60_000));
    s.open(of(65_000));
    let read = |used| ("/s/1.jsonl".to_string(), used, 200_000);
    assert_eq!(
        *s.fake.contexts.lock().unwrap(),
        [read(60_000), read(65_000)]
    );
    // One whose agent hasn't said isn't read.
    s.open(vec![conversation(2, None)]);
    assert_eq!(s.fake.contexts.lock().unwrap().len(), 2);
    assert_eq!(
        s.says("project-context"),
        "Esta conversación todavía no ha dicho cuánto contexto ocupa."
    );
}

#[test]
fn a_conversation_follows_the_switches() {
    let read = inventory();
    let off = Change {
        id: "confluence".into(),
        on: false,
    };
    let context = Usage {
        used: 100_000,
        window: 200_000,
        parts: vec![
            part(PartKind::Conversation, 50_400),
            part(PartKind::Tools, 23_700),
        ],
    };
    let after = adjusted(&context, &read, &changed(&read, &[off]));
    assert_eq!((after.used, after.window), (95_400, 200_000));
    assert_eq!(
        after.parts,
        [
            part(PartKind::Conversation, 50_400),
            part(PartKind::Tools, 19_100)
        ]
    );
}
