//! The viewer of tables in the window: the ways in, one for each file, its
//! window, what comes back when the app starts again, the tables of a
//! conversation, and where a question goes. The rows are a test's own.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gentle_core::table_query::Source;
use gentle_core::tabular::Plain;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AppContext as _, Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext, px, size,
};
use serde_json::{Value, json};

use super::super::view::tests::{agent_window, assert_seated, seat_at_left};
use super::super::{PaneId, SavedState, SplitAxis, Tab, TabLayout, TabState, Workspace};
use crate::features::files::{FileTreeEvent, FileView};
use crate::features::palette::PaletteAction;
use crate::features::session::{SessionEvent, SessionView};
use crate::features::table_viewer::snapshots::DataDir;
use crate::features::table_viewer::tests::{Asked, Fake};
use crate::features::table_viewer::{self, TableView};
use crate::shared::language;
use crate::shared::pane::{PaneFactories, PaneItem, PaneKind};

const NONE: [PaneId; 0] = [];

struct Test {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    session: Entity<SessionView>,
    agent: PaneId,
    fake: Arc<Fake>,
    /// The user's files, and the app's folder in it.
    dir: crate::TestDir,
}

fn start(cx: &mut TestAppContext) -> Test {
    let (ws, cx, session, agent) = agent_window(cx);
    let mut t = Test {
        ws,
        cx,
        session,
        agent,
        fake: Fake::new(),
        dir: crate::TestDir::new(),
    };
    let (data, door) = (t.data(), t.fake.door());
    let (ws, root) = (t.ws.clone(), t.dir.0.clone());
    t.cx.update(|window, cx| {
        cx.set_global(DataDir(data));
        cx.set_global(PaneFactories {
            table: Some(Rc::new(move |path, _, cx| {
                table_viewer::open(path, &door, cx)
            })),
            file: Some(Rc::new(|path, window, cx| {
                let view = cx.new(|cx| FileView::open(path, window, cx));
                PaneItem {
                    kind: PaneKind::File,
                    focus: view.focus_handle(cx),
                    view: view.into(),
                    title: Rc::new(|_| "file".into()),
                    unsaved: None,
                }
            })),
            ..Default::default()
        });
        crate::features::files::init(cx);
        ws.update(cx, |ws, _| ws.spaces[0].root = root);
        crate::app::integration::attach_sidebar(&ws, window, cx);
    });
    t.cx.simulate_resize(size(px(1500.), px(900.)));
    t.settle();
    t
}

/// Every way to open a file without saying a line of it.
const WAYS: [&str; 5] = ["a click", "to the side", "a tab", "the palette", "a link"];

impl Test {
    fn data(&self) -> PathBuf {
        self.dir.0.join("data")
    }

    fn file(&self, name: &str) -> PathBuf {
        let path = self.dir.0.join(name);
        std::fs::write(&path, "a,b\n1,2\n3,4\n").unwrap();
        path
    }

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

    fn open(&mut self, way: &str, path: &Path) {
        let path = path.to_path_buf();
        let from_tree = |t: &mut Self, event| {
            let tree = t.ws.read_with(&t.cx, |ws, _| ws.sidebar.clone().unwrap());
            tree.update(&mut t.cx, |_, cx| cx.emit(event));
        };
        match way {
            "a click" => from_tree(self, FileTreeEvent::Open(path)),
            "to the side" => from_tree(self, FileTreeEvent::OpenToSide(path)),
            "a tab" => from_tree(self, FileTreeEvent::OpenInNewTab(path)),
            "as text" => from_tree(self, FileTreeEvent::OpenAsText(path)),
            "the palette" => self.ws.update_in(&mut self.cx, |ws, window, cx| {
                ws.run_palette_action(PaletteAction::OpenFile(path), window, cx)
            }),
            _ => self.link(path, None),
        }
        self.settle();
    }

    /// A link of the conversation to `path`, at `line`.
    fn link(&mut self, path: PathBuf, line: Option<u32>) {
        self.session.update(&mut self.cx, |_, cx| {
            cx.emit(SessionEvent::OpenFile { path, line })
        });
        self.settle();
    }

    /// The panes of `kind`, wherever they are, in the order they were made.
    fn panes(&mut self, kind: PaneKind) -> Vec<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| {
            let of = ws.panes.iter().filter(|(_, pane)| pane.item.kind == kind);
            let mut ids: Vec<PaneId> = of.map(|(id, _)| *id).collect();
            ids.sort();
            ids
        })
    }

    /// The one pane with a viewer.
    fn table(&mut self) -> PaneId {
        let tables = self.panes(PaneKind::Table);
        assert_eq!(tables.len(), 1, "one viewer");
        tables[0]
    }

    fn path(&self, pane: PaneId) -> Option<PathBuf> {
        self.ws
            .read_with(&self.cx, |ws, _| ws.panes[&pane].path.clone())
    }

    fn view(&self, pane: PaneId) -> Entity<TableView> {
        self.ws.read_with(&self.cx, |ws, _| {
            ws.panes[&pane].item.view.clone().downcast().unwrap()
        })
    }

    fn title(&self, pane: PaneId) -> String {
        self.view(pane)
            .read_with(&self.cx, |view, _| view.title().to_string())
    }

    fn focused(&mut self) -> Option<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| ws.focused_pane())
    }

    fn reveal(&mut self, pane: PaneId) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.reveal_pane(pane, window, cx)
        });
        self.settle();
    }

    fn close(&mut self, pane: PaneId) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.close_pane(pane, window, cx)
        });
        self.settle();
    }

    fn notes(&mut self) -> usize {
        self.settle();
        self.cx.update(|window, cx| window.notifications(cx).len())
    }

    fn clear_notes(&mut self) {
        self.cx.update(|window, cx| window.clear_notifications(cx));
        self.cx.executor().advance_clock(Duration::from_secs(1));
        assert_eq!(self.notes(), 0);
    }

    fn drawn(&mut self, selector: &str) -> bool {
        self.settle();
        self.cx.debug_bounds(name(selector)).is_some()
    }

    /// With no notice over what is clicked.
    fn click(&mut self, selector: &str) {
        self.clear_notes();
        click(&mut self.cx, name(selector));
        self.settle();
    }

    fn windows(&mut self) -> usize {
        self.settle();
        self.cx.windows().len()
    }

    fn own_window(&mut self) -> VisualTestContext {
        self.settle();
        let main = self.cx.update(|window, _| window.window_handle());
        let own = self.cx.windows().into_iter().find(|w| *w != main);
        let mut own = VisualTestContext::from_window(own.expect("its window"), &self.cx);
        own.update(|window, _| window.activate_window());
        own.run_until_parked();
        draw(&mut own);
        own
    }

    /// What the rows were opened from, the last time.
    fn source(&self) -> Source {
        let sources = self.fake.sources.lock().unwrap();
        sources.last().expect("opened").clone()
    }

    /// The tables of conversations kept in the disk, whole.
    fn kept(&self) -> Vec<Plain> {
        let files = std::fs::read_dir(self.data().join("tables"));
        let files = files.into_iter().flatten().map(|file| file.unwrap().path());
        let read = |path| Plain::from_csv(&std::fs::read_to_string(path).unwrap()).unwrap();
        files.map(read).collect()
    }

    /// The app starts again on what it saves now: every tab waits to be
    /// shown, and the first one is.
    fn restart(&mut self) -> String {
        self.settle();
        let saved = self.ws.update_in(&mut self.cx, |ws, window, cx| {
            let saved = serde_json::to_string(&ws.snapshot(cx)).unwrap();
            let state: SavedState = serde_json::from_str(&saved).unwrap();
            for id in ws.panes.keys().copied().collect::<Vec<_>>() {
                ws.drop_pane(id, cx);
            }
            for (space, saved) in state.workspaces.into_iter().enumerate() {
                (ws.spaces[space].tabs, ws.spaces[space].active) = (Vec::new(), 0);
                for saved in saved.tabs {
                    let tab = Tab {
                        id: ws.alloc_id(),
                        pinned: false,
                        state: TabState::Unbuilt(saved),
                    };
                    ws.spaces[space].tabs.push(tab);
                }
            }
            ws.activate(0, window, cx);
            saved
        });
        self.settle();
        saved
    }

    /// A tab of its own with another agent, in front.
    fn another_agent(&mut self) -> Entity<SessionView> {
        let session = self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.open_agent_tab(ws.root(), window, cx);
            ws.active_session().unwrap()
        });
        self.settle();
        session
    }

    fn written(&self, session: &Entity<SessionView>) -> String {
        let composer = session.read_with(&self.cx, |session, _| session.composer());
        composer.read_with(&self.cx, |composer, _| composer.value().to_string())
    }

    fn answer(&mut self, text: &str) {
        self.session
            .update(&mut self.cx, |session, cx| session.answer(text, cx));
        self.settle();
    }

    fn show(&mut self, details: Value) {
        self.session.update_in(&mut self.cx, |session, window, cx| {
            session.show_surface(details, window, cx)
        });
        self.settle();
    }
}

/// `debug_bounds` asks for a name that lives as long as the tests.
fn name(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    draw(cx);
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn plain(columns: &[&str], rows: &[&[&str]]) -> Plain {
    let texts = |cells: &[&str]| cells.iter().map(|cell| cell.to_string()).collect();
    Plain::new(texts(columns), rows.iter().map(|row| texts(row)).collect())
}

// ── Files ───────────────────────────────────────────────────────────────────

#[gpui_kit::test]
fn a_table_opens_in_the_viewer_from_every_way_in(cx: &mut TestAppContext) {
    let mut t = start(cx);
    for (at, way) in WAYS.into_iter().enumerate() {
        let path = t.file(["a.csv", "b.TSV", "c.tab", "d.psv", "e.csv"][at]);
        t.reveal(t.agent);
        t.open(way, &path);
        let tables = t.panes(PaneKind::Table);
        let pane = *tables.last().unwrap_or_else(|| panic!("{way}"));
        let pane = match way {
            // It takes the place of the one in the tab, as a file does.
            "the palette" | "a link" => t.focused().unwrap(),
            _ => pane,
        };
        assert_eq!(t.path(pane), Some(path.clone()), "{way}");
        assert_eq!(t.source(), Source::File(path), "{way}");
        assert_eq!(t.focused(), Some(pane), "{way}");
        t.ws.read_with(&t.cx, |ws, _| assert_eq!(ws.panes[&pane].cwd, t.dir.0));
    }
    assert_eq!(t.panes(PaneKind::File), NONE);
}

/// As the app registers it, whoever reads the rows.
#[gpui_kit::test]
fn the_app_has_a_viewer(cx: &mut TestAppContext) {
    // The engine reads on a thread of its own.
    cx.executor().allow_parking();
    let mut t = start(cx);
    t.cx.update(|_, cx| crate::app::integration::register(cx));
    let path = t.file("sales.csv");
    t.open("a click", &path);
    let table = t.table();
    assert_eq!(
        (t.title(table), t.path(table)),
        ("sales.csv".into(), Some(path))
    );
    assert!(t.drawn("table"));
}

#[gpui_kit::test]
fn the_rest_opens_as_before(cx: &mut TestAppContext) {
    let mut t = start(cx);
    for name in ["notes.txt", "README.md", "picture.png", "csv"] {
        let path = t.file(name);
        for way in WAYS {
            t.reveal(t.agent);
            t.open(way, &path);
        }
        assert_eq!(t.panes(PaneKind::Table), NONE, "{name}");
        assert!(!t.panes(PaneKind::File).is_empty(), "{name}");
    }
}

#[gpui_kit::test]
fn a_link_with_a_line_shows_the_text_at_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    // With the viewer there, too: the line goes to the text.
    t.open("a click", &path);
    let table = t.table();
    t.reveal(t.agent);
    t.link(path.clone(), Some(3));
    let texts = t.panes(PaneKind::File);
    assert_eq!((texts.len(), t.focused()), (1, Some(texts[0])));
    assert_eq!(t.path(texts[0]), Some(path));
    assert_eq!(t.table(), table);
}

#[gpui_kit::test]
fn there_is_one_viewer_for_each_file(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    t.open("a tab", &path);
    let table = t.table();
    std::fs::create_dir(t.dir.0.join("in")).unwrap();
    let spelled = t.dir.0.join("in").join("..").join("sales.csv");
    for way in WAYS {
        for path in [&path, &spelled] {
            // From another workspace, too.
            t.ws.update_in(&mut t.cx, |ws, window, cx| {
                ws.switch_workspace(1, window, cx)
            });
            t.open(way, path);
            assert_eq!((t.table(), t.focused()), (table, Some(table)), "{way}");
        }
        t.reveal(t.agent);
    }
    assert_eq!(t.fake.sources.lock().unwrap().len(), 1, "never read again");
}

#[gpui_kit::test]
fn splitting_its_pane_shows_the_file_twice(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    t.open("a tab", &path);
    let table = t.table();
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.split(SplitAxis::Horizontal, None, false, window, cx)
    });
    let tables = t.panes(PaneKind::Table);
    assert_eq!(tables.len(), 2);
    assert_eq!(t.path(tables[1]), Some(path.clone()));
    // Asked for again it is the one at hand.
    for pane in [table, tables[1]] {
        t.reveal(pane);
        t.open("a click", &path);
        assert_eq!(
            (t.focused(), t.panes(PaneKind::Table).len()),
            (Some(pane), 2)
        );
    }
}

#[gpui_kit::test]
fn it_comes_back_when_the_app_starts_again(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let (kept, gone) = (t.file("kept.csv"), t.file("gone.csv"));
    t.open("a tab", &kept);
    t.open("a tab", &gone);
    std::fs::remove_file(&gone).unwrap();
    let saved = t.restart();
    assert!(saved.contains(r#""kind":"table""#), "{saved}");
    assert_eq!(
        t.panes(PaneKind::Table),
        NONE,
        "their tabs weren't shown yet"
    );
    // Asked for, the saved one shows instead of a second one.
    t.open("a click", &kept);
    let table = t.table();
    assert_eq!(t.path(table), Some(kept));
    let tabs = |t: &mut Test| t.ws.read_with(&t.cx, |ws, _| ws.spaces[0].tabs.len());
    assert_eq!(tabs(&mut t), 3);
    // One whose file went is no pane, as with any file.
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.activate(2, window, cx));
    assert_eq!((t.table(), tabs(&mut t)), (table, 2));
}

#[gpui_kit::test]
fn closed_it_can_be_reopened(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    t.open("a tab", &path);
    let table = t.table();
    t.fake.asked();
    t.close(table);
    assert_eq!(t.panes(PaneKind::Table), NONE);
    assert_eq!(t.fake.asked(), [Asked::Cancel], "nobody reads it any more");
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reopen_closed(window, cx));
    let table = t.table();
    assert_eq!((t.path(table), t.focused()), (Some(path), Some(table)));
}

#[gpui_kit::test]
fn open_as_text_shows_the_file_as_any_other(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    t.open("as text", &path);
    assert_eq!(t.panes(PaneKind::Table), NONE);
    let texts = t.panes(PaneKind::File);
    assert_eq!((texts.len(), t.path(texts[0])), (1, Some(path.clone())));
    t.close(texts[0]);
    // From the viewer's own header, which stays.
    t.open("a tab", &path);
    let table = t.table();
    t.click("table-as-text");
    let texts = t.panes(PaneKind::File);
    assert_eq!((texts.len(), t.path(texts[0])), (1, Some(path.clone())));
    assert_eq!((t.focused(), t.table()), (Some(texts[0]), table));
    t.close(texts[0]);
    // And from its own window, in the main one.
    t.reveal(table);
    t.click("table-to-window");
    click(&mut t.own_window(), "table-as-text");
    assert_eq!((t.windows(), t.panes(PaneKind::File).len()), (2, 1));
    assert!(t.cx.update(|window, _| window.is_window_active()));
}

// ── Its window ──────────────────────────────────────────────────────────────

#[gpui_kit::test]
fn it_goes_to_a_window_and_back(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    t.open("a tab", &path);
    let table = t.table();
    let view = t.view(table);
    t.fake.read();
    t.click("table-to-window");
    assert_eq!((t.panes(PaneKind::Table), t.windows()), (vec![], 2));
    let mut own = t.own_window();
    assert!(own.debug_bounds("table-grid").is_some(), "the same view");
    assert!(!t.drawn("table"));
    // Asked for again, that window is the one.
    for way in WAYS {
        t.cx.update(|window, _| window.activate_window());
        t.open(way, &path);
        assert_eq!(
            (t.panes(PaneKind::Table).len(), t.windows()),
            (0, 2),
            "{way}"
        );
        assert!(own.update(|window, _| window.is_window_active()), "{way}");
    }
    click(&mut own, "table-to-pane");
    let table = t.table();
    assert_eq!((t.windows(), t.view(table)), (1, view));
    assert_eq!((t.focused(), t.path(table)), (Some(table), Some(path)));
    assert!(t.drawn("table-grid"));
    assert!(t.cx.update(|window, _| window.is_window_active()));
    assert_eq!(t.fake.sources.lock().unwrap().len(), 1, "never read again");
}

#[gpui_kit::test]
fn closing_its_window_leaves_nothing(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    t.open("a tab", &path);
    t.click("table-to-window");
    let mut own = t.own_window();
    t.fake.asked();
    own.update(|window, cx| window.dispatch_action(Box::new(super::super::ClosePane), cx));
    own.run_until_parked();
    assert_eq!((t.windows(), t.panes(PaneKind::Table)), (1, vec![]));
    assert_eq!(t.fake.asked(), [Asked::Cancel]);
    t.ws.read_with(&t.cx, |ws, _| assert!(ws.tables.windows.is_empty()));
    t.open("a click", &path);
    t.table();
}

#[gpui_kit::test]
fn its_window_goes_with_the_main_one(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    t.open("a tab", &path);
    t.click("table-to-window");
    assert_eq!(t.windows(), 2);
    t.fake.asked();
    let Test {
        ws,
        cx: mut main,
        session,
        fake,
        ..
    } = t;
    drop((ws, session));
    main.update(|window, _| window.remove_window());
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 0);
    assert_eq!(fake.asked(), [Asked::Cancel], "its reading is over");
}

// ── A conversation's ────────────────────────────────────────────────────────

const ANSWER: &str = "Look:\n\n| Name | *Note* |\n| --- | ---: |\n\
    | [Ana](https://example.com) | **1,5** |\n\
    | Luis | said \"yes\"<br>and `left` |\n| Eva |\n\nThe end.\n";

/// The button under the table of `text` that starts with `start`.
fn button(text: &str, start: &str) -> String {
    format!("answer-table-0-0-{}", text.find(start).unwrap())
}

#[gpui_kit::test]
fn a_table_of_an_answer_opens_beside_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.answer(ANSWER);
    t.click(&button(ANSWER, "| Name"));
    let table = t.table();
    let rows = plain(
        &["Name", "Note"],
        &[
            &["Ana", "1,5"],
            &["Luis", "said \"yes\"\nand left"],
            &["Eva", ""],
        ],
    );
    let (title, cwd) = t
        .session
        .read_with(&t.cx, |session, _| (session.title(), session.cwd().clone()));
    match t.source() {
        Source::Rows {
            columns, rows: all, ..
        } => assert_eq!(Plain::new(columns, all), rows),
        other => panic!("{other:?}"),
    }
    assert_eq!(t.kept(), [rows]);
    assert_eq!((t.title(table), t.focused()), (title, Some(table)));
    t.ws.read_with(&t.cx, |ws, _| {
        assert_eq!(ws.tab().unwrap().leaves(), [t.agent, table], "beside it");
        assert_eq!(ws.panes[&table].cwd, cwd, "where its conversation works");
    });
    // Its file is the app's: nothing to show as text.
    assert!(t.drawn("table-to-window") && !t.drawn("table-as-text"));
    // Read, it is still called as its conversation.
    let title = t.title(table);
    t.fake.read();
    t.settle();
    assert_eq!(t.title(table), title);
}

/// At its side and with its share of the room, whatever is in front.
#[gpui_kit::test]
fn back_from_its_window_it_is_beside_its_conversation(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.answer(ANSWER);
    t.click(&button(ANSWER, "| Name"));
    let table = t.table();
    seat_at_left(&t.ws, &mut t.cx, t.agent, table);
    let view = t.view(table);
    t.click("table-to-window");
    t.another_agent();
    let mut own = t.own_window();
    click(&mut own, "table-to-pane");
    let table = t.table();
    assert_eq!((t.windows(), t.view(table)), (1, view));
    assert_seated(&t.ws, &mut t.cx, t.agent, table);
}

#[gpui_kit::test]
fn with_its_tab_gone_it_comes_back_to_one_of_its_own(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.answer(ANSWER);
    t.click(&button(ANSWER, "| Name"));
    t.click("table-to-window");
    t.close(t.agent);
    t.another_agent();
    let mut own = t.own_window();
    click(&mut own, "table-to-pane");
    let table = t.table();
    assert_eq!(t.focused(), Some(table));
    t.ws.read_with(&t.cx, |ws, _| {
        assert_eq!(ws.tab().unwrap().leaves(), [table]);
        assert_eq!(ws.spaces[0].tabs.len(), 2);
    });
}

/// Without a question, and with its file and its conversation as they were.
#[gpui_kit::test]
fn beside_another_pane_its_header_closes_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.answer(ANSWER);
    t.click(&button(ANSWER, "| Name"));
    t.table();
    t.click(CLOSE);
    assert_eq!(t.panes(PaneKind::Table), NONE);
    assert_eq!(t.panes(PaneKind::Agent), [t.agent]);
    assert_eq!(t.kept().len(), 1, "to reopen it");
    // A file's, in every width of a pane.
    let path = t.file("sales.csv");
    for width in [2400., 1500., 700.] {
        t.cx.simulate_resize(size(px(1500.), px(900.)));
        t.open("to the side", &path);
        t.cx.simulate_resize(size(px(width), px(900.)));
        t.settle();
        let pane = t.cx.debug_bounds("workspace-focused-pane").unwrap();
        let close = t.cx.debug_bounds(CLOSE).expect("its button");
        assert!(close.left() > pane.left() && close.right() < pane.right());
        t.click(CLOSE);
        assert_eq!(t.panes(PaneKind::Table), NONE, "{width}");
    }
    assert!(path.is_file() && !t.cx.update(|window, cx| window.has_active_dialog(cx)));
    t.cx.simulate_resize(size(px(1500.), px(900.)));
    // Left alone it has its tab's, as in a tab of its own; in a window, its.
    t.open("to the side", &path);
    assert!(t.drawn(CLOSE));
    t.close(t.agent);
    t.table();
    assert!(!t.drawn(CLOSE));
    t.click("table-to-window");
    assert!(t.own_window().debug_bounds(CLOSE).is_none());
}

/// With no other reason to draw it again, as in the app.
#[gpui_kit::test]
fn its_close_button_comes_and_goes_by_itself(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    t.open("a tab", &path);
    let table = t.table();
    assert!(!t.drawn(CLOSE));
    let agent = t.ws.update_in(&mut t.cx, |ws, window, cx| {
        let agent = ws.new_agent_pane(ws.root(), None, None, false, window, cx);
        ws.split_built_pane(table, agent, SplitAxis::Horizontal, false, window, cx);
        agent
    });
    t.cx.run_until_parked();
    assert!(t.cx.debug_bounds(CLOSE).is_some(), "it shares its tab");
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_pane(agent, window, cx));
    t.cx.run_until_parked();
    assert!(t.cx.debug_bounds(CLOSE).is_none(), "alone again");
}

// ── Its row in the sidebar ──────────────────────────────────────────────────

const CLOSE: &str = "pane-close";

impl Test {
    /// Vertical tabs, wide or `compact`.
    fn sidebar(&mut self, compact: bool) {
        self.ws.update(&mut self.cx, |ws, cx| {
            ws.set_tab_layout(TabLayout::Vertical, cx);
            if ws.sidebar_compact != compact {
                ws.toggle_sidebar_compact(cx);
            }
        });
        self.settle();
    }

    /// The row of pane `leaf` of the tab at `tab` of the first workspace.
    fn row(&mut self, compact: bool, tab: usize, leaf: usize) -> String {
        self.settle();
        let id = self
            .ws
            .read_with(&self.cx, |ws, _| ws.spaces[0].tabs[tab].id);
        let kind = if compact {
            "compact-pane"
        } else {
            "sidebar-split"
        };
        format!("{kind}-{id}-{leaf}")
    }

    /// What a screen reader hears of the row.
    fn heard(&mut self, row: &str) -> String {
        self.cx.simulate_accessibility_activation();
        self.settle();
        let tree = self.cx.update(|window, _| window.debug_a11y_tree_json());
        let tree: Value = serde_json::from_str(&tree.expect("a tree")).unwrap();
        let mut nodes = tree["nodes"].as_object().unwrap().values();
        let own = nodes.find(|node| node["element_id"] == format!("Name({row:?})"));
        own.expect(row)["aria"]["label"].as_str().unwrap().into()
    }

    /// Press the × of `row`, which shows under the pointer.
    fn press_x(&mut self, row: &str) {
        self.clear_notes();
        let at = self.cx.debug_bounds(name(row)).expect(row).center();
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.click(&format!("{row}-close"));
    }

    fn menu_of(&mut self, row: &str) {
        self.clear_notes();
        let at = self.cx.debug_bounds(name(row)).expect(row).center();
        let right = gpui_kit::MouseButton::Right;
        self.cx.simulate_mouse_down(at, right, Modifiers::none());
        self.cx.simulate_mouse_up(at, right, Modifiers::none());
        self.settle();
    }
}

#[gpui_kit::test]
fn its_row_says_its_name_and_closes_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.answer(ANSWER);
    for compact in [false, true] {
        t.sidebar(compact);
        for menu in [false, true] {
            t.click(&button(ANSWER, "| Name"));
            let table = t.table();
            let row = t.row(compact, 0, 1);
            assert_eq!(t.heard(&row), t.title(table));
            if menu {
                t.menu_of(&row);
                assert_eq!(t.panes(PaneKind::Table), [table], "it opens a menu");
                t.cx.simulate_keystrokes("down enter");
            } else {
                t.press_x(&row);
            }
            let what = format!("compact {compact}, menu {menu}");
            assert_eq!(t.panes(PaneKind::Table), NONE, "{what}");
            assert_eq!(t.panes(PaneKind::Agent), [t.agent], "{what}");
            assert!(!t.cx.update(|window, cx| window.has_active_dialog(cx)));
        }
    }
}

/// Its row in a tab behind, in one not shown since the app opened and in
/// another workspace: what is in front stays.
#[gpui_kit::test]
fn its_row_closes_it_wherever_it_is(cx: &mut TestAppContext) {
    for compact in [false, true] {
        let mut t = start(cx);
        t.sidebar(compact);
        let path = t.file("sales.csv");
        t.another_agent();
        for place in ["behind", "unbuilt", "another workspace"] {
            t.ws.update_in(&mut t.cx, |ws, window, cx| ws.activate(1, window, cx));
            t.open("to the side", &path);
            t.ws.update_in(&mut t.cx, |ws, window, cx| match place {
                "another workspace" => ws.switch_workspace(1, window, cx),
                _ => ws.activate(0, window, cx),
            });
            if place == "unbuilt" {
                t.restart();
                assert_eq!(t.panes(PaneKind::Table), NONE);
            }
            let front = t.focused();
            let row = t.row(compact, 1, 1);
            t.press_x(&row);
            assert_eq!(t.focused(), front, "{place}");
            t.ws.read_with(&t.cx, |ws, _| {
                assert_eq!(ws.spaces[0].tabs.len(), 2, "{place}");
                assert_eq!(ws.spaces[0].tabs[1].state.len(), 1, "{place}");
            });
            assert_eq!(t.panes(PaneKind::Table), NONE, "{place}");
        }
    }
}

#[gpui_kit::test]
fn each_table_of_an_answer_has_its_own(cx: &mut TestAppContext) {
    let mut t = start(cx);
    // With code between them, the answer is drawn in pieces.
    let text =
        "| a |\n| - |\n| 1 |\n\n```text\nx\n```\n\n| b |\n| - |\n| 2 |\n\n| c |\n| - |\n| 3 |\n";
    t.answer(text);
    for (at, column) in ["a", "b", "c"].into_iter().enumerate() {
        t.click(&button(text, &format!("| {column} |")));
        match t.source() {
            Source::Rows { columns, rows, .. } => {
                assert_eq!(columns, [column]);
                assert_eq!(rows, [[(at + 1).to_string()]]);
            }
            other => panic!("{other:?}"),
        }
        let table = t.table();
        t.close(table);
    }
    assert_eq!(t.kept().len(), 3);
}

#[gpui_kit::test]
fn the_button_is_reached_with_the_keyboard(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.answer(ANSWER);
    t.cx.update(|_, cx| language::use_for_test("en", cx));
    t.cx.simulate_accessibility_activation();
    let on_it = |t: &mut Test| {
        t.settle();
        let tree = t.cx.update(|window, _| window.debug_a11y_tree_json());
        let tree: Value = serde_json::from_str(&tree.unwrap()).unwrap();
        let focused = tree["gpui_focus"].as_str().map(|key| &tree["nodes"][key]);
        focused.is_some_and(|node| node["aria"]["label"] == "Open in the viewer")
    };
    let there = (0..80).any(|_| {
        t.cx.update(|window, cx| window.focus_next(cx));
        on_it(&mut t)
    });
    assert!(there, "Tab gets to it");
    let keystroke = gpui_kit::Keystroke::parse("enter").unwrap();
    t.cx.simulate_keystrokes("enter");
    t.cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
    t.table();
}

fn surface() -> Value {
    json!({"id": "risks", "version": 1, "kind": "table", "title": "Risks", "inserted": true,
        "spec": {"editable": true, "columns": [{"key": "name", "label": "Name"},
            {"key": "tests", "label": "Tests", "type": "number"},
            {"key": "log", "label": "Log", "type": "link"}],
        "rows": [{"id": "api", "name": "a, \"b\"\nc", "tests": 120,
            "log": {"text": "see", "url": "https://example.com"}}, {"id": "web", "name": "Web"}]}})
}

#[gpui_kit::test]
fn a_table_surface_opens_with_the_users_edits(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(surface());
    let cell = t.cx.debug_bounds("genui-cell-api-tests").unwrap().center();
    for clicks in [1, 2] {
        t.cx.simulate_event(gpui_kit::MouseDownEvent {
            position: cell,
            button: gpui_kit::MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
        t.cx.simulate_event(gpui_kit::MouseUpEvent {
            position: cell,
            button: gpui_kit::MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
    }
    t.settle();
    t.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    // Still being typed when the button is pressed.
    t.cx.simulate_input("1300.25");
    t.click("genui-table-viewer");
    let table = t.table();
    let rows = plain(
        &["Name", "Tests", "Log"],
        &[&["a, \"b\"\nc", "1300.25", "see"], &["Web", "", ""]],
    );
    assert_eq!(t.kept(), [rows]);
    let title = t.session.read_with(&t.cx, |session, _| session.title());
    assert_eq!((t.title(table), t.focused()), (title, Some(table)));
    // A later version of it leaves this one as it was.
    let mut next = surface();
    next["version"] = 2.into();
    next["spec"]["rows"] = json!([]);
    t.show(next);
    assert_eq!((t.table(), t.kept().len()), (table, 1));
}

#[gpui_kit::test]
fn a_surface_in_its_own_window_opens_it_in_the_main_one(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.show(surface());
    t.click("genui-window");
    let mut own = t.own_window();
    t.another_agent();
    own.update(|window, _| window.activate_window());
    click(&mut own, "genui-table-viewer");
    let table = t.table();
    assert_eq!(t.focused(), Some(table));
    assert!(t.cx.update(|window, _| window.is_window_active()));
    t.ws.read_with(&t.cx, |ws, _| {
        assert_eq!(
            ws.tab().unwrap().leaves(),
            [t.agent, table],
            "beside its agent"
        )
    });
}

#[gpui_kit::test]
fn a_conversations_table_comes_back_after_a_restart(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let conversation = t.dir.0.join("talk.jsonl");
    std::fs::write(&conversation, "").unwrap();
    t.session.update(&mut t.cx, |session, _| {
        session.launching_for_test(conversation.clone())
    });
    t.answer(ANSWER);
    t.click(&button(ANSWER, "| Name"));
    let table = t.table();
    let (title, source, cwd) = (
        t.title(table),
        t.source(),
        t.ws.read_with(&t.cx, |ws, _| ws.panes[&table].cwd.clone()),
    );
    let rows = |source| match source {
        Source::Rows { columns, rows, .. } => (columns, rows),
        other => panic!("{other:?}"),
    };
    // Split, it is of the same conversation.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.split(SplitAxis::Vertical, None, false, window, cx)
    });
    t.restart();
    let tables = t.panes(PaneKind::Table);
    assert_eq!(tables.len(), 2);
    let was = rows(source);
    assert_eq!(rows(t.source()), was);
    for table in tables {
        assert_eq!(t.title(table), title);
        t.ws.read_with(&t.cx, |ws, cx| {
            assert_eq!(ws.panes[&table].cwd, cwd);
            let saved = ws.saved_pane(table, cx).unwrap();
            assert_eq!(saved.session.as_ref(), Some(&conversation));
            assert_eq!(saved.conversation(), None, "it only points at it");
        });
    }
}

#[gpui_kit::test]
fn a_table_that_cant_be_kept_says_so(cx: &mut TestAppContext) {
    let mut t = start(cx);
    std::fs::create_dir_all(t.data()).unwrap();
    // Its folder's place is taken.
    std::fs::write(t.data().join("tables"), "").unwrap();
    t.answer(ANSWER);
    t.click(&button(ANSWER, "| Name"));
    assert_eq!((t.notes(), t.panes(PaneKind::Table)), (1, vec![]));
}

// ── The question and the summary ────────────────────────────────────────────

#[gpui_kit::test]
fn a_question_goes_to_the_conversation_in_front(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    let front = t.another_agent();
    t.open("a tab", &path);
    t.fake.read();
    let before = t.session.clone();
    let composer = front.read_with(&t.cx, |session, _| session.composer());
    // The first agent there is, from a tab with none.
    t.click("table-ask");
    assert!(
        t.written(&before).ends_with("My question: "),
        "{}",
        t.written(&before)
    );
    assert_eq!(t.focused(), Some(t.agent));
    assert_eq!(composer.read_with(&t.cx, |c, _| c.value().to_string()), "");
    let typing = before.read_with(&t.cx, |session, _| session.composer());
    assert!(t.cx.update(|window, cx| typing.focus_handle(cx).is_focused(window)));
}

#[gpui_kit::test]
fn a_question_goes_to_the_conversation_its_table_is_from(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let front = t.another_agent();
    t.reveal(t.agent);
    // Its own is the second one, in the other workspace's place in the list.
    front.update(&mut t.cx, |session, cx| session.answer(ANSWER, cx));
    let own = t.ws.read_with(&t.cx, |ws, _| {
        let of = |pane: &super::super::Pane| pane.session.as_ref() == Some(&front);
        *ws.panes.iter().find(|(_, pane)| of(pane)).unwrap().0
    });
    t.reveal(own);
    t.click(&button(ANSWER, "| Name"));
    t.fake.read();
    for apart in [false, true] {
        let first = t.written(&front);
        if apart {
            let table = t.table();
            t.reveal(table);
            t.click("table-to-window");
            t.reveal(t.agent);
            click(&mut t.own_window(), "table-ask");
        } else {
            t.click("table-ask");
        }
        let written = t.written(&front);
        assert!(written.len() > first.len() && written.contains("My question: "));
        assert_eq!(t.written(&t.session.clone()), "", "in front, not its own");
        assert_eq!(t.focused(), Some(own));
        assert!(t.cx.update(|window, _| window.is_window_active()));
    }
    // Closed, the one in front gets it.
    t.close(own);
    click(&mut t.own_window(), "table-ask");
    assert!(t.written(&t.session.clone()).contains("My question: "));
}

#[gpui_kit::test]
fn a_question_with_no_conversation_says_so(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    t.open("a tab", &path);
    let table = t.table();
    t.close(t.agent);
    t.reveal(table);
    t.fake.read();
    t.click("table-ask");
    assert_eq!((t.notes(), t.focused()), (1, Some(table)));
}

#[gpui_kit::test]
fn the_summary_opens_as_it_was_left(cx: &mut TestAppContext) {
    let mut t = start(cx);
    std::fs::create_dir_all(t.data()).unwrap();
    let settings = t.data().join("settings.json");
    std::fs::write(&settings, r#"{"theme":"Studio"}"#).unwrap();
    t.cx.update(|_, cx| table_viewer::settings::init(cx));
    let mut names = ["a.csv", "b.csv", "c.csv", "d.csv"].map(|name| t.file(name));
    names.reverse();
    let mut names = Vec::from(names);
    let mut open = |t: &mut Test| {
        t.open("a tab", &names.pop().unwrap());
        t.fake.read();
        t.settle();
        t.drawn("table-panel")
    };
    assert!(!open(&mut t), "closed until it is opened");
    let saved = |key: &str| {
        let text = std::fs::read_to_string(&settings).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()[key].clone()
    };
    assert_eq!(saved("tableSummary"), Value::Null);
    t.click("table-panel-toggle");
    assert!(open(&mut t));
    assert_eq!(
        (saved("tableSummary"), saved("theme")),
        (json!(true), json!("Studio"))
    );
    // The app starts again.
    t.cx.update(|_, cx| table_viewer::settings::init(cx));
    assert!(open(&mut t));
    t.click("table-panel-toggle");
    assert_eq!(saved("tableSummary"), json!(false));
    t.cx.update(|_, cx| table_viewer::settings::init(cx));
    assert!(!open(&mut t));
}

#[gpui_kit::test]
fn a_file_leaves_a_conversations_table_where_it_is(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.answer(ANSWER);
    t.click(&button(ANSWER, "| Name"));
    let table = t.table();
    let kept = t.path(table);
    let path = t.file("sales.csv");
    t.open("a click", &path);
    let tables = t.panes(PaneKind::Table);
    let paths: Vec<_> = tables.iter().map(|pane| t.path(*pane)).collect();
    assert!(
        paths.contains(&kept) && paths.contains(&Some(path)),
        "{paths:?}"
    );
}

#[gpui_kit::test]
fn a_question_leaves_the_keyboard_in_a_dialog(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let path = t.file("sales.csv");
    t.open("a tab", &path);
    t.fake.read();
    t.click("table-to-window");
    let mut own = t.own_window();
    t.cx.update(|window, cx| window.open_dialog(cx, |dialog, _, _| dialog.title("Sure?")));
    t.settle();
    click(&mut own, "table-ask");
    let session = t.session.clone();
    assert!(t.written(&session).ends_with("My question: "));
    let composer = session.read_with(&t.cx, |session, _| session.composer());
    assert!(
        !t.cx
            .update(|window, cx| composer.focus_handle(cx).is_focused(window))
    );
}
