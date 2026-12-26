//! A Mermaid block of an answer, taken to a pane or a window of its own as
//! any surface is, while its picture stays in the answer.

use super::*;
use crate::features::files::DiagramRendererState as Renderer;

const FLOW: &str = "flowchart LR\n  a --> b\n";
const SEQUENCE: &str = "sequenceDiagram\n  title: Sign in\n  A->>B: hi\n";
const PICTURE: &str = "mermaid-picture";

/// An answer with `diagrams`, each in its block.
fn answer(diagrams: &[&str]) -> String {
    let block = |source: &&str| format!("Look:\n\n```mermaid\n{source}```\n\n");
    diagrams.iter().map(block).collect()
}

/// The tool of the diagram `nth` of an answer that takes it `to` a place.
fn tool(nth: usize, to: &str) -> &'static str {
    Box::leak(format!("answer-diagram-{nth}-{to}").into_boxed_str())
}

/// The row of the diagram `nth`.
fn row(nth: usize) -> &'static str {
    Box::leak(format!("answer-diagram-{nth}").into_boxed_str())
}

fn drawing(cx: &mut TestAppContext, diagrams: &[&str]) -> Test {
    let mut t = start(cx);
    t.cx.update(|_, cx| Renderer::use_for_test(cx));
    t.session
        .update(&mut t.cx, |view, cx| view.answer(&answer(diagrams), cx));
    t.settle();
    t
}

impl Test {
    fn title(&mut self, pane: PaneId) -> String {
        self.settle();
        self.ws
            .read_with(&self.cx, |ws, _| ws.pane_title(pane).to_string())
    }
}

/// Each drawn diagram has its own tools, which take that one to a pane and
/// to a window; every way back leaves the answer as it was.
#[gpui::test]
fn a_diagram_of_an_answer_goes_to_a_pane_and_a_window(cx: &mut TestAppContext) {
    let mut t = drawing(cx, &[FLOW, SEQUENCE]);
    let answered = t.cx.debug_bounds("answer-0-0").expect("the answer");
    for (nth, title) in [(0, "Flowchart"), (1, "Sequence · Sign in")] {
        t.click(tool(nth, "pane"));
        let pane = t.pane();
        assert_eq!(t.leaves(), [t.agent, pane]);
        assert_eq!(t.focused(), Some(pane));
        assert_eq!(t.title(pane), title);
        assert!(!t.drawn("genui-live") && !t.drawn("genui-pin"));
        let here = t.cx.debug_bounds(HERE).expect("where it went");
        let own = t.cx.debug_bounds(row(nth)).expect("its row");
        assert!(own.contains(&here.center()), "{nth}: in its own row");
        assert!(t.cx.debug_bounds(PICTURE).unwrap().left() > here.right());
        assert!(t.drawn(tool(1 - nth, "pane")) && !t.drawn(tool(nth, "pane")));
        // On to a window, and from it to a pane.
        t.click(WINDOW);
        assert_eq!((t.windows(), t.panes()), (2, 1));
        assert!(t.drawn(HERE) && !t.drawn(PICTURE));
        let mut own = t.own_window();
        assert!(own.debug_bounds(PICTURE).is_some());
        let at = own.debug_bounds(PANE).expect("the tool").center();
        own.simulate_click(at, Modifiers::none());
        assert_eq!((t.windows(), t.panes()), (1, 2));
        t.click(BACK);
        assert_eq!((t.leaves(), t.panes()), (vec![t.agent], 1));
        assert!(!t.drawn(HERE) && !t.drawn(PICTURE));
        // Straight to a window; closing that, or a pane, is a way back too.
        t.click(tool(nth, "window"));
        assert_eq!(t.windows(), 2);
        let mut own = t.own_window();
        own.update(|window, _| window.remove_window());
        assert_eq!((t.windows(), t.drawn(HERE)), (1, false));
        t.click(tool(nth, "pane"));
        let pane = t.pane();
        t.close(pane);
        assert!(!t.drawn(HERE) && t.drawn(tool(nth, "pane")));
        assert_eq!(t.focused(), Some(t.agent));
    }
    assert_eq!(t.cx.debug_bounds("answer-0-0"), Some(answered));
}

/// Without a diagram that is drawn, an answer has nothing more than before:
/// one that is still source, one refused, one in another language.
#[gpui::test]
fn only_drawn_diagrams_have_tools(cx: &mut TestAppContext) {
    let mut t = drawing(cx, &["broken\n"]);
    assert!(t.drawn("answer-0-0") && !t.drawn(row(0)));
    t.session.update(&mut t.cx, |view, cx| {
        view.answer("```rust\nfn main() {}\n```\n", cx);
        view.answer(&answer(&["broken\n", FLOW]), cx);
    });
    t.settle();
    assert!(!t.drawn(row(0)) && t.drawn(row(1)));
}

const SOURCE: &str = "mermaid-source";
const INSTALL: &str = "mermaid-install";
const REFUSED: &str = "mermaid-refused";

impl Test {
    /// The conversation is loaded, with one answer.
    fn loads(&mut self, diagrams: &[&str]) {
        self.session.update(&mut self.cx, |view, cx| {
            view.load_answer(&answer(diagrams), cx)
        });
        self.settle();
    }

    fn turn_to(&mut self, file: Option<&Path>) {
        let file = file.map(Path::to_path_buf);
        self.session
            .update(&mut self.cx, |view, cx| view.turn_to(file, cx));
        self.settle();
    }

    /// The diagram is drawn in the pane, and its row says so.
    fn assert_diagram_in_pane(&mut self, pane: PaneId, nth: usize) {
        assert!(self.drawn(PICTURE) && !self.drawn(NOTE), "in the pane");
        let here = self.cx.debug_bounds(HERE).expect("where it is").center();
        assert!(self.cx.debug_bounds(row(nth)).unwrap().contains(&here));
        assert_eq!(self.pane(), pane);
    }
}

/// Its tab closed or on another conversation, the pane waits for it; it is
/// back with its answer, also from an older page, and says so while the
/// answer isn't in the loaded part.
#[gpui::test]
fn its_pane_waits_for_its_answer(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let (saved, other) = (file(&dir, "a.jsonl"), file(&dir, "b.jsonl"));
    let mut t = drawing(cx, &[SEQUENCE, FLOW]);
    t.session
        .update(&mut t.cx, |view, cx| view.saved_in(Some(saved.clone()), cx));
    t.click(tool(1, "pane"));
    let pane = t.pane();
    // Another conversation with the same diagram isn't it.
    t.turn_to(Some(&other));
    t.loads(&[FLOW]);
    assert!(t.drawn(NOTE) && !t.drawn(HERE) && t.drawn(tool(0, "pane")));
    // Its own, without the answer: only in an older page.
    t.turn_to(Some(&saved));
    t.loads(&[SEQUENCE]);
    assert!(t.drawn(NOTE) && !t.drawn(PICTURE));
    let missing = t.cx.debug_bounds(OPEN).unwrap().size;
    let page = json!({"id": "else", "version": 1, "kind": "checklist", "title": "Old",
        "inserted": true, "spec": {"items": ["First"]}});
    t.session
        .update(&mut t.cx, |view, cx| view.read_older(Some(page), cx));
    assert!(t.drawn(NOTE));
    t.loads(&[SEQUENCE, FLOW]);
    t.assert_diagram_in_pane(pane, 1);
    // And it stays, whatever is loaded.
    t.session
        .update(&mut t.cx, |view, cx| view.read_older(None, cx));
    assert!(t.drawn(PICTURE) && !t.drawn(NOTE));

    // Its tab closed, the button opens the conversation again.
    t.session = t.agent_now();
    t.close(t.agent);
    assert!(t.drawn(NOTE) && !t.drawn(PICTURE));
    assert_eq!(t.title(pane), "Flowchart");
    assert_ne!(t.cx.debug_bounds(OPEN).unwrap().size, missing);
    t.click(OPEN);
    t.session = t.agent_now();
    assert!(t.drawn(NOTE), "nothing loaded yet");
    t.loads(&[SEQUENCE, FLOW]);
    t.assert_diagram_in_pane(pane, 1);
}

/// Closed, its pane is brought back as the others; a window of its own goes
/// with the conversation.
#[gpui::test]
fn its_pane_is_reopened_and_its_window_goes_with_its_tab(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = drawing(cx, &[FLOW]);
    t.session
        .update(&mut t.cx, |view, cx| view.saved_in(Some(saved.clone()), cx));
    t.click(tool(0, "pane"));
    let pane = t.pane();
    t.close(pane);
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reopen_closed(window, cx));
    let pane = t.pane();
    t.assert_diagram_in_pane(pane, 0);
    t.click(WINDOW);
    assert_eq!((t.windows(), t.panes()), (2, 1));
    t.turn_to(None);
    assert_eq!(t.windows(), 1);
    t.loads(&[FLOW]);
    t.click(tool(0, "window"));
    assert_eq!(t.windows(), 2);
    // Not the last tab there, which asks about the workspace.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_agent_tab(ws.root(), window, cx)
    });
    t.session = t.agent_now();
    t.close(t.agent);
    assert_eq!(t.windows(), 1);
}

/// The agent writes another diagram, in place of the open one or after it:
/// the open one stays as it was.
#[gpui::test]
fn an_open_diagram_stays_as_it_was(cx: &mut TestAppContext) {
    let mut t = drawing(cx, &[FLOW]);
    t.click(tool(0, "pane"));
    let pane = t.pane();
    t.session.update(&mut t.cx, |view, cx| {
        view.answer(&answer(&["flowchart LR\n  a --> c\n"]), cx)
    });
    assert!(t.drawn(PICTURE) && t.drawn(HERE), "one more answer");
    t.loads(&["flowchart LR\n  a --> d\n"]);
    assert!(t.drawn(PICTURE) && t.drawn(tool(0, "pane")) && !t.drawn(HERE));
    assert_eq!((t.pane(), t.title(pane)), (pane, "Flowchart".into()));
    let panel = t.ws.read_with(&t.cx, |ws, cx| {
        ws.surface_pane(pane).unwrap().read(cx).id().to_string()
    });
    let panel = t
        .session
        .read_with(&t.cx, |view, _| view.surface_panel(&panel));
    assert_eq!(
        panel.read_with(&t.cx, |view, _| view.mermaid_source()),
        FLOW
    );
    t.click(BACK);
    assert_eq!((t.panes(), t.drawn(PICTURE)), (1, false));
}

/// Nothing draws it, or it can't be drawn: the pane says what the answer
/// says, over its source, and draws it once the renderer is there.
#[gpui::test]
fn what_is_not_drawn_says_why(cx: &mut TestAppContext) {
    use crate::features::files::DiagramRenderer::{Failed, Missing};
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = drawing(cx, &[FLOW]);
    t.session
        .update(&mut t.cx, |view, cx| view.saved_in(Some(saved.clone()), cx));
    t.click(tool(0, "pane"));
    t.close(t.agent);
    t.click(OPEN);
    t.session = t.agent_now();
    for renderer in [Missing, Failed("no network".into())] {
        t.cx.update(|_, cx| Renderer::set_for_test(renderer, cx));
        t.turn_to(Some(&saved));
        t.loads(&[FLOW]);
        assert!(t.drawn(SOURCE) && t.drawn(INSTALL));
        assert!(!t.drawn(PICTURE) && !t.drawn(REFUSED) && !t.drawn("genui-canvas"));
    }
    t.cx.update(|_, cx| Renderer::use_for_test(cx));
    assert!(t.drawn(PICTURE) && !t.drawn(SOURCE) && !t.drawn(INSTALL));
}

/// A saved conversation whose answer is `text`.
fn answered(file: &Path, text: &str) {
    let lines = [
        json!({"type": "session", "version": 3, "id": "a", "cwd": "/w",
            "timestamp": "2026-01-01T00:00:00.000Z"}),
        json!({"type": "message", "id": "0", "parentId": null,
            "message": {"role": "user", "content": "draw it"}}),
        json!({"type": "message", "id": "1", "parentId": "0", "message": {
            "role": "assistant", "stopReason": "stop",
            "content": [{"type": "text", "text": text}]}}),
    ];
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(file, text).unwrap();
}

/// After a restart the pane waits for its answer, and is the same diagram
/// again: the second of two equal ones, here.
#[gpui::test]
fn its_pane_is_back_after_a_restart(cx: &mut TestAppContext) {
    if isolated(
        "features::workspace::surface_pane::tests::mermaid::its_pane_is_back_after_a_restart",
    ) {
        return;
    }
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    answered(&saved, &answer(&[FLOW, SEQUENCE, FLOW]));
    let mut t = drawing(cx, &[FLOW, SEQUENCE, FLOW]);
    t.session
        .update(&mut t.cx, |view, cx| view.saved_in(Some(saved.clone()), cx));
    t.click(tool(2, "pane"));
    t.restart(|saved| {
        assert!(saved.contains("\"surface\": \"app:mermaid:"), "{saved}");
        saved
    });
    let pane = t.pane();
    assert!(t.drawn(NOTE) && !t.drawn(PICTURE));
    assert_eq!(t.title(pane), "Flowchart");
    t.load();
    t.assert_diagram_in_pane(pane, 2);
}

/// At the smallest a pane is, at any interface size, nothing to press is out
/// of it: the tools of the answer, those of the pane and those of its canvas.
#[gpui::test]
fn its_tools_fit_the_smallest_pane(cx: &mut TestAppContext) {
    let long = "---\ntitle: A long title for a map of all there is here\n---\nflowchart LR\n";
    let mut t = drawing(cx, &[long, FLOW]);
    for scale in [0.8, 1., 1.5] {
        let what = format!("at {scale}");
        t.cx.update(|window, cx| {
            gpui_kit::component::Theme::global_mut(cx).font_size = px(16. * scale);
            window.refresh();
        });
        t.size_pane(320. * scale, 1600.);
        t.assert_inside(&[tool(0, "window"), tool(0, "pane")], &what);
        t.click(tool(0, "pane"));
        let pane = t.pane();
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            ws.move_pane_to_new_tab(pane, None, window, cx)
        });
        t.size_pane(320. * scale, 200. * scale);
        let tools = ["genui-copy-source", "genui-export", WINDOW, BACK];
        t.assert_inside(&tools, &what);
        t.assert_inside(&["genui-canvas-zoom-in", "genui-canvas-fit"], &what);
        t.click(BACK);
    }
}
