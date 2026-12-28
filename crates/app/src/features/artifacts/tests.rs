//! The library drawn in a headless window over one that exists only here
//! ([`Shelf`]), driven by clicks and keys as a person would.

use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use gentle_core::artifacts::{Artifact, Key, MERMAID, SCHEMA, TABLE};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AppContext as _, Entity, Modifiers, MouseButton, MouseDownEvent, TestAppContext,
    VisualTestContext, px, size,
};
use serde_json::{Value, json};

use super::view::list::{Preview, preview};
use super::view::{Library, SOON};
use super::{ArtifactsEvent, ArtifactsView, Conversation, Where, store};
use crate::shared::language;

const HOUR: u64 = 60 * 60;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// One of the project `/w`, updated `ago` seconds ago.
pub(crate) fn artifact(id: &str, kind: &str, title: &str, whose: &str, ago: u64) -> Artifact {
    Artifact {
        schema: SCHEMA,
        id: id.into(),
        kind: kind.into(),
        title: title.into(),
        version: 1,
        spec: spec(kind),
        edits: None,
        folder: "/w".into(),
        session: Some(format!("/s/{whose}.jsonl").into()),
        machine: None,
        conversation: whose.into(),
        created: now() - ago,
        updated: now() - ago,
    }
}

pub(crate) fn spec(kind: &str) -> Value {
    match kind {
        "kanban" => json!({"columns": ["Todo", "Doing", "Done"], "cards": [
            {"id": "one", "title": "One", "column": "todo"},
            {"id": "two", "title": "Two", "column": "todo"},
            {"id": "three", "title": "Three", "column": "done"}]}),
        "table" => json!({"columns": ["name", "tests"], "rows": [
            {"id": "a", "name": "api", "tests": 3}, {"id": "b", "name": "web", "tests": 5},
            {"id": "c", "name": "docs", "tests": 0}]}),
        "checklist" => json!({"items": [{"label": "First", "done": true}, "Second", "Third"]}),
        "chart" => json!({"labels": ["a", "b", "c"], "series": [
            {"name": "n", "values": [2, 4, 1]}]}),
        "diagram" => json!({"nodes": [{"id": "api", "label": "API"}, {"id": "db", "label": "DB"}],
            "edges": [{"from": "api", "to": "db"}]}),
        TABLE => json!("Pedido,Total\nPED-1,65\nPED-2,69\nPED-3,122\n"),
        MERMAID => json!("flowchart LR\n  a --> b\n"),
        _ => Value::Null,
    }
}

/// The artboard's library.
fn kept() -> Vec<Artifact> {
    vec![
        artifact("plan", "kanban", "Plan de migración", "pagos", HOUR),
        artifact("risks", "table", "Riesgos", "auditoría", 3 * HOUR),
        artifact("orders", TABLE, "Pedidos", "pagos", 30 * HOUR),
        artifact("arch", "diagram", "Arquitectura", "pagos", 50 * HOUR),
        artifact("steps", "checklist", "", "café", 80 * HOUR),
    ]
}

/// A library that exists only here.
struct Shelf {
    kept: Mutex<Vec<Artifact>>,
    /// The conversations that aren't there any more.
    gone: Mutex<Vec<&'static str>>,
    removed: Mutex<Vec<Key>>,
    fails: Mutex<bool>,
    reads: Mutex<usize>,
}

impl Library for Shelf {
    fn list(&self, folder: &Path) -> Vec<Artifact> {
        assert_eq!(folder, Path::new("/w"));
        *self.reads.lock().unwrap() += 1;
        self.kept.lock().unwrap().clone()
    }

    fn remove(&self, which: &Key) -> io::Result<()> {
        if *self.fails.lock().unwrap() {
            return Err(io::Error::other("read-only"));
        }
        self.kept.lock().unwrap().retain(|one| one.key() != *which);
        self.removed.lock().unwrap().push(which.clone());
        Ok(())
    }

    fn conversation(&self, artifact: &Artifact) -> Conversation {
        let gone = self.gone.lock().unwrap();
        match gone.contains(&artifact.conversation.as_str()) {
            true => Conversation::Gone,
            false => Conversation::Here,
        }
    }
}

struct Screen {
    shelf: Arc<Shelf>,
    view: Entity<ArtifactsView>,
    /// What it asked of the workspace.
    asked: Arc<Mutex<Vec<ArtifactsEvent>>>,
    cx: VisualTestContext,
}

fn screen(cx: &mut TestAppContext) -> Screen {
    screen_with(kept(), cx)
}

fn screen_with(kept: Vec<Artifact>, cx: &mut TestAppContext) -> Screen {
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        crate::shared::themes::init(cx);
        cx.set_reduce_motion(true);
        language::use_for_test("es", cx);
    });
    let shelf = Arc::new(Shelf {
        kept: Mutex::new(kept),
        gone: Mutex::default(),
        removed: Mutex::default(),
        fails: Mutex::default(),
        reads: Mutex::default(),
    });
    let library = shelf.clone();
    let opening = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, move |_, cx| {
            cx.new(|cx| ArtifactsView::over("/w".into(), library, cx))
        })
    });
    let (window, view) = cx.foreground_executor().block_test(opening).unwrap();
    let mut cx = VisualTestContext::from_window(window, cx);
    let asked: Arc<Mutex<Vec<ArtifactsEvent>>> = Arc::default();
    let heard = asked.clone();
    cx.update(|window, cx| {
        window.activate_window();
        cx.subscribe(&view, move |_, event: &ArtifactsEvent, _| {
            heard.lock().unwrap().push(event.clone())
        })
        .detach();
    });
    let mut screen = Screen {
        shelf,
        view,
        asked,
        cx,
    };
    screen.width(1100.);
    screen
}

const ROWS: [(&str, &str); 5] = [
    ("plan", "artifacts-row-plan"),
    ("risks", "artifacts-row-risks"),
    ("orders", "artifacts-row-orders"),
    ("arch", "artifacts-row-arch"),
    ("steps", "artifacts-row-steps"),
];

impl Screen {
    fn settle(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            self.cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
        self.cx.run_until_parked();
    }

    fn width(&mut self, width: f32) {
        self.cx.simulate_resize(size(px(width), px(900.)));
        self.settle();
    }

    fn shows(&mut self, selector: &'static str) -> bool {
        self.settle();
        self.cx.debug_bounds(selector).is_some()
    }

    fn click(&mut self, selector: &'static str) {
        self.settle();
        let at = self.cx.debug_bounds(selector).expect(selector).center();
        self.cx.simulate_click(at, Modifiers::none());
        self.settle();
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.settle();
    }

    fn tree(&mut self) -> Value {
        self.settle();
        self.cx.simulate_accessibility_activation();
        self.settle();
        let tree = self.cx.update(|window, _| window.debug_a11y_tree_json());
        serde_json::from_str(&tree.expect("a tree")).unwrap()
    }

    /// What the node `id` is called.
    fn says(&mut self, id: &str) -> String {
        let tree = self.tree();
        let mut nodes = tree["nodes"].as_object().expect("nodes").values();
        let named = format!("Name({id:?})");
        let node = nodes.find(|node| node["element_id"].as_str() == Some(&named));
        let label = node.and_then(|node| node["aria"]["label"].as_str());
        label.unwrap_or_default().to_string()
    }

    /// What has the keyboard.
    fn focused(&mut self) -> String {
        let tree = self.tree();
        let node = tree["gpui_focus"].as_str().map(|node| &tree["nodes"][node]);
        let id = node.and_then(|node| node["element_id"].as_str());
        let id = id.unwrap_or_default().trim_start_matches("Name(\"");
        id.trim_end_matches("\")").to_string()
    }

    /// The rows drawn, from top to bottom.
    fn rows(&mut self) -> Vec<&'static str> {
        self.settle();
        let mut rows: Vec<_> = ROWS
            .iter()
            .filter_map(|(id, row)| Some((self.cx.debug_bounds(row)?.top(), *id)))
            .collect();
        rows.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        rows.into_iter().map(|(_, id)| id).collect()
    }

    fn asked(&mut self) -> Vec<ArtifactsEvent> {
        self.settle();
        std::mem::take(&mut *self.asked.lock().unwrap())
    }

    fn removed(&self) -> usize {
        self.shelf.removed.lock().unwrap().len()
    }

    fn reads(&self) -> usize {
        *self.shelf.reads.lock().unwrap()
    }

    /// Something of the library changed, and a moment went by.
    fn changed(&mut self) {
        self.cx.update(|_, cx| store::changed(cx));
        self.wait();
    }

    fn wait(&mut self) {
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(SOON);
        self.settle();
    }

    /// The menu of the row of `artifact`, then `keys` in it.
    fn menu(&mut self, menu: &'static str, keys: &str) {
        self.click(menu);
        self.keys(keys);
    }
}

fn which(id: &str) -> Key {
    let found = kept().into_iter().find(|one| one.id == id);
    found.expect(id).key()
}

#[gpui_kit::test]
fn it_lists_what_is_kept_the_last_updated_first(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    assert_eq!(s.rows(), ["plan", "risks", "orders", "arch", "steps"]);
    for (row, said) in [
        (
            "artifacts-row-plan",
            "Plan de migración, Tablero, pagos, hace 1 h",
        ),
        ("artifacts-row-orders", "Pedidos, Tabla, pagos, hace 1 d"),
        // Without a title it goes by its kind.
        (
            "artifacts-row-steps",
            "Checklist, Checklist, café, hace 3 d",
        ),
    ] {
        assert_eq!(s.says(row), said);
    }
}

#[gpui_kit::test]
fn the_filters_are_the_kinds_there_are(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    for (filter, said) in [
        ("artifacts.filter.all", "Todo 5"),
        ("artifacts.kinds.diagram", "Diagramas 1"),
        // An agent's and an answer's are both tables.
        ("artifacts.kinds.table", "Tablas 2"),
        ("artifacts.kinds.kanban", "Tableros 1"),
        ("artifacts.kinds.checklist", "Checklists 1"),
    ] {
        assert_eq!(s.says(filter), said);
    }
    for none in [
        "artifacts.kinds.chart",
        "artifacts.kinds.html",
        "artifacts.kinds.other",
    ] {
        assert!(!s.shows(none), "{none}");
    }
    s.click("artifacts.kinds.table");
    assert_eq!(s.rows(), ["risks", "orders"]);
    // Its last ones go: all of the rest show, not none.
    let kept: Vec<_> = kept().into_iter().filter(|one| one.id == "plan").collect();
    *s.shelf.kept.lock().unwrap() = kept;
    s.changed();
    assert_eq!(s.rows(), ["plan"]);
}

#[gpui_kit::test]
fn a_search_looks_in_titles_conversations_and_kinds(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let mut find = |query: &str| {
        s.click("artifacts-search");
        let all = if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        };
        s.keys(all);
        s.keys("backspace");
        s.cx.simulate_input(query);
        s.rows()
    };
    // Accents and capitals don't matter, on either side.
    assert_eq!(find("migracion"), ["plan"]);
    assert_eq!(find("RIÉSGOS"), ["risks"]);
    assert_eq!(find("auditoria"), ["risks"]);
    assert_eq!(find("cafe"), ["steps"]);
    assert_eq!(find("tablero"), ["plan"]);
    // Each word, wherever it is.
    assert_eq!(find("pagos tabla"), ["orders"]);
    assert_eq!(find("  "), ["plan", "risks", "orders", "arch", "steps"]);
    assert!(find("zzz").is_empty());
    assert!(s.shows("artifacts-empty"));
    assert_eq!(s.says("artifacts.filter.all"), "Todo 5", "counts stay");
}

#[gpui_kit::test]
fn it_goes_by_date_or_by_title(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("artifacts-order-title");
    // The one without a title goes by its kind, as it is drawn.
    assert_eq!(s.rows(), ["arch", "steps", "orders", "plan", "risks"]);
    s.click("artifacts-order-updated");
    assert_eq!(s.rows(), ["plan", "risks", "orders", "arch", "steps"]);
}

#[test]
fn a_look_at_what_is_cheap_to_see() {
    let look = |kind: &str| preview(&artifact("x", kind, "", "", 0));
    let texts = |cells: &[&str]| {
        cells
            .iter()
            .map(|cell| cell.to_string())
            .collect::<Vec<_>>()
    };
    let columns = [("Todo", 2), ("Doing", 0), ("Done", 1)];
    let columns = columns
        .map(|(name, cards)| (name.to_string(), cards))
        .into();
    assert_eq!(look("kanban"), Some(Preview::Columns(columns)));
    // The header and two rows, of an agent's table and an answer's.
    let rows = [["name", "tests"], ["api", "3"], ["web", "5"]];
    let rows = rows.iter().map(|row| texts(row)).collect();
    assert_eq!(look("table"), Some(Preview::Rows(rows)));
    let rows = [["Pedido", "Total"], ["PED-1", "65"], ["PED-2", "69"]];
    let rows = rows.iter().map(|row| texts(row)).collect();
    assert_eq!(look(TABLE), Some(Preview::Rows(rows)));
    assert_eq!(look("checklist"), Some(Preview::Done(1, 3)));
    assert_eq!(look("chart"), Some(Preview::Bars(vec![0.5, 1., 0.25])));
    // The rest is nothing, and so is what can't be read.
    for kind in ["diagram", MERMAID, "html", "erd", "newer"] {
        assert_eq!(look(kind), None, "{kind}");
    }
    for kind in ["kanban", "table", "checklist", "chart", TABLE] {
        let mut broken = artifact("x", kind, "", "", 0);
        broken.spec = json!(7);
        assert_eq!(preview(&broken), None, "{kind}");
    }
}

#[gpui_kit::test]
fn a_row_shows_that_look(cx: &mut TestAppContext) {
    let mut all = kept();
    all.push(artifact("fails", "chart", "Fallos", "pagos", 90 * HOUR));
    let mut s = screen_with(all, cx);
    for (look, there) in [
        ("artifacts-look-plan", true),
        ("artifacts-look-risks", true),
        ("artifacts-look-orders", true),
        ("artifacts-look-steps", true),
        ("artifacts-look-fails", true),
        ("artifacts-look-arch", false),
    ] {
        assert_eq!(s.shows(look), there, "{look}");
    }
}

#[gpui_kit::test]
fn with_nothing_kept_it_says_how_things_get_in(cx: &mut TestAppContext) {
    let mut s = screen_with(Vec::new(), cx);
    assert!(s.shows("artifacts-none") && !s.shows("artifacts-list"));
    assert!(!s.shows("artifacts-search"), "there is nothing to search");
    *s.shelf.kept.lock().unwrap() = kept();
    s.changed();
    assert!(!s.shows("artifacts-none") && s.rows().len() == 5);
}

/// A press opens it where it is, and its menu says where.
#[gpui_kit::test]
fn a_row_opens_what_it_is(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("artifacts-row-plan");
    assert_eq!(s.asked(), [ArtifactsEvent::Open(which("plan"), None)]);
    for (keys, place) in [
        ("down enter", Where::Pane),
        ("down down enter", Where::Window),
    ] {
        s.menu("artifacts-menu-risks", keys);
        let expected = ArtifactsEvent::Open(which("risks"), Some(place));
        assert_eq!(s.asked(), [expected], "only that");
    }
    s.menu("artifacts-menu-risks", "down down down enter");
    assert_eq!(s.asked(), [ArtifactsEvent::Conversation(which("risks"))]);
    // The right button has the same menu.
    let at = s.cx.debug_bounds("artifacts-row-plan").unwrap().center();
    s.cx.simulate_event(MouseDownEvent {
        position: at,
        button: MouseButton::Right,
        click_count: 1,
        ..Default::default()
    });
    s.keys("down enter");
    let expected = ArtifactsEvent::Open(which("plan"), Some(Where::Pane));
    assert_eq!(s.asked(), [expected]);
    s.click("artifacts-to-window");
    assert_eq!(s.asked(), [ArtifactsEvent::ToWindow]);
}

/// The question says when changes of the user's go with it.
#[gpui_kit::test]
fn it_says_that_its_changes_go_with_it(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let mut asked = |id: &'static str| {
        s.menu(id, "up enter");
        s.cx.simulate_accessibility_activation();
        s.settle();
        let tree = s.cx.update(|window, _| window.debug_a11y_tree_json());
        s.keys("escape");
        s.cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        s.settle();
        tree.expect("a tree")
            .contains("esos cambios no se enviaron")
    };
    assert!(!asked("artifacts-menu-plan"));
    let mut all = kept();
    all.iter_mut()
        .for_each(|it| it.edits = Some(json!({"base": 1})));
    *s.shelf.kept.lock().unwrap() = all;
    s.changed();
    s.menu("artifacts-menu-plan", "up enter");
    s.cx.simulate_accessibility_activation();
    s.settle();
    let tree = s.cx.update(|window, _| window.debug_a11y_tree_json());
    assert!(tree.unwrap().contains("esos cambios no se enviaron"));
}

/// Without its conversation there is nowhere to go: the third entry is the
/// last one.
#[gpui_kit::test]
fn a_conversation_that_is_gone_isnt_offered(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.shelf.gone.lock().unwrap().push("auditoría");
    s.changed();
    s.menu("artifacts-menu-risks", "down down down enter");
    assert_eq!(s.asked(), []);
    assert!(s.cx.update(|window, cx| window.has_active_dialog(cx)));
}

#[gpui_kit::test]
fn taking_one_out_asks_first(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let asking = |s: &mut Screen| s.cx.update(|window, cx| window.has_active_dialog(cx));
    s.menu("artifacts-menu-plan", "up enter");
    assert!(asking(&mut s) && s.removed() == 0);
    s.keys("escape");
    s.cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    s.settle();
    assert!(!asking(&mut s) && s.removed() == 0);
    assert_eq!(s.rows().len(), 5);

    s.menu("artifacts-menu-plan", "up enter");
    s.keys("enter");
    s.wait();
    assert_eq!(*s.shelf.removed.lock().unwrap(), [which("plan")]);
    assert_eq!(s.rows(), ["risks", "orders", "arch", "steps"]);

    // One that can't be taken out stays, and it is said.
    *s.shelf.fails.lock().unwrap() = true;
    s.cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    s.menu("artifacts-menu-risks", "up enter");
    s.keys("enter");
    s.wait();
    assert_eq!(s.rows().len(), 4);
    assert_eq!(s.cx.update(|window, cx| window.notifications(cx).len()), 1);
}

#[gpui_kit::test]
fn the_keyboard_goes_through_the_rows(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("artifacts-search");
    s.keys("down");
    assert_eq!(s.focused(), "artifacts-row-plan");
    s.keys("down down");
    assert_eq!(s.focused(), "artifacts-row-orders");
    s.keys("up");
    assert_eq!(s.focused(), "artifacts-row-risks");
    s.keys("end");
    assert_eq!(s.focused(), "artifacts-row-steps");
    s.keys("down");
    assert_eq!(s.focused(), "artifacts-row-steps", "the last one");
    s.keys("home");
    assert_eq!(s.focused(), "artifacts-row-plan");
    s.cx.simulate_keystrokes("enter");
    let keystroke = gpui_kit::Keystroke::parse("enter").unwrap();
    s.cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
    assert_eq!(s.asked(), [ArtifactsEvent::Open(which("plan"), None)]);
    s.keys("delete");
    assert!(s.cx.update(|window, cx| window.has_active_dialog(cx)));
}

#[gpui_kit::test]
fn a_narrow_pane_keeps_every_way_to_use_it(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let columns = |s: &mut Screen| {
        ["artifacts-column-kind", "artifacts-column-conversation"].map(|column| s.shows(column))
    };
    // At 150 % the same room is worth two thirds.
    for (percent, wide, middle, narrow) in [
        (100, 1100., 760., 660.),
        (150, 1300., 1100., 1000.),
        (80, 1000., 640., 520.),
    ] {
        s.cx.update(|_, cx| crate::shared::themes::set_interface_size(percent, cx));
        s.width(wide);
        assert_eq!(columns(&mut s), [true, true], "{percent} % {wide}");
        s.width(middle);
        assert_eq!(columns(&mut s), [true, false], "{percent} % {middle}");
        s.width(narrow);
        assert_eq!(columns(&mut s), [false, false], "{percent} % {narrow}");
        for width in [narrow, 380., 320.] {
            s.width(width);
            for control in [
                "artifacts-to-window",
                "artifacts-filters",
                "artifacts-search",
                "artifacts-order-title",
                "artifacts-order-updated",
                "artifacts-row-plan",
                "artifacts-menu-plan",
            ] {
                let at = s.cx.debug_bounds(control).expect(control);
                assert!(
                    at.left() >= px(0.) && at.right() <= px(width) && at.size.width > px(8.),
                    "{percent} % {width}: {control} {at:?}"
                );
            }
        }
    }
}

/// It reads what changes once for a burst, and only while somebody looks.
#[gpui_kit::test]
fn it_follows_what_changes_while_it_is_seen(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    assert_eq!(s.reads(), 1);
    for _ in 0..3 {
        s.cx.update(|_, cx| store::changed(cx));
        s.cx.run_until_parked();
    }
    assert_eq!(s.reads(), 1);
    s.wait();
    assert_eq!(s.reads(), 2);
    s.view
        .update(&mut s.cx, |view, cx| view.set_on_screen(false, cx));
    s.changed();
    assert_eq!(s.reads(), 2, "nobody looks");
    s.view
        .update(&mut s.cx, |view, cx| view.set_on_screen(true, cx));
    s.wait();
    assert_eq!(s.reads(), 3);
}
