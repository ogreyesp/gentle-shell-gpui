//! The library of the project, from a conversation: what goes in it, by
//! pinning or with its button, and how it follows the agent. Seen through
//! what is pressed and what is on disk.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gentle_core::artifacts::{Artifact, MAX_BYTES, MERMAID, TABLE};
use gentle_core::tabular::Plain;
use gentle_core::tools::TodoTask;
use gentle_core::transcript::Item;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AppContext as _, Entity, Modifiers, Subscription, TestAppContext, VisualTestContext, px, size,
};
use serde_json::{Value, json};

use super::super::{SessionEvent, SessionView};
use super::{click, drawn};
use crate::TestDir;
use crate::features::artifacts::store::tests::{checklist, conversation, files};
use crate::features::artifacts::store::{self, Changed};
use crate::features::genui::{DiagramEvent, StoreDir, SurfacePane};

const SAVE: &str = "genui-library-save";
const KEPT: &str = "genui-library-kept";
const PIN: &str = "genui-pin";

struct Test<'a> {
    dir: TestDir,
    view: Entity<SessionView>,
    /// The pane the session last asked for.
    pane: Rc<RefCell<Option<Entity<SurfacePane>>>>,
    cx: &'a mut VisualTestContext,
    _asked: Subscription,
}

/// The app's data folder, with its conversations in it.
fn data(cx: &mut TestAppContext) -> TestDir {
    let dir = TestDir::new();
    cx.update(|cx| cx.set_global(StoreDir(dir.0.clone())));
    dir
}

/// A tab in `dir`, whose conversation has no file yet.
fn unsaved(cx: &mut TestAppContext, dir: TestDir) -> Test<'_> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let cwd = dir.0.clone();
    let mut built = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let tab = cx.new(|cx| {
            let mut view = SessionView::new(cwd, None, window, cx, false);
            view.backend.started = true;
            view
        });
        built = Some(tab.clone());
        gpui_kit::base::Root::new(tab, window, cx)
    });
    let view = built.expect("the tab");
    let pane = Rc::new(RefCell::new(None));
    let last = pane.clone();
    let _asked = cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &SessionEvent, _| {
            if let SessionEvent::SurfacePane(pane) = event {
                *last.borrow_mut() = Some(pane.clone());
            }
        })
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.run_until_parked();
    Test {
        dir,
        view,
        pane,
        cx,
        _asked,
    }
}

/// A tab in a new folder, on its conversation `a.jsonl`.
fn start(cx: &mut TestAppContext) -> Test<'_> {
    let dir = data(cx);
    let file = dir.0.join("a.jsonl");
    std::fs::write(&file, "").unwrap();
    let mut t = unsaved(cx, dir);
    t.saved_in(&file);
    t
}

impl Test<'_> {
    fn saved_in(&mut self, file: &Path) {
        let file = file.to_path_buf();
        self.view
            .update(self.cx, |view, cx| view.saved_in(Some(file), cx));
        self.cx.run_until_parked();
    }

    /// The agent shows each of `surfaces`, all in one batch.
    fn show(&mut self, surfaces: &[Value]) {
        self.view.update_in(self.cx, |view, window, cx| {
            for details in surfaces {
                let mut details = details.clone();
                details["inserted"] = json!(true);
                view.transcript.items.push(Item::Custom {
                    kind: gentle_core::genui::EVENT_MESSAGE.into(),
                    text: String::new(),
                    details,
                });
            }
            view.transcript.touch_all();
            view.handle_batch([], window, cx);
        });
        self.cx.run_until_parked();
    }

    fn answer(&mut self, text: &str) {
        self.view.update(self.cx, |view, cx| view.answer(text, cx));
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

    /// With no notice over what a test clicks.
    fn click(&mut self, selector: &'static str) {
        self.cx.update(|window, cx| window.clear_notifications(cx));
        self.cx
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        assert_eq!(self.notes(), 0);
        click(self.cx, selector);
        self.settle();
    }

    fn drawn(&mut self, selector: &'static str) -> bool {
        self.settle();
        drawn(self.cx, selector)
    }

    /// The library of the tab's project.
    fn kept(&mut self) -> Vec<Artifact> {
        self.cx.run_until_parked();
        store::list(&self.dir.0, &self.dir.0)
    }

    fn versions(&mut self) -> Vec<(String, u64)> {
        let kept = self.kept();
        kept.into_iter().map(|it| (it.id, it.version)).collect()
    }

    /// How many changes the app made to the library.
    fn changes(&mut self) -> u64 {
        self.cx.run_until_parked();
        self.cx
            .update(|_, cx| cx.try_global::<Changed>().map_or(0, |changed| changed.0))
    }

    fn emit(&mut self, id: &str, event: DiagramEvent) {
        self.view
            .update(self.cx, |view, cx| view.surface_event(id, event, cx));
        self.settle();
    }
}

fn plan(version: u64) -> Value {
    checklist("plan", version)
}

/// Pinning keeps it, with what it is; unpinned, it stays; pinned again, it
/// is the same one.
#[gpui::test]
fn what_is_pinned_goes_in_the_library(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.view.update(t.cx, |view, _| {
        view.transcript.items.push(Item::User {
            text: "Plan the release".into(),
            images: Vec::new(),
        })
    });
    t.show(&[plan(1)]);
    assert!(t.drawn(SAVE) && !t.drawn(KEPT));
    assert_eq!(t.kept(), []);
    t.click(PIN);
    assert_eq!(t.notes(), 1, "it says so");
    let kept = t.kept();
    assert_eq!(kept.len(), 1);
    let one = &kept[0];
    assert_eq!(
        (one.id.as_str(), one.kind.as_str(), one.version),
        ("plan", "checklist", 1)
    );
    assert_eq!(one.title, "The plan");
    assert_eq!(one.spec, plan(1)["spec"], "as the agent wrote it");
    assert_eq!(one.session, Some(t.dir.0.join("a.jsonl")));
    assert_eq!(one.conversation, "Plan the release");
    assert!(one.created > 1_700_000_000 && one.created == one.updated);
    assert!(t.drawn(KEPT) && !t.drawn(SAVE), "its button says it");

    t.click(PIN);
    assert_eq!((t.kept(), t.notes()), (kept.clone(), 0), "unpinned");
    t.click(PIN);
    assert_eq!((t.kept(), t.notes()), (kept, 0), "pinned again");
}

/// Its button keeps one of any kind without pinning it; pressed again it
/// says that it is there.
#[gpui::test]
fn its_button_keeps_one_without_pinning_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let nodes = json!({"nodes": [{"id": "a", "label": "A"}]});
    let mut other = 0;
    for (kind, spec) in [
        ("diagram", nodes),
        ("table", json!({"columns": ["a"], "rows": [{"a": "1"}]})),
        ("html", json!({"html": "<p>Hi</p>"})),
        (
            "review",
            json!({"files": [{"path": "a.rs", "hunks": [
            {"id": "h", "oldStart": 1, "newStart": 1, "lines": ["+a"]}]}]}),
        ),
    ] {
        t.show(&[json!({"id": kind, "version": 1, "kind": kind, "title": kind, "spec": spec})]);
        t.click(SAVE);
        assert_eq!(t.notes(), 1, "{kind}");
        other += 1;
        let kept = t.kept();
        let one = kept.iter().find(|it| it.id == kind).expect(kind);
        assert_eq!(
            (kept.len(), &one.spec, one.kind.as_str()),
            (other, &spec, kind)
        );
        let changes = t.changes();
        t.click(KEPT);
        assert_eq!(
            (t.notes(), t.changes()),
            (1, changes),
            "{kind}: it is there"
        );
        t.show(&[json!({"id": kind, "version": 2, "kind": kind, "closed": true})]);
        assert!(!t.drawn(KEPT));
    }
    assert!(!t.drawn("genui-pinned"));
}

/// What it has is the agent's, without the edits not sent.
#[gpui::test]
fn the_users_edits_are_not_in_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let mut list = plan(1);
    list["spec"] = json!({"items": [{"id": "one", "label": "One"}]});
    t.show(std::slice::from_ref(&list));
    t.click("genui-item-check-one");
    t.click(SAVE);
    assert_eq!(t.kept()[0].spec, list["spec"]);
}

/// Away from its conversation, in a pane or in a window of its own, it has
/// the button too, and the notice is where it is pressed.
#[gpui::test]
fn it_is_kept_from_a_pane_and_from_a_window(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(&[plan(1), checklist("map", 1)]);
    let main = t.cx.update(|window, _| window.window_handle());
    t.emit("plan", DiagramEvent::Apart(true));
    let own = t.cx.windows().into_iter().find(|window| *window != main);
    let mut own = VisualTestContext::from_window(own.expect("its window"), t.cx);
    own.update(|window, _| window.activate_window());
    own.run_until_parked();
    let at = own.debug_bounds(SAVE).expect("its button").center();
    own.simulate_click(at, Modifiers::none());
    own.run_until_parked();
    assert_eq!(t.versions(), [("plan".to_string(), 1)]);
    own.update(|window, _| window.refresh());
    own.run_until_parked();
    assert!(own.debug_bounds(KEPT).is_some());
    assert_eq!(own.update(|window, cx| window.notifications(cx).len()), 1);
    assert_eq!(t.notes(), 0);

    t.emit("map", DiagramEvent::Pane);
    let pane = t.pane.borrow().clone().expect("its pane");
    let (_, pane) = t.cx.add_window_view(|_, _| Host(pane));
    pane.run_until_parked();
    let at = pane.debug_bounds(SAVE).expect("its button").center();
    pane.simulate_click(at, Modifiers::none());
    pane.run_until_parked();
    assert_eq!(t.kept().len(), 2);
}

/// Where the workspace would draw a pane.
struct Host(Entity<SurfacePane>);

impl gpui_kit::Render for Host {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use gpui_kit::{ParentElement as _, Styled as _};
        gpui_kit::div().size_full().child(self.0.clone())
    }
}

/// One over the limit isn't kept, and says so.
#[gpui::test]
fn one_that_is_too_big_is_refused(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let html = "x".repeat(MAX_BYTES as usize);
    t.show(&[
        json!({"id": "page", "version": 1, "kind": "html", "title": "Page",
        "spec": {"html": html}}),
    ]);
    t.click(SAVE);
    assert_eq!((t.notes(), t.changes()), (1, 0));
    assert_eq!(t.kept(), []);
    assert!(t.drawn(SAVE) && !t.drawn(KEPT));
}

/// The app's own list of tasks never goes in: neither pinned nor with a
/// button.
#[gpui::test]
fn the_task_board_never_goes_in(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let task = TodoTask {
        title: "Ship".into(),
        status: "pending".into(),
        note: None,
    };
    t.view.update(t.cx, |view, cx| {
        view.apply_todo(vec![task], cx);
        view.todo.open = true;
        cx.notify();
    });
    t.click("todo-island-board");
    assert!(t.drawn("genui-pinned") && t.drawn("genui-card-ship"));
    assert!(!t.drawn(SAVE) && !t.drawn(KEPT));
    t.click(PIN);
    t.click("todo-island-board");
    t.emit("app:todo-board", DiagramEvent::Pin(false));
    t.emit("app:todo-board", DiagramEvent::Pin(true));
    assert_eq!((t.kept(), t.changes()), (vec![], 0));
}

/// A diagram and a table of an answer have the button under them.
#[gpui::test]
fn a_diagram_and_a_table_of_an_answer_are_kept(cx: &mut TestAppContext) {
    const FLOW: &str = "flowchart LR\n  a --> b\n";
    let mut t = start(cx);
    t.cx.update(|_, cx| crate::features::files::DiagramRendererState::use_for_test(cx));
    t.answer("| Test | Fails |\n| - | - |\n| login | 3 |\n| \"a, b\" | 0 |\n");
    t.answer(&format!("Look:\n\n```mermaid\n{FLOW}```\n"));

    let under_table = "answer-table-0-0-0-library";
    t.click(under_table);
    assert_eq!(t.notes(), 1);
    let kept = t.kept();
    assert_eq!(kept.len(), 1);
    let rows = [["login", "3"], ["\"a, b\"", "0"]].map(|row| row.map(String::from).to_vec());
    let table = Plain::new(vec!["Test".into(), "Fails".into()], rows.to_vec());
    assert_eq!(kept[0].kind, TABLE);
    assert_eq!(kept[0].title, "Test · Fails");
    assert_eq!(kept[0].spec, Value::String(table.to_csv()));
    t.click(under_table);
    assert_eq!((t.notes(), t.changes()), (1, 1), "it is there already");

    let under_diagram = "answer-diagram-0-library";
    t.click(under_diagram);
    let kept = t.kept();
    assert_eq!(kept.len(), 2);
    let diagram = kept.iter().find(|it| it.kind == MERMAID).unwrap();
    assert!(diagram.id.starts_with("app:mermaid:"));
    assert_eq!(
        (diagram.title.as_str(), &diagram.spec),
        ("Flowchart", &json!(FLOW))
    );
    t.click(under_diagram);
    assert_eq!((t.notes(), t.changes()), (1, 2));

    // Away from the answer it is the same one.
    t.emit_diagram(&diagram.id.clone());
    assert!(t.drawn(KEPT));
}

impl Test<'_> {
    /// Draw the diagram `id` of an answer in place of the conversation.
    fn emit_diagram(&mut self, id: &str) {
        self.view.update(self.cx, |view, cx| {
            let source = view.diagram_source(id).expect("its source");
            view.genui.open_mermaid(id, &source, cx);
            view.genui.set_expanded(Some(id.to_string()), cx);
            cx.notify();
        });
        self.settle();
    }
}

/// The agent goes on with one that is kept: its record too, once for each
/// batch and only when something changed. The others cost nothing.
#[gpui::test]
fn its_record_follows_the_agent(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(&[plan(1), checklist("other", 1)]);
    t.emit("plan", DiagramEvent::Keep);
    assert_eq!(t.versions(), [("plan".to_string(), 1)]);
    let first = t.kept().remove(0);
    let changes = t.changes();

    // Three versions in one batch, and one of another surface.
    t.show(&[plan(2), checklist("other", 2), plan(3), plan(4)]);
    assert_eq!(t.versions(), [("plan".to_string(), 4)]);
    assert_eq!(t.changes(), changes + 1, "written once");
    let now = t.kept().remove(0);
    assert_eq!(now.spec, plan(4)["spec"]);
    assert_eq!(now.created, first.created);
    assert!(now.updated >= first.updated);
    assert_eq!(t.notes(), 1, "only what the user did is told");

    // The same again, another's, and a redraw of it all.
    t.show(&[plan(4)]);
    t.show(&[checklist("other", 3)]);
    t.show(&[]);
    assert_eq!(t.changes(), changes + 1);

    // Closed, with a version before it in the same batch.
    t.show(&[
        plan(5),
        json!({"id": "plan", "version": 6, "kind": "checklist", "closed": true}),
    ]);
    assert_eq!(t.versions(), [("plan".to_string(), 5)]);
    // Shown again, it goes on.
    t.show(&[plan(7)]);
    assert_eq!(t.versions(), [("plan".to_string(), 7)]);
}

/// While older pages are on screen it isn't followed: they don't say what
/// there is now. Back at the end, it catches up.
#[gpui::test]
fn an_older_page_is_not_followed(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(&[plan(3)]);
    t.emit("plan", DiagramEvent::Keep);
    t.view.update(t.cx, |view, cx| {
        let page = Item::Custom {
            kind: gentle_core::genui::EVENT_MESSAGE.into(),
            text: String::new(),
            details: plan(1),
        };
        view.genui.set_older(true);
        view.genui.sync(&[page], 0, true, cx);
        view.sync_library(cx);
    });
    assert_eq!(t.versions(), [("plan".to_string(), 3)]);
    t.show(&[plan(4)]);
    assert_eq!(t.versions(), [("plan".to_string(), 4)]);
}

/// The agent makes it bigger than a record can be: the last version that fit
/// stays, which is told once; a smaller one goes in again.
#[gpui::test]
fn one_that_outgrows_its_record_keeps_the_last_that_fit(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let page = |version: u64, size: usize| {
        json!({"id": "page", "version": version, "kind": "html", "title": "Page",
            "spec": {"html": "x".repeat(size)}})
    };
    t.show(&[page(1, 10)]);
    t.click(SAVE);
    let told = t.notes();
    let too_much = MAX_BYTES as usize;
    t.show(&[page(2, too_much)]);
    assert_eq!(t.versions(), [("page".to_string(), 1)]);
    assert_eq!(t.notes(), told + 1);
    t.show(&[page(3, too_much)]);
    assert_eq!(
        (t.versions(), t.notes()),
        (vec![("page".into(), 1)], told + 1)
    );
    assert!(t.drawn(KEPT), "it is there");
    t.show(&[page(4, 20)]);
    assert_eq!(t.versions(), [("page".to_string(), 4)]);
}

/// A record of a newer app: it isn't said to be kept, saving it says why
/// not, and nothing of it is touched.
#[gpui::test]
fn a_record_it_cannot_read_is_left_alone(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(&[plan(1)]);
    t.emit("plan", DiagramEvent::Keep);
    let mut written = files(&t.dir.0.join("artifacts"));
    written.retain(|file| file.parent().unwrap() != t.dir.0.join("artifacts"));
    let mut newer: Value = serde_json::from_slice(&std::fs::read(&written[0]).unwrap()).unwrap();
    newer["schema"] = json!(99);
    std::fs::write(&written[0], newer.to_string()).unwrap();
    let file = t.dir.0.join("a.jsonl");
    let dir = t.dir;
    let mut t = again(t.cx, dir);
    t.show(&[plan(2)]);
    t.saved_in(&file);
    assert!(t.drawn(SAVE) && !t.drawn(KEPT));
    let changes = t.changes();
    t.click(SAVE);
    assert_eq!((t.notes(), t.changes()), (1, changes));
    assert!(t.drawn(SAVE) && !t.drawn(KEPT));
    t.show(&[plan(3)]);
    let now = std::fs::read_to_string(&written[0]).unwrap();
    assert_eq!(now, newer.to_string());
}

/// The app quits with something still to be written.
#[gpui::test]
fn quitting_writes_what_waits(cx: &mut TestAppContext) {
    let t = start(cx);
    t.view.update_in(t.cx, |view, window, cx| {
        view.show_surface(plan(1), window, cx);
        let surface = view.genui.surface("plan").cloned().unwrap();
        view.keep_surface(&surface, false, cx);
        view.show_surface(plan(2), window, cx);
        view.finish_library(cx);
        let kept = store::list(&t.dir.0, &t.dir.0);
        assert_eq!((kept.len(), kept[0].version), (1, 2));
    });
}

/// The last version stays when its tab turns to another conversation, whose
/// surface of the same name is another one; and when its file is deleted.
#[gpui::test]
fn it_stays_without_its_conversation(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (a, b) = (t.dir.0.join("a.jsonl"), t.dir.0.join("b.jsonl"));
    t.show(&[plan(3)]);
    t.emit("plan", DiagramEvent::Keep);
    std::fs::remove_file(&a).unwrap();
    // Until the backend names the new one's file, the old one's is there.
    t.view.update(t.cx, |view, cx| {
        view.turn_to(Some(a.clone()), cx);
        cx.notify();
    });
    t.show(&[plan(8)]);
    assert_eq!(t.versions(), [("plan".to_string(), 3)], "not another's");
    assert!(t.drawn(SAVE) && !t.drawn(KEPT));
    t.view.update(t.cx, |view, cx| {
        view.apply_session_file(&json!({"sessionFile": b}), cx);
        view.sync_view(cx);
    });
    t.show(&[plan(9)]);
    assert_eq!(t.versions(), [("plan".to_string(), 3)]);
    t.click(SAVE);
    let mut versions = t.versions();
    versions.sort();
    assert_eq!(versions, [("plan".to_string(), 3), ("plan".to_string(), 9)]);
}

/// Its file moves to another folder: by its name, it is the same record,
/// which says where it is now.
#[gpui::test]
fn a_conversation_that_moves_keeps_its_record(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(&[plan(1)]);
    t.emit("plan", DiagramEvent::Keep);
    let moved = t.dir.0.join("moved");
    std::fs::create_dir(&moved).unwrap();
    let moved = moved.join("a.jsonl");
    std::fs::rename(t.dir.0.join("a.jsonl"), &moved).unwrap();
    let updated = t.kept()[0].updated;
    // Another tab, on the same conversation.
    let dir = t.dir;
    let mut t = again(t.cx, dir);
    t.show(&[plan(1)]);
    t.saved_in(&moved);
    let kept = t.kept();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].session.as_ref(), kept[0].updated),
        (Some(&moved), updated)
    );
    assert!(t.drawn(KEPT));
    t.show(&[plan(2)]);
    assert_eq!(t.versions(), [("plan".to_string(), 2)]);
}

/// Another tab of the same app.
fn again(cx: &mut VisualTestContext, dir: TestDir) -> Test<'_> {
    unsaved(cx, dir)
}

/// The agent went on with the app closed: opened again, the record has it.
#[gpui::test]
fn it_catches_up_when_its_conversation_is_read(cx: &mut TestAppContext) {
    let dir = data(cx);
    let file = dir.0.join("a.jsonl");
    conversation(&file, "/w", &[plan(1)]);
    let mut t = unsaved(cx, dir);
    let open = |t: &mut Test| {
        t.view
            .update(t.cx, |view, cx| view.load_saved(file.clone(), cx));
        t.saved_in(&file);
        t.settle();
    };
    open(&mut t);
    t.emit("plan", DiagramEvent::Keep);
    assert_eq!(t.versions(), [("plan".to_string(), 1)]);
    conversation(&file, "/w", &[plan(1), plan(2)]);
    let dir = t.dir;
    let mut t = again(t.cx, dir);
    assert_eq!(t.versions(), [("plan".to_string(), 1)]);
    open(&mut t);
    assert_eq!(t.versions(), [("plan".to_string(), 2)]);
    let changes = t.changes();
    open(&mut t);
    assert_eq!(t.changes(), changes, "nothing new");
}

/// Taken out of the library, its conversation is as it was: the button
/// offers it again, and the agent's next version doesn't bring it back.
#[gpui::test]
fn one_taken_out_stays_out(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(&[plan(1)]);
    t.click(PIN);
    let one = t.kept().remove(0);
    store::remove(&t.dir.0, &one.key()).unwrap();
    // This app did it, or another copy of it did.
    t.show(&[plan(2)]);
    assert_eq!(t.kept(), []);
    t.cx.update(|_, cx| store::changed(cx));
    assert!(t.drawn(SAVE) && !t.drawn(KEPT) && t.drawn("genui-pinned"));
    t.show(&[plan(3)]);
    assert_eq!(t.kept(), []);
}

/// One kept before its conversation has a file goes in once it has it.
#[gpui::test]
fn it_waits_for_the_conversations_file(cx: &mut TestAppContext) {
    let dir = data(cx);
    let mut t = unsaved(cx, dir);
    t.show(&[plan(1)]);
    t.click(SAVE);
    assert_eq!(t.notes(), 1, "it says so");
    assert!(
        files(&t.dir.0.join("artifacts"))
            .iter()
            .all(|file| { file.parent().unwrap().file_name().unwrap() == "artifacts" })
    );
    t.show(&[plan(2)]);
    let file = t.dir.0.join("a.jsonl");
    t.saved_in(&file);
    assert_eq!(t.versions(), [("plan".to_string(), 2)]);
    assert_eq!(t.kept()[0].session, Some(file));
}

/// The pins of before: those of a conversation this computer can't read go
/// in when it is opened, once.
#[gpui::test]
fn the_pins_there_were_go_in(cx: &mut TestAppContext) {
    let dir = data(cx);
    let read = dir.0.join("read.jsonl");
    conversation(&read, "/elsewhere", &[checklist("map", 1)]);
    let unseen = PathBuf::from("/unseen/by/this/computer/a.jsonl");
    let pins = json!({"sessions": {
        read.to_str().unwrap(): ["map"], unseen.to_str().unwrap(): ["plan"],
    }});
    std::fs::write(dir.0.join("genui-pins.json"), pins.to_string()).unwrap();
    let mut t = unsaved(cx, dir);
    // Nobody opened its conversation.
    let elsewhere = store::list(&t.dir.0, Path::new("/elsewhere"));
    assert_eq!((elsewhere.len(), t.kept().len()), (1, 0));
    t.show(&[plan(4), checklist("other", 1)]);
    t.saved_in(&unseen);
    assert_eq!(t.versions(), [("plan".to_string(), 4)]);
    assert_eq!(t.notes(), 0);
    assert!(t.drawn(KEPT));
    let one = t.kept().remove(0);
    store::remove(&t.dir.0, &one.key()).unwrap();
    let dir = t.dir;
    let mut t = again(t.cx, dir);
    t.show(&[plan(5)]);
    t.saved_in(&unseen);
    assert_eq!(t.kept(), [], "only once");
}
