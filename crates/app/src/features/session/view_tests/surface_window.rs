//! A surface in a window of its own: the way there and back, what the
//! session hears from it, and when that window goes.

use std::time::Duration;

use gentle_core::tools::TodoTask;
use gentle_core::transcript::{Item, ToolStatus};
use gpui_kit::component::{Theme, WindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _,
    Render, ScrollDelta, ScrollEvent, Styled as _, Subscription, TestAppContext, VisualTestContext,
    Window, div, point, px, size,
};
use serde_json::{Value, json};

use super::super::{SessionEvent, SessionView};
use super::{click, composer_text, drawn};
use crate::features::genui::{DiagramEvent, PanelView, StoreDir};

const OPEN: &str = "genui-window";
const BACK: &str = "genui-window-back";
const HERE: &str = "genui-window-here";
const SEND: &str = "genui-panel-send";
const PANEL: &str = "genui-pinned";

/// The main window: a session, on screen or behind another tab.
struct Main {
    session: Option<Entity<SessionView>>,
    shown: bool,
    asked: Vec<String>,
    _events: Subscription,
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .children(self.session.clone().filter(|_| self.shown))
    }
}

struct Test<'a> {
    main: Entity<Main>,
    view: Entity<SessionView>,
    cx: &'a mut VisualTestContext,
}

/// Two columns, the second one starting subagents, and enough cards to
/// scroll; the first points at a file.
fn board() -> Value {
    let cards: Vec<Value> = (0..40)
        .map(|i| json!({"id": format!("c{i}"), "title": format!("Card {i}"), "column": "todo"}))
        .collect();
    let mut spec = json!({"columns": [{"id": "todo", "label": "Todo"}, {"id": "next", "label": "Next"},
        {"id": "doing", "label": "Doing", "starts": true}], "cards": cards});
    spec["cards"][0]["ref"] = json!("Cargo.toml:3");
    spec["cards"][1]["ref"] = json!("gone.rs:3");
    spec
}

fn item(id: &str, kind: &str, details: Value) -> Item {
    Item::Tool {
        call_id: format!("call-{id}-{}", details["version"]),
        name: gentle_core::genui::TOOL.into(),
        args: json!({"action": "show", "id": id, "kind": kind}),
        status: ToolStatus::Done,
        output: String::new(),
        images: Vec::new(),
        details,
        duration_ms: None,
    }
}

fn start(cx: &mut TestAppContext) -> Test<'_> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut built = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let cwd = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let mut view = SessionView::new(cwd, None, window, cx, false);
            view.backend.started = true;
            view
        });
        let main = cx.new(|cx| Main {
            _events: cx.subscribe(&view, |main: &mut Main, _, event, _| {
                main.asked.extend(match event {
                    SessionEvent::ComeForward => Some("reveal".to_string()),
                    SessionEvent::OpenFile { line, .. } => Some(format!("file {line:?}")),
                    SessionEvent::OpenWeb(url) => Some(format!("web {url}")),
                    _ => None,
                })
            }),
            session: Some(view.clone()),
            shown: true,
            asked: Vec::new(),
        });
        built = Some((main.clone(), view));
        gpui_kit::base::Root::new(main, window, cx)
    });
    let (main, view) = built.unwrap();
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    Test { main, view, cx }
}

impl Test<'_> {
    /// The agent shows `spec` as `id`.
    fn show(&mut self, id: &str, version: u64, kind: &str, spec: Value) {
        let details =
            json!({"id": id, "version": version, "kind": kind, "title": id, "spec": spec});
        self.say(item(id, kind, details));
    }

    /// A row the backend's stream adds, drawn or not.
    fn say(&mut self, item: Item) {
        self.view.update_in(self.cx, |view, window, cx| {
            view.transcript.items.push(item);
            view.transcript.touch_all();
            view.handle_batch([], window, cx);
        });
        self.cx.run_until_parked();
    }

    fn pin(&mut self, id: &str, on: bool) {
        self.view.update(self.cx, |view, cx| {
            view.genui.pin(id, on, None, cx);
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    /// Put another tab in front of the session (`false`), or it again.
    fn in_front(&mut self, shown: bool) {
        self.main.update(self.cx, |main, cx| {
            main.shown = shown;
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    fn panel(&mut self, id: &str) -> Entity<PanelView> {
        self.view
            .read_with(self.cx, |view, _| view.genui.panel(id).expect(id).clone())
    }

    fn pending(&mut self, id: &str) -> usize {
        let panel = self.panel(id);
        panel.read_with(self.cx, |panel, _| panel.pending())
    }

    fn windows(&mut self) -> Vec<AnyWindowHandle> {
        self.cx.run_until_parked();
        let main = self.cx.update(|window, _| window.window_handle());
        let all = self.cx.windows();
        all.into_iter().filter(|window| *window != main).collect()
    }

    /// The one other window.
    fn own(&mut self) -> VisualTestContext {
        let windows = self.windows();
        assert_eq!(windows.len(), 1, "one window for the surface");
        let mut own = VisualTestContext::from_window(windows[0], self.cx);
        own.update(|window, _| window.activate_window());
        own.run_until_parked();
        own
    }

    /// Take what is on screen to its window, with its tool.
    fn open(&mut self) -> VisualTestContext {
        click(self.cx, OPEN);
        self.own()
    }

    /// Take `id` there with others on screen, whose tool is the same.
    fn take(&mut self, id: &str) -> VisualTestContext {
        let panel = self.panel(id);
        panel.update(self.cx, |_, cx| cx.emit(DiagramEvent::Apart(true)));
        self.own()
    }

    fn asked(&mut self) -> Vec<String> {
        self.cx.run_until_parked();
        self.main
            .update(self.cx, |main, _| std::mem::take(&mut main.asked))
    }
}

fn active(cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.update(|window, _| window.is_window_active())
}

fn notes(cx: &mut VisualTestContext) -> usize {
    cx.run_until_parked();
    cx.update(|window, cx| window.notifications(cx).len())
}

/// Its card, the side panel and the expanded view give it up, and the
/// conversation says where it went; back, it is where it was.
#[gpui::test]
fn a_surface_goes_to_its_window_and_back(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show("plan", 1, "kanban", board());
    t.show("other", 1, "checklist", json!({"items": ["One"]}));

    // From its card.
    t.pin("other", true);
    let mut own = t.take("plan");
    assert!(drawn(&mut own, "genui-card-c0"));
    assert_eq!(own.window_title().as_deref(), Some("plan"));
    for tool in ["genui-pin", "genui-panel-expand", OPEN] {
        assert!(!drawn(&mut own, tool), "{tool} in the window");
    }
    assert!(drawn(&mut own, "genui-export"));
    assert!(drawn(t.cx, HERE) && !drawn(t.cx, "genui-card-c0"));
    // Asked for again, its window comes forward.
    t.cx.update(|window, _| window.activate_window());
    assert!(!active(&mut own));
    let plan = t.panel("plan");
    plan.update(t.cx, |_, cx| cx.emit(DiagramEvent::Apart(true)));
    assert_eq!(t.windows().len(), 1);
    assert!(active(&mut own));
    t.cx.update(|window, _| window.activate_window());
    click(t.cx, HERE);
    assert!(t.windows().is_empty());
    assert!(drawn(t.cx, "genui-card-c0") && !drawn(t.cx, HERE));

    // From the side panel: no tab there, and no panel with nothing else.
    t.pin("plan", true);
    assert!(drawn(t.cx, "genui-pinned-tab-plan"));
    let mut own = t.take("plan");
    assert!(!drawn(t.cx, "genui-pinned-tab-plan"));
    assert!(drawn(t.cx, "genui-pinned-tab-other") && drawn(t.cx, "genui-item-one"));
    t.pin("other", false);
    assert!(!drawn(t.cx, PANEL));
    click(&mut own, BACK);
    assert!(t.windows().is_empty());
    assert!(drawn(t.cx, "genui-pinned-tab-plan") && drawn(t.cx, "genui-card-c0"));

    // From the expanded view, and back in it.
    t.pin("plan", false);
    let expand = |t: &mut Test, id: &str| {
        let panel = t.panel(id);
        panel.update(t.cx, |_, cx| cx.emit(DiagramEvent::Expand));
        t.cx.run_until_parked();
    };
    expand(&mut t, "plan");
    assert!(!drawn(t.cx, "genui-item-one"));
    let mut own = t.open();
    assert!(drawn(t.cx, HERE) && drawn(t.cx, "genui-item-one"));
    click(&mut own, BACK);
    assert!(drawn(t.cx, "genui-card-c0") && !drawn(t.cx, "genui-item-one"));

    // Unless another one is by then; Esc in the window leaves both.
    let mut own = t.open();
    expand(&mut t, "other");
    own.simulate_keystrokes("escape");
    assert_eq!(t.windows().len(), 1);
    assert!(drawn(t.cx, "genui-item-one") && !drawn(t.cx, HERE));
    click(&mut own, BACK);
    assert!(drawn(t.cx, "genui-item-one") && !drawn(t.cx, "genui-card-c0"));
}

#[gpui::test]
fn every_kind_can_go(cx: &mut TestAppContext) {
    let mut t = start(cx);
    // A page can't change windows on Linux: it has no tool for it.
    t.show("page", 1, "html", json!({"html": "<p>hi</p>"}));
    let page = cfg!(not(target_os = "linux"));
    assert!(drawn(t.cx, "genui-pin") && drawn(t.cx, OPEN) == page);
    let page = page.then(|| ("html", json!({"html": "<p>hi</p>"})));
    for (kind, spec) in page.into_iter().chain([
        ("diagram", json!({"nodes": [{"id": "a", "label": "A"}]})),
        (
            "table",
            json!({"columns": [{"key": "a", "label": "A"}], "rows": [{"a": 1}]}),
        ),
        (
            "form",
            json!({"fields": [{"id": "a", "label": "A", "type": "text"}]}),
        ),
        ("checklist", json!({"items": ["One"]})),
        ("kanban", board()),
        (
            "chart",
            json!({"labels": ["a"], "series": [{"name": "n", "values": [1]}]}),
        ),
        (
            "review",
            json!({"files": [{"path": "a.rs", "hunks": [{"id": "h", "oldStart": 1, "newStart": 1, "lines": ["+a"]}]}]}),
        ),
        (
            "sequence",
            json!({"participants": ["A", "B"], "messages": [{"from": "A", "to": "B", "label": "hi"}]}),
        ),
        (
            "erd",
            json!({"tables": [{"id": "users", "columns": ["id"]}]}),
        ),
        ("state", json!({"states": ["Idle"]})),
        (
            "timeline",
            json!({"tasks": [{"id": "a", "label": "A", "start": "2026-01-01", "end": "2026-01-03"}]}),
        ),
    ]) {
        t.show(kind, 1, kind, spec);
        t.pin(kind, true);
        let mut own = t.open();
        assert_eq!(own.window_title().as_deref(), Some(kind));
        assert!(!drawn(&mut own, "genui-pin"), "{kind}");
        click(&mut own, BACK);
        assert!(t.windows().is_empty(), "{kind}");
        t.pin(kind, false);
    }
}

/// The app's own board has no place in the conversation; its button brings
/// its window forward.
#[gpui::test]
fn the_task_board_goes_too(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let tasks = |t: &mut Test, status: &str| {
        let task = TodoTask {
            title: "Ship".into(),
            status: status.into(),
            note: None,
        };
        t.view.update(t.cx, |view, cx| {
            view.apply_todo(vec![task], cx);
            cx.notify();
        });
        t.cx.run_until_parked();
    };
    tasks(&mut t, "pending");
    click(t.cx, "todo-island-board");
    let mut own = t.open();
    assert!(!drawn(t.cx, PANEL) && !drawn(t.cx, HERE));
    // Live there, with its tab in front and behind another.
    for (shown, status, column) in [
        (true, "in_progress", "genui-column-in_progress"),
        (false, "blocked", "genui-column-blocked"),
    ] {
        t.in_front(shown);
        tasks(&mut t, status);
        assert!(drawn(&mut own, "genui-card-ship"));
        let card = own.debug_bounds("genui-card-ship").unwrap().center();
        assert!(
            own.debug_bounds(column).unwrap().contains(&card),
            "{status}"
        );
    }
    t.in_front(true);
    t.cx.update(|window, _| window.activate_window());
    click(t.cx, "todo-island-board");
    assert_eq!(t.windows().len(), 1);
    assert!(active(&mut own));
    assert!(!drawn(t.cx, PANEL));
    click(&mut own, BACK);
    assert!(drawn(t.cx, PANEL) && drawn(t.cx, "genui-card-ship"));
}

/// Another surface away in its window doesn't leave the ones shown here
/// without their data.
#[gpui::test]
fn a_surface_shown_with_another_away_has_its_data(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show("plan", 1, "kanban", board());
    let task = |title: &str| TodoTask {
        title: title.into(),
        status: "pending".into(),
        note: None,
    };
    let tasks = |t: &mut Test, titles: &[&str]| {
        let tasks = titles.iter().map(|title| task(title)).collect();
        t.view.update(t.cx, |view, cx| {
            view.apply_todo(tasks, cx);
            cx.notify();
        });
        t.cx.run_until_parked();
    };
    tasks(&mut t, &["Ship"]);
    let _own = t.open();
    click(t.cx, "todo-island-board");
    assert!(drawn(t.cx, "genui-card-ship"));
    click(t.cx, "genui-unpin-app:todo-board");
    tasks(&mut t, &["Ship", "Read"]);
    click(t.cx, "todo-island-board");
    assert!(drawn(t.cx, "genui-card-read"));
    // The island follows the conversation's width a frame later.
    super::pinned_width::settle(t.cx);
    click(t.cx, "todo-island-checklist");
    assert!(drawn(t.cx, "genui-item-ship") && drawn(t.cx, "genui-item-read"));
}

fn wheel(cx: &mut VisualTestContext, over: &'static str, y: f32) {
    let position = cx.debug_bounds(over).expect(over).center();
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(y))),
        ..Default::default()
    });
    cx.run_until_parked();
}

/// By its button, its key and its tool, with everything the user had there.
#[gpui::test]
fn what_the_user_had_comes_back_with_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.cx.update(|_, cx| {
        crate::app::bind_keys_from(gentle_core::keymap::parse("{}"), cx);
    });
    t.show("plan", 1, "kanban", board());
    t.pin("plan", true);
    click(t.cx, "genui-card-c2");
    t.cx.simulate_keystrokes("alt-right");
    assert_eq!(t.pending("plan"), 1);
    click(t.cx, "genui-panel-note");
    t.cx.simulate_input("a note");
    click(t.cx, "genui-panel-add");
    t.cx.simulate_input("Half a ti");

    // The new card's field goes on in the window, with the keyboard.
    let mut own = t.open();
    assert!(drawn(&mut own, SEND));
    own.simulate_input("tle");
    // Looking at the other window doesn't drop it.
    t.cx.update(|window, _| window.activate_window());
    t.cx.run_until_parked();
    own.update(|window, _| window.activate_window());
    own.run_until_parked();
    own.simulate_keystrokes("enter");
    own.run_until_parked();
    assert_eq!(t.pending("plan"), 2);
    assert!(drawn(&mut own, "genui-card-half-a-title"));
    own.simulate_input("Ano");
    wheel(&mut own, "genui-card-c5", -300.);
    let scrolled = own.debug_bounds("genui-scroll").is_some()
        && own.debug_bounds("genui-card-c0").unwrap().top()
            < own.debug_bounds("genui-scroll").unwrap().top();
    assert!(scrolled, "the board scrolled");

    // Its button asks nothing.
    own.update(|window, _| window.remove_window());
    assert!(t.windows().is_empty());
    assert_eq!(t.pending("plan"), 2);
    let top = t.cx.debug_bounds("genui-scroll").unwrap().top();
    assert!(
        t.cx.debug_bounds("genui-card-c0").unwrap().top() < top,
        "still scrolled"
    );
    t.cx.simulate_input("ther");
    t.cx.simulate_keystrokes("enter");
    t.cx.run_until_parked();
    assert_eq!(t.pending("plan"), 3);
    let note = t
        .panel("plan")
        .read_with(t.cx, |panel, cx| panel.note_text(cx));
    assert_eq!(note.as_deref(), Some("a note"));
    t.cx.simulate_keystrokes("escape");

    // Undo goes on over the way there and back; its key closes the window.
    let mut own = t.open();
    let plan = t.panel("plan");
    plan.update(t.cx, |plan, cx| plan.undo(cx));
    assert_eq!(t.pending("plan"), 2);
    own.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-w"
    } else {
        "ctrl-w"
    });
    assert!(t.windows().is_empty());
    plan.update(t.cx, |plan, cx| {
        plan.undo(cx);
        plan.undo(cx)
    });
    assert_eq!(t.pending("plan"), 0);
}

/// Every field an editor has open goes along: a card's, a form's, a cell's,
/// a table's filter and a new item's.
#[gpui::test]
fn an_open_editor_keeps_its_text(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show("plan", 1, "kanban", board());
    t.pin("plan", true);
    click(t.cx, "genui-card-c0");
    t.cx.simulate_keystrokes("enter");
    t.cx.simulate_input("Renamed");
    let mut own = t.open();
    own.simulate_keystrokes("enter");
    own.run_until_parked();
    let title = |t: &mut Test| {
        let spec = t.panel("plan").read_with(t.cx, |panel, _| panel.kept());
        spec.map(|kept| kept["working"]["cards"][0]["title"].clone())
    };
    assert_eq!(title(&mut t), Some(json!("Renamed")));
    click(&mut own, BACK);
    t.pin("plan", false);

    t.show(
        "form",
        1,
        "form",
        json!({"fields": [
        {"id": "name", "label": "Name", "type": "text"},
        {"id": "pick", "label": "Pick", "type": "radio", "options": ["a", "b"], "custom": true}]}),
    );
    t.pin("form", true);
    click(t.cx, "genui-input-name");
    t.cx.simulate_input("Ada");
    let mut own = t.open();
    click(&mut own, "genui-input-name");
    own.simulate_input("!");
    click(&mut own, BACK);
    let name = t
        .panel("form")
        .read_with(t.cx, |panel, cx| panel.answer("name", cx));
    assert_eq!(name, Some(json!("Ada!")));
    t.pin("form", false);

    t.show("table", 1, "table", json!({"editable": true,
        "columns": [{"key": "a", "label": "A"}], "rows": [{"id": "r1", "a": "x"}, {"id": "r2", "a": "y"}]}));
    t.pin("table", true);
    click(t.cx, "genui-table-filter");
    t.cx.simulate_input("x");
    assert!(!drawn(t.cx, "genui-row-r2"));
    let mut own = t.open();
    assert!(drawn(&mut own, "genui-row-r1") && !drawn(&mut own, "genui-row-r2"));
    click(&mut own, "genui-table-filter");
    own.simulate_keystrokes("backspace");
    assert!(drawn(&mut own, "genui-row-r2"));
    click(&mut own, BACK);
    t.pin("table", false);

    t.show("list", 1, "checklist", json!({"items": ["One"]}));
    t.pin("list", true);
    click(t.cx, "genui-checklist-add");
    t.cx.simulate_input("Tw");
    let mut own = t.open();
    own.simulate_input("o");
    own.simulate_keystrokes("enter");
    own.run_until_parked();
    assert!(drawn(&mut own, "genui-item-two"));
}

/// What the user does in the window reaches the session, whether its tab is
/// in front, behind another or was never drawn.
#[gpui::test]
fn the_session_hears_its_window(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("genui-window-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.jsonl");
    std::fs::write(&file, "").unwrap();
    let mut t = start(cx);
    t.cx.update(|_, cx| cx.set_global(StoreDir(dir.clone())));
    t.view
        .update(t.cx, |view, _| view.session_file = Some(file.clone()));
    // A link that sends nowhere: what is sent stays on its way.
    t.show("plan", 1, "kanban", board());
    let mut own = t.open();
    // The agent shows it as another kind while the tab is behind: another
    // view, which the session never drew.
    t.in_front(false);
    t.show("plan", 2, "checklist", json!({"items": ["One"]}));
    assert!(drawn(&mut own, "genui-item-one"));
    t.show("plan", 3, "kanban", board());

    // A card into a column that starts goes at once; with no server it fails.
    click(&mut own, "genui-card-c0");
    own.simulate_keystrokes("alt-right");
    own.run_until_parked();
    assert!(!drawn(&mut own, "genui-panel-send-error"));
    own.simulate_keystrokes("alt-right");
    own.run_until_parked();
    assert!(
        drawn(&mut own, "genui-panel-send-error"),
        "the session answered"
    );
    own.executor().advance_clock(Duration::from_secs(1));
    own.run_until_parked();
    let kept: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("genui-edits.json")).unwrap())
            .unwrap();
    assert_eq!(
        kept["sessions"][file.to_string_lossy().as_ref()]["plan"]["version"],
        3
    );
    assert_eq!(t.asked(), [""; 0]);

    // Asking brings the main window and the tab forward; so does a file.
    let ask = |t: &mut Test, own: &mut VisualTestContext, does: &'static str, seen: &[&str]| {
        own.update(|window, _| window.activate_window());
        assert!(active(own));
        click(own, does);
        assert_eq!(t.asked(), seen, "{does}");
        assert!(active(t.cx), "{does}");
    };
    own.simulate_keystrokes("escape");
    click(&mut own, "genui-card-c3");
    ask(&mut t, &mut own, "genui-card-ask", &["reveal"]);
    assert_eq!(
        composer_text(&t.view, t.cx),
        "About the card “Card 3” (c3) in the “plan” board (plan): "
    );
    own.simulate_keystrokes("escape");
    ask(
        &mut t,
        &mut own,
        "genui-card-ref-c0",
        &["reveal", "file Some(3)"],
    );
    // A file that isn't there is said where the user is, and nothing moves.
    own.update(|window, _| window.activate_window());
    let before = (notes(t.cx), notes(&mut own));
    click(&mut own, "genui-card-ref-c1");
    assert_eq!((notes(t.cx), notes(&mut own)), (before.0, before.1 + 1));
    let plan = t.panel("plan");
    plan.update(t.cx, |_, cx| {
        cx.emit(DiagramEvent::Notice(Ok("Copied".into())))
    });
    assert_eq!(notes(&mut own), before.1 + 2);
    assert!(active(&mut own) && t.asked().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// The main window closes right after an edit made in the other one: that
/// one closes too, and the edit is saved.
#[gpui::test]
fn the_main_window_takes_it_along_with_its_edits_saved(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("genui-window-quit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.jsonl");
    std::fs::write(&file, "").unwrap();
    let mut t = start(cx);
    t.cx.update(|_, cx| cx.set_global(StoreDir(dir.clone())));
    t.view
        .update(t.cx, |view, _| view.session_file = Some(file.clone()));
    t.show("plan", 1, "kanban", board());
    let mut own = t.open();
    click(&mut own, "genui-card-c0");
    own.simulate_keystrokes("alt-right");
    own.run_until_parked();
    let Test { main, view, cx } = t;
    cx.update(|window, _| {
        window.remove_window();
        drop((main, view));
    });
    assert!(own.windows().is_empty());
    let kept = std::fs::read_to_string(dir.join("genui-edits.json")).unwrap();
    let kept: Value = serde_json::from_str(&kept).unwrap();
    let plan = &kept["sessions"][file.to_string_lossy().as_ref()]["plan"];
    let cards = plan["working"]["cards"].as_array().unwrap();
    let moved = cards.iter().find(|card| card["id"] == "c0").unwrap();
    assert_eq!(moved["column"], "next");
    let _ = std::fs::remove_dir_all(dir);
}

/// Drawn in one window at a time, it settles in each: neither goes on asking
/// for frames, however often it goes and comes back.
#[gpui::test]
fn both_windows_settle(cx: &mut TestAppContext) {
    /// The frames `cx`'s window still asks for after a few.
    fn asked_for(cx: &mut VisualTestContext) -> usize {
        for _ in 0..12 {
            cx.run_until_parked();
            cx.update(|window, cx| window.simulate_next_frame(cx));
        }
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx))
    }
    let mut t = start(cx);
    for (kind, spec) in [
        ("kanban", board()),
        (
            "table",
            json!({"columns": [{"key": "a", "label": "A"}], "rows": [{"a": 1}]}),
        ),
        ("diagram", json!({"nodes": [{"id": "a", "label": "A"}]})),
        (
            "erd",
            json!({"tables": [{"id": "users", "columns": ["id"]}]}),
        ),
    ] {
        t.show(kind, 1, kind, spec);
        t.pin(kind, true);
        for _ in 0..2 {
            let mut own = t.open();
            assert_eq!(
                (asked_for(t.cx), asked_for(&mut own)),
                (0, 0),
                "{kind} away"
            );
            // Nor draws again on its own.
            super::super::view::RENDERS.with(|renders| renders.set(0));
            t.cx.executor().advance_clock(Duration::from_secs(3));
            assert_eq!(
                (asked_for(t.cx), asked_for(&mut own)),
                (0, 0),
                "{kind} later"
            );
            assert_eq!(
                super::super::view::RENDERS.with(|renders| renders.get()),
                0,
                "{kind}"
            );
            click(&mut own, BACK);
            assert_eq!((t.windows().len(), asked_for(t.cx)), (0, 0), "{kind} back");
        }
        t.pin(kind, false);
    }
}

/// The moment before its window opens: Back here cancels it, and closed and
/// asked for again it gets one.
#[gpui::test]
fn a_window_on_its_way_can_be_called_off(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show("plan", 1, "kanban", board());
    let panel = t.panel("plan");
    let ask =
        |t: &mut Test, apart: bool| panel.update(t.cx, |_, cx| cx.emit(DiagramEvent::Apart(apart)));
    ask(&mut t, true);
    ask(&mut t, false);
    assert!(t.windows().is_empty());
    assert!(drawn(t.cx, "genui-card-c0") && !drawn(t.cx, HERE));

    ask(&mut t, true);
    t.view.update(t.cx, |view, cx| view.genui.close_windows(cx));
    ask(&mut t, true);
    assert!(drawn(&mut t.own(), "genui-card-c0"));
    assert!(drawn(t.cx, HERE));
    // Closing it and asking again in the same moment, too.
    click(t.cx, HERE);
    ask(&mut t, true);
    ask(&mut t, false);
    ask(&mut t, true);
    let mut own = t.own();
    t.view.update(t.cx, |view, cx| view.genui.close_windows(cx));
    ask(&mut t, true);
    assert_eq!(t.windows().len(), 1);
    drop(own);
    own = t.own();
    click(&mut own, BACK);
    assert!(t.windows().is_empty() && drawn(t.cx, "genui-card-c0"));

    // Whatever was done of it by then.
    for steps in 0..6 {
        ask(&mut t, true);
        for _ in 0..steps {
            t.cx.executor().tick();
        }
        t.view.update(t.cx, |view, cx| view.genui.close_windows(cx));
        ask(&mut t, true);
        assert_eq!(t.windows().len(), 1, "after {steps} steps");
        ask(&mut t, false);
        assert!(t.windows().is_empty(), "after {steps} steps");
    }
}

/// Each window has its keyboard: a field done with there gives it back to
/// the surface there, though the main window drew in between.
#[gpui::test]
fn its_fields_leave_the_composer_its_keyboard(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(
        "map",
        1,
        "erd",
        json!({"tables": [{"id": "users", "columns": ["id"]}]}),
    );
    let mut own = t.open();
    let composer = t.view.read_with(t.cx, |view, _| view.composer());
    let focus = composer.read_with(t.cx, |state, cx| {
        gpui_kit::Focusable::focus_handle(state, cx)
    });
    t.cx.update(|window, cx| window.focus(&focus, cx));
    t.cx.run_until_parked();
    click(&mut own, "genui-panel-add");
    own.simulate_input("orders");
    t.view.update(t.cx, |_, cx| cx.notify());
    t.cx.run_until_parked();
    own.simulate_keystrokes("enter");
    own.run_until_parked();
    assert!(t.cx.update(|window, _| focus.is_focused(window)));
    // The surface has it: a key acts on what is selected.
    assert!(drawn(&mut own, SEND));
    own.simulate_keystrokes("backspace");
    assert!(!drawn(&mut own, SEND));
}

/// Send and the extension's answer, through a server.
#[cfg(unix)]
#[gpui::test]
fn sent_from_its_window_and_answered_there(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show("plan", 1, "kanban", board());
    let mut own = t.open();
    t.in_front(false);
    let backend = super::Backend::start(&t.view, t.cx);
    click(&mut own, "genui-card-c0");
    own.simulate_keystrokes("alt-right");
    click(&mut own, SEND);
    // The stand-in runs no extension: the send comes back as failed.
    backend.settle(&t.view, t.cx, |read| {
        read.iter().any(|kind| kind == "prompt")
    });
    assert!(drawn(&mut own, "genui-panel-send-error"));
    click(&mut own, SEND);
    t.view.update(t.cx, |view, cx| {
        let answer = json!({"id": "plan", "version": 1, "ok": true, "current": 2});
        view.genui.outcome(&answer.to_string(), cx)
    });
    own.run_until_parked();
    assert_eq!(t.pending("plan"), 0);
    assert!(!drawn(&mut own, SEND));
    backend.stop(&t.view, t.cx);
}

/// Another version in the background shows in the window at once; the
/// window goes with the surface, its conversation, its tab.
#[gpui::test]
fn its_window_goes_when_the_surface_does(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let closed = |id: &str| {
        let details = json!({"id": id, "version": 9, "kind": "checklist", "title": id, "spec": {}, "closed": true});
        item(id, "checklist", details)
    };
    for shown in [true, false] {
        t.show("list", 1, "checklist", json!({"items": ["One"]}));
        let mut own = t.open();
        t.in_front(shown);
        t.show("list", 2, "checklist", json!({"items": ["One", "Two"]}));
        assert!(drawn(&mut own, "genui-item-two"), "tab in front: {shown}");
        t.say(closed("list"));
        assert!(t.windows().is_empty(), "tab in front: {shown}");
        t.in_front(true);
    }

    // Not in the loaded part of the conversation: it isn't closed.
    t.show("list", 3, "checklist", json!({"items": ["One"]}));
    let mut own = t.open();
    let items = t.view.update_in(t.cx, |view, window, cx| {
        let items = std::mem::take(&mut view.transcript.items);
        view.transcript.touch_all();
        view.handle_batch([], window, cx);
        items
    });
    assert!(drawn(&mut own, "genui-item-one"));
    assert!(!drawn(t.cx, HERE));
    t.view.update_in(t.cx, |view, window, cx| {
        view.transcript.items = items;
        view.transcript.touch_all();
        view.handle_batch([], window, cx);
    });
    assert!(drawn(t.cx, HERE) && t.windows().len() == 1);
    // Older pages, with what it was then, change nothing in it.
    t.view.update(t.cx, |view, cx| {
        let old = json!({"id": "list", "version": 1, "kind": "checklist", "title": "list",
            "spec": {"items": ["Old"]}});
        for item in [item("list", "checklist", old), closed("list")] {
            view.genui.set_older(true);
            view.genui.sync(&[item], 0, true, cx);
        }
    });
    assert!(drawn(&mut own, "genui-item-one") && !drawn(&mut own, "genui-item-old"));
    assert_eq!(t.windows().len(), 1);

    // Asked for another conversation, it stays until that one is here.
    let asked = t.view.update_in(t.cx, |view, window, cx| {
        let asked = view.identity.ask(false);
        view.transcript.touch_all();
        view.handle_batch([], window, cx);
        asked
    });
    assert_eq!(t.windows().len(), 1);
    t.in_front(false);
    t.view.update_in(t.cx, |view, window, cx| {
        view.identity.answered(asked, true);
        view.reset_conversation();
        view.handle_batch([], window, cx);
    });
    assert!(t.windows().is_empty(), "another conversation");

    // Another folder is another conversation too.
    t.in_front(true);
    t.show("list", 1, "checklist", json!({"items": ["One"]}));
    t.open();
    t.view.update_in(t.cx, |view, window, cx| {
        view.backend.started = false;
        view.change_cwd(std::env::temp_dir(), window, cx);
        view.backend.started = true;
        cx.notify();
    });
    assert!(t.windows().is_empty(), "another folder");

    // Its tab.
    t.open();
    let Test { main, view, cx } = t;
    main.update(cx, |main, cx| {
        main.session = None;
        cx.notify();
    });
    drop(view);
    for _ in 0..2 {
        // The frame that drew it is kept until the next one.
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    assert_eq!(cx.windows().len(), 1, "its tab");
}

/// The interface's size and language, there as here.
#[gpui::test]
fn the_window_follows_the_interface(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show("plan", 1, "kanban", board());
    let mut own = t.open();
    let before = own.debug_bounds("genui-column-todo").unwrap();
    own.update(|_, cx| {
        Theme::global_mut(cx).font_size = px(24.);
        crate::shared::language::use_for_test("es", cx);
        cx.refresh_windows();
    });
    assert!(drawn(&mut own, "genui-column-todo"));
    let after = own.debug_bounds("genui-column-todo").unwrap();
    assert!(after.top() > before.top() + px(10.), "{before:?} {after:?}");
    let back = own.debug_bounds(BACK).unwrap().center();
    own.simulate_accessibility_activation();
    own.simulate_mouse_move(back, None, Modifiers::none());
    let tree = own
        .update(|window, _| window.debug_a11y_tree_json())
        .unwrap();
    assert!(tree.contains("Volver a la conversación"), "{tree}");

    // An update with another title: the window's too.
    let details =
        json!({"id": "plan", "version": 2, "kind": "kanban", "title": "Launch", "spec": board()});
    t.say(item("plan", "kanban", details));
    assert_eq!(own.window_title().as_deref(), Some("Launch"));
}
