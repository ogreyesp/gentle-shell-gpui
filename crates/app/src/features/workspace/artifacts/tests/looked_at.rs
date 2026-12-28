//! One opened from the library is only looked at: whatever kind it is, nothing
//! that would change it or tell the agent is there, and nothing done to it
//! does.

use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, point};

use super::*;
use crate::features::genui::Surface;
use crate::features::genui::probe;

/// A kind, one of it with all there is to change, what is pressed in it, what
/// shows then, and what its live one has that this doesn't.
type Kind = (
    &'static str,
    Value,
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
);

fn kinds() -> Vec<Kind> {
    vec![
        (
            "kanban",
            json!({"columns": ["Todo", {"id": "bot", "label": "Bot", "starts": true}],
                "cards": [{"id": "one", "title": "One", "column": "todo"},
                {"id": "two", "title": "Two", "column": "todo"}]}),
            &["genui-card-one"],
            &["genui-card-details"],
            &["genui-panel-add", "genui-card-ask"],
        ),
        (
            "checklist",
            json!({"run": true, "items": [{"id": "one", "label": "One"}, {"id": "two", "label": "Two"}]}),
            &["genui-item-check-one", "genui-item-one"],
            &["genui-item-check-one"],
            &[
                "genui-panel-add",
                "genui-run-plan",
                "genui-run-next",
                "genui-run-all",
                "genui-checklist-add",
                "genui-item-grip-one",
                "genui-item-skip-one",
                "genui-item-ask-one",
            ],
        ),
        (
            "table",
            json!({"columns": ["name", "tests"], "editable": true, "selectable": true,
                "rows": [{"id": "a", "name": "api", "tests": 3}, {"id": "b", "name": "web", "tests": 5}]}),
            &["genui-check-a", "genui-cell-a-name", "genui-row-b"],
            &["genui-table-filter", "genui-table-viewer"],
            &["genui-ask-a"],
        ),
        (
            "form",
            json!({"fields": [
                {"id": "name", "label": "Name", "type": "text", "value": "Ana"},
                {"id": "notes", "label": "Notes", "type": "textarea"},
                {"id": "size", "label": "Size", "type": "slider", "min": 0, "max": 10},
                {"id": "sure", "label": "Sure", "type": "checkbox"},
                {"id": "kind", "label": "Kind", "type": "radio", "options": ["a", "b"]},
                {"id": "many", "label": "Many", "type": "multiselect", "options": ["c", "d"]}]}),
            &[
                "genui-field-name",
                "genui-field-sure",
                "genui-option-kind-b",
                "genui-option-many-c",
            ],
            &["genui-option-kind-a"],
            &["genui-input-name", "genui-form-submit"],
        ),
        (
            "review",
            json!({"files": [{"path": "a.rs", "hunks": [
                {"id": "h", "oldStart": 1, "newStart": 1, "lines": ["+a"]}]}]}),
            &["genui-hunk-bar-h"],
            &["genui-hunk-bar-h"],
            &[
                "genui-review-accept-all",
                "genui-hunk-accept-h",
                "genui-hunk-reject-h",
                "genui-hunk-comment-h",
                "genui-review-accept-file-a.rs",
            ],
        ),
        (
            "sequence",
            json!({"participants": ["a", "b"], "messages": [{"id": "m", "from": "a", "to": "b", "label": "hi"}]}),
            &["genui-seq-message-m", "genui-seq-participant-a"],
            &["genui-canvas"],
            &[
                "genui-panel-add",
                "genui-seq-lifeline-a",
                "genui-seq-rename",
                "genui-seq-delete",
                "genui-seq-ask",
                "genui-seq-kind-db",
            ],
        ),
        (
            "erd",
            json!({"tables": [{"id": "u", "name": "users", "columns": [{"name": "id", "pk": true}, {"name": "org"}]},
                {"id": "o", "name": "orgs", "columns": [{"name": "id"}]}]}),
            &["genui-erd-col-u.id", "genui-erd-table-u"],
            &["genui-canvas"],
            &[
                "genui-panel-add",
                "genui-erd-handle-u.id-r",
                "genui-erd-rename",
                "genui-erd-add-column",
                "genui-erd-delete",
                "genui-erd-ask",
            ],
        ),
        (
            "state",
            json!({"states": [{"id": "idle", "label": "Idle"},
                {"id": "running", "label": "Running"}], "transitions": [{"id": "t", "from": "idle", "to": "running", "event": "go"}]}),
            &["genui-state-idle"],
            &["genui-canvas"],
            &[
                "genui-panel-add",
                "genui-state-handle-idle",
                "genui-state-rename",
                "genui-state-delete",
                "genui-state-ask",
                "genui-state-kind-final",
            ],
        ),
        (
            "timeline",
            json!({"tasks": [{"id": "a", "label": "A", "start": "2026-01-01", "end": "2026-01-06"},
                {"id": "b", "label": "B", "start": "2026-01-07", "end": "2026-01-12", "dependsOn": ["a"]}]}),
            &["genui-tl-bar-a", "genui-tl-label-a"],
            &["genui-canvas"],
            &[
                "genui-panel-add",
                "genui-tl-start-a",
                "genui-tl-end-a",
                "genui-tl-link-a",
                "genui-tl-rename",
                "genui-tl-delete",
                "genui-tl-ask",
            ],
        ),
        (
            "diagram",
            json!({"nodes": [{"id": "api", "label": "API", "x": 0, "y": 0}, {"id": "db", "label": "DB", "x": 400, "y": 0}],
                "edges": [{"from": "api", "to": "db"}]}),
            &["genui-fit"],
            &["genui-zoom-in"],
            &[
                "genui-lock",
                "genui-rename",
                "genui-delete",
                "genui-ask",
                "genui-send",
                "genui-discard",
            ],
        ),
        (
            "chart",
            json!({"labels": ["a", "b"], "series": [{"name": "n", "values": [2, 4]}]}),
            &["genui-chart"],
            &["genui-chart"],
            &["genui-chart-ask"],
        ),
    ]
}

/// What none of them has.
const NEVER: [&str; 9] = [
    "genui-panel-send",
    "genui-panel-discard",
    "genui-panel-note",
    "genui-pending-count",
    "genui-library-save",
    "genui-library-kept",
    "genui-pin",
    "genui-window-back",
    "genui-live-pause",
];

const KEYS: &str = "enter x delete backspace space alt-left alt-right alt-up alt-down \
    a r c n shift-a cmd-z ctrl-z escape";

impl Test {
    /// Open one of `kind`, whose conversation is there.
    fn looks_at(&mut self, kind: &str, spec: &Value) -> Key {
        let mut kept = artifact(kind, kind, "It", "pagos", 3600);
        (kept.folder, kept.session) = (self.folder(), Some(self.file("pagos")));
        kept.spec = spec.clone();
        self.keep_this(&kept);
        let shown = json!({"id": kind, "version": 1, "kind": kind, "title": "It", "spec": spec});
        conversation(&self.file("pagos"), &shown);
        self.open(&kept.key(), None);
        kept.key()
    }

    fn surface_shown(&mut self) -> (Surface, bool) {
        let view = self.view();
        let drawn = view.read_with(&self.cx, |view, _| probe::of_pane(view));
        drawn.expect("something drawn")
    }

    fn shows(&mut self) -> Value {
        let (surface, _) = self.surface_shown();
        let state = self.cx.update(|_, cx| probe::state(&surface, cx));
        let id = self.cx.update(|_, cx| surface.id(cx));
        state
            .unwrap_or_else(|| panic!("{id} can't be read"))
            .working
    }

    fn press(&mut self, at: Point<Pixels>, click_count: usize) {
        self.cx.simulate_event(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
    }

    fn release(&mut self, at: Point<Pixels>, click_count: usize) {
        self.cx.simulate_event(MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        self.settle();
    }

    /// Press what is at `at`, twice, drag it, and all the keys that would
    /// change it.
    fn try_all_at(&mut self, at: Point<Pixels>) {
        for click_count in [1, 2] {
            self.press(at, click_count);
            self.release(at, click_count);
        }
        self.cx.simulate_keystrokes(KEYS);
        self.press(at, 1);
        for far in [20., 60., 140.] {
            self.cx.simulate_event(MouseMoveEvent {
                position: at + point(px(far), px(far / 2.)),
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            });
        }
        self.settle();
        self.release(at + point(px(140.), px(70.)), 1);
        self.cx.simulate_keystrokes(KEYS);
        self.settle();
    }
}

#[gpui_kit::test]
fn nothing_changes_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    for (kind, spec, pressed, there, missing) in kinds() {
        let which = t.looks_at(kind, &spec);
        let (record, before) = (t.record(&which), t.shows());
        assert!(t.drawn(SAVED), "{kind}");
        // What was closed before says so.
        t.cx.update(|window, cx| window.clear_notifications(cx));
        t.wait();
        for selector in pressed {
            let bounds = t.cx.debug_bounds(selector);
            let bounds = bounds.unwrap_or_else(|| panic!("{kind}: {selector}"));
            for at in [bounds.center(), bounds.origin + point(px(6.), px(6.))] {
                t.try_all_at(at);
                assert_eq!(t.shows(), before, "{kind}: {selector}");
            }
            // Its details are open now, without what would change it.
            t.press(bounds.center(), 1);
            t.release(bounds.center(), 1);
            for own in there {
                assert!(t.drawn(own), "{kind}: {own}");
            }
            for gone in missing.iter().chain(&NEVER) {
                assert!(!t.drawn(gone), "{kind}: {gone} is there");
            }
        }
        // Last, for it goes on to the next thing that can be pressed.
        t.cx.simulate_keystrokes("tab shift-tab");
        assert_eq!(t.shows(), before, "{kind}: a tab");
        t.wait();
        assert_eq!(t.record(&which), record, "{kind}");
        assert!(!t.keeps(&which), "{kind}");
        assert_eq!(t.notes(), 0, "{kind}: nothing is asked of the agent");
        let pane = t.surface();
        t.close(pane);
        assert!(!t.cx.update(|window, cx| window.has_active_dialog(cx)));
        assert_eq!(t.panes(PaneKind::Surface), NONE);
    }
}

/// For who doesn't see it, it can't be changed either: what is ticked offers no
/// press.
#[gpui_kit::test]
fn a_screen_reader_hears_that_it_cannot_be_changed(cx: &mut TestAppContext) {
    let mut t = start(cx);
    for (kind, spec, _, _, _) in kinds() {
        if !["checklist", "table", "form"].contains(&kind) {
            continue;
        }
        t.looks_at(kind, &spec);
        t.cx.simulate_accessibility_activation();
        t.settle();
        let tree = t.cx.update(|window, _| window.debug_a11y_tree_json());
        let tree: Value = serde_json::from_str(&tree.expect("a tree")).unwrap();
        let mut seen = 0;
        for node in tree["nodes"].as_object().unwrap().values() {
            let role = node["aria"]["role"].as_str().or(node["role"].as_str());
            if role.is_some_and(|role| role.contains("CheckBox")) {
                seen += 1;
                assert_eq!(node["aria"]["on_action"], Value::Null, "{kind}: {node}");
            }
        }
        assert!(seen > 0, "{kind}: {tree}");
        let pane = t.surface();
        t.close(pane);
    }
}

/// What is only for the eye works: the order and the filter of a table, a
/// card's details, the zoom of a drawing.
#[gpui_kit::test]
fn it_can_be_looked_at(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let all = kinds();
    let of = |kind: &str| all.iter().find(|it| it.0 == kind).unwrap().1.clone();
    t.looks_at("table", &of("table"));
    let top = |t: &mut Test, row| t.cx.debug_bounds(row).map(|row| row.top());
    assert!(top(&mut t, "genui-row-a") < top(&mut t, "genui-row-b"));
    t.click("genui-th-name");
    t.click("genui-th-name");
    assert!(top(&mut t, "genui-row-a") > top(&mut t, "genui-row-b"));
    t.click("genui-table-filter");
    t.cx.simulate_input("web");
    assert!(!t.drawn("genui-row-a") && t.drawn("genui-row-b"));
    let pane = t.surface();
    t.close(pane);

    t.looks_at("erd", &of("erd"));
    let wide = |t: &mut Test| t.cx.debug_bounds("genui-erd-table-u").unwrap().size.width;
    let before = wide(&mut t);
    t.click("genui-canvas-zoom-out");
    t.wait();
    assert!(wide(&mut t) < before);
}

/// Export has what doesn't need the agent.
#[gpui_kit::test]
fn it_is_copied_without_the_agent(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let spec = json!({"columns": ["name"], "rows": [{"id": "a", "name": "api"}]});
    t.looks_at("table", &spec);
    t.click("genui-export");
    t.cx.simulate_accessibility_activation();
    t.settle();
    let tree = t.cx.update(|window, _| window.debug_a11y_tree_json());
    let tree = tree.expect("a tree");
    let text = |t: &mut Test, key: &'static str| t.cx.update(|_, cx| language::text(cx, key));
    assert!(tree.contains(&text(&mut t, "genui.share.copy")), "{tree}");
    assert!(!tree.contains(&text(&mut t, "genui.share.docs")));
}

/// A page of the library runs, and what it tells the agent goes nowhere: it is
/// told so, and what it notes by itself isn't sent.
#[gpui_kit::test]
fn a_page_works_by_itself(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let mut kept = artifact("page", "html", "Página", "pagos", 3600);
    (kept.folder, kept.session) = (t.folder(), Some(t.file("pagos")));
    kept.spec = json!({"html": "<p>hi</p>"});
    t.keep_this(&kept);
    std::fs::write(t.file("pagos"), "").unwrap();
    t.open(&kept.key(), None);
    assert!(t.drawn(SAVED) && t.drawn("genui-html-page"));
    let view = t.view();
    let page = view.read_with(&t.cx, |view, _| view.page().cloned());
    let page = page.expect("the page");
    let sent = Rc::new(std::cell::Cell::new(0));
    let count = sent.clone();
    let _heard = t.cx.update(|_, cx| {
        cx.subscribe(&page, move |_, event: &DiagramEvent, _| {
            if matches!(event, DiagramEvent::Send(_)) {
                count.set(count.get() + 1);
            }
        })
    });
    let says = |t: &mut Test, method: &str| {
        let content = json!([{"type": "text", "text": "hi"}]);
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": method,
            "params": {"role": "user", "content": content}});
        page.update(&mut t.cx, |page, cx| page.hear(&message.to_string(), cx));
        t.wait();
    };
    says(&mut t, "ui/update-model-context");
    says(&mut t, "ui/message");
    says(&mut t, "ui/message");
    assert_eq!(sent.get(), 0);
    t.cx.simulate_accessibility_activation();
    t.settle();
    assert!(!t.drawn("genui-html-retry"));
    // Asking to be closed, it doesn't open anybody's conversation.
    let before = t.agents();
    view.update(&mut t.cx, |view, cx| {
        view.ask(DiagramEvent::Apart(false), cx)
    });
    assert_eq!((t.panes(PaneKind::Surface), t.agents()), (vec![], before));
}

/// Its conversation is deleted, and comes back, while it is open: the line
/// says so by itself.
#[gpui_kit::test]
fn it_says_when_its_conversation_goes(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let which = t.board();
    t.open(&which, None);
    assert!(t.drawn(GO));
    let text = std::fs::read(t.file("pagos")).unwrap();
    std::fs::remove_file(t.file("pagos")).unwrap();
    t.cx.executor().advance_clock(Duration::from_secs(3));
    assert!(t.said().contains("su conversación ya no está"));
    assert!(!t.drawn(GO) && t.drawn(CARD));
    std::fs::write(t.file("pagos"), text).unwrap();
    t.cx.executor().advance_clock(Duration::from_secs(3));
    assert!(!t.said().contains("ya no está"));
    assert!(t.drawn(GO));
}
