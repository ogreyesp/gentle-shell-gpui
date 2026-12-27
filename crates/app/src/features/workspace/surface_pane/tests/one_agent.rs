//! One conversation, one agent: whatever the way to a pane's conversation,
//! what has it already comes forward, and what its server keeps is followed.

use std::rc::Rc;

use gpui_kit::Focusable as _;

use super::*;
use crate::features::canvas::CanvasView;
use crate::features::genui::{DiagramEvent, SurfacePaneEvent};
use crate::features::remote::{self, SessionRef};
use crate::shared::pane::{PaneFactories, PaneItem};

const AGENT: &str = "canvas-agent";

impl Test {
    /// The agents on `file`, in the tabs built so far.
    fn on(&mut self, file: &Path) -> Vec<Entity<SessionView>> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, cx| {
            let agents = ws.panes.keys().filter_map(|id| ws.pane_agent(*id, cx));
            let own = |agent: &Entity<SessionView>| agent.read(cx).session_file();
            agents
                .filter(|agent| own(agent).as_deref() == Some(file))
                .collect()
        })
    }

    fn reopen(&mut self) {
        self.ws
            .update_in(&mut self.cx, |ws, window, cx| ws.reopen_closed(window, cx));
        self.settle();
    }

    /// An empty tab after the session's, so that closing it asks nothing.
    fn another_tab(&mut self) {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.open_agent_tab(ws.root(), window, cx)
        });
    }

    /// Hold no agent that closes with its tab.
    fn let_go(&mut self) {
        let any = self.ws.read_with(&self.cx, |ws, _| ws.sessions().pop());
        self.session = any.expect("an agent");
    }

    /// The conversation in `file` opens in a tab of its own.
    fn open(&mut self, file: &Path) -> PaneId {
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            let resume = Some(file.to_path_buf());
            ws.open_tab(PaneKind::Agent, ws.root(), None, resume, window, cx)
        });
        self.focused().unwrap()
    }

    fn run(&mut self, served: &str) {
        self.session.update(&mut self.cx, |view, cx| {
            view.follow_served(Some(served.into()));
            view.saved_in(view.session_file(), cx);
        });
    }

    fn pane_view(&mut self, pane: PaneId) -> Entity<SurfacePane> {
        self.ws
            .read_with(&self.cx, |ws, _| ws.surface_pane(pane).unwrap())
    }
}

/// The conversation's file, said another way.
fn spelled(file: &Path) -> PathBuf {
    let dir = file.parent().unwrap();
    dir.join("..")
        .join(dir.file_name().unwrap())
        .join(file.file_name().unwrap())
}

/// Clicked twice, or in the pane of another surface of the conversation, the
/// button starts one agent; while that one starts, too.
#[gpui::test]
fn two_clicks_open_it_once(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let first = t.saved_with_pane(&saved);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.focus_pane(t.agent, window, cx)
    });
    t.show(
        json!({"id": "other", "version": 1, "kind": "checklist", "title": "Other",
        "inserted": true, "spec": {"items": ["First"]}}),
    );
    let panel = t
        .session
        .read_with(&t.cx, |view, _| view.surface_panel("other"));
    panel.update(&mut t.cx, |_, cx| cx.emit(DiagramEvent::Pane));
    assert_eq!(t.panes(), 3);
    let second = t.focused().unwrap();
    t.close(t.agent);
    let (first, second) = (t.pane_view(first), t.pane_view(second));
    t.cx.update(|_, cx| {
        for pane in [&first, &first, &second] {
            pane.update(cx, |_, cx| cx.emit(SurfacePaneEvent::Open));
        }
    });
    assert_eq!(t.on(&saved).len(), 1);
    // Its launch took the file it resumes and hasn't answered yet.
    let agent = t.on(&saved).remove(0);
    agent.update(&mut t.cx, |view, _| view.launching_for_test(saved.clone()));
    second.update(&mut t.cx, |_, cx| cx.emit(SurfacePaneEvent::Open));
    assert_eq!(t.agents(), 1);
}

/// The file reached another way (its server spells it as it likes) is the
/// same conversation.
#[gpui::test]
fn a_file_spelled_another_way_is_the_same(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let pane = t.saved_with_pane(&saved);
    t.session.update(&mut t.cx, |view, cx| {
        view.turn_to(Some(spelled(&saved)), cx)
    });
    assert!(t.drawn(NOTE));
    t.click(OPEN);
    assert_eq!(t.agents(), 1);
    t.show(board(1));
    t.assert_in_pane(pane);
}

/// Opened again by the button, the closed tab isn't opened a second time by
/// Reopen closed: the one there comes forward, from another workspace too.
#[gpui::test]
fn reopening_a_tab_the_button_opened_shows_that_one(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    t.saved_with_pane(&saved);
    t.let_go();
    t.close(t.agent);
    t.click(OPEN);
    assert_eq!(t.on(&saved).len(), 1);
    let open = t.leaves()[0];
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.switch_workspace(1, window, cx)
    });
    t.reopen();
    assert_eq!((t.on(&saved).len(), t.panes()), (1, 2));
    assert_eq!(t.focused(), Some(open));

    // Its tab not shown since the app opened: that one, built for it.
    t.close(open);
    t.click(OPEN);
    t.another_tab();
    t.restart(|saved| saved);
    assert!(t.on(&saved).is_empty());
    t.reopen();
    assert_eq!(t.on(&saved).len(), 1);
    assert!(t.agent_now() == t.on(&saved)[0]);
}

/// What closed with it still comes back.
#[gpui::test]
fn the_rest_of_a_reopened_tab_comes_back(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let (saved, other) = (file(&dir, "a.jsonl"), file(&dir, "b.jsonl"));
    let mut t = start(cx);
    let pane = t.saved_with_pane(&saved);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.move_pane_to_new_tab(pane, None, window, cx);
        ws.activate(0, window, cx);
        ws.split(SplitAxis::Horizontal, None, false, window, cx);
        let second = ws.active_session().unwrap();
        second.update(cx, |view, cx| view.saved_in(Some(other.clone()), cx));
        ws.close_tab(0, window, cx);
    });
    t.click(OPEN);
    assert_eq!((t.on(&saved).len(), t.on(&other).len()), (1, 0));
    t.reopen();
    assert_eq!((t.on(&saved).len(), t.on(&other).len()), (1, 1));
}

// ── Canvases ────────────────────────────────────────────────────────────────

impl Test {
    /// A canvas whose agent, on `saved`, shows a board in a pane; that pane
    /// and the canvas's.
    fn canvas(&mut self, dir: &crate::TestDir, saved: &Path) -> (PaneId, PaneId) {
        let path = dir.0.join("canvas.json");
        self.cx.update(|window, cx| {
            let mut factories = PaneFactories::get(cx);
            factories.canvas = Some(Rc::new(|path, window, cx| {
                let view = cx.new(|cx| CanvasView::open(path, window, cx));
                PaneItem {
                    kind: PaneKind::Canvas,
                    focus: view.focus_handle(cx),
                    view: view.into(),
                    title: Rc::new(|_| "Canvas".into()),
                    unsaved: None,
                }
            }));
            cx.set_global(factories);
            self.ws.update(cx, |ws, cx| {
                ws.open_tab(PaneKind::Canvas, path, None, None, window, cx)
            });
        });
        self.click(AGENT);
        let canvas = self.focused().unwrap();
        self.session = self.agent_of(canvas);
        self.session.update(&mut self.cx, |view, cx| {
            view.saved_in(Some(saved.into()), cx)
        });
        self.show(board(1));
        let panel = self
            .session
            .read_with(&self.cx, |view, _| view.surface_panel("plan"));
        panel.update(&mut self.cx, |_, cx| cx.emit(DiagramEvent::Pane));
        self.let_go();
        (canvas, self.focused().unwrap())
    }

    fn agent_of(&mut self, pane: PaneId) -> Entity<SessionView> {
        let agent = self
            .ws
            .read_with(&self.cx, |ws, cx| ws.pane_agent(pane, cx));
        agent.expect("its agent")
    }

    /// The canvas's agent, opened by its button when it isn't.
    fn canvas_agent(&mut self) {
        if !self.drawn("canvas-agent-card") {
            self.click(AGENT);
        }
    }
}

/// After a restart the canvas that had the conversation opens it, not a tab
/// beside it: its agent works on that canvas.
#[gpui::test]
fn a_canvas_that_had_it_opens_it(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    t.canvas(&dir, &saved);
    for in_another_tab in [false, true] {
        if in_another_tab {
            let pane = t.focused().unwrap();
            t.ws.update_in(&mut t.cx, |ws, window, cx| {
                ws.move_pane_to_new_tab(pane, None, window, cx)
            });
        }
        t.restart(|saved| saved);
        assert!(t.drawn(NOTE), "waits for the canvas's agent");
        assert!(t.on(&saved).is_empty());
        t.click(OPEN);
        assert_eq!(t.on(&saved).len(), 1);
        t.canvas_agent();
        assert_eq!(t.on(&saved).len(), 1);
        let agent = t.on(&saved).remove(0);
        t.ws.read_with(&t.cx, |ws, cx| {
            let own = ws.panes.values().filter_map(|pane| pane.session.clone());
            assert!(!own.collect::<Vec<_>>().contains(&agent), "the canvas's");
            let shown = ws.pane_agent(ws.focused_pane().unwrap(), cx);
            assert!(shown == Some(agent));
        });
        // The pane beside the canvas, to be shown first by the next restart.
        let pane = t.ws.read_with(&t.cx, |ws, _| {
            let mut panes = ws.panes.iter();
            *panes.find(|(_, p)| p.surface_view().is_some()).unwrap().0
        });
        t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reveal_pane(pane, window, cx));
    }
    // Its file deleted, there is nothing to open there either.
    t.restart(|saved| saved);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        let shown = ws.spaces[0].active;
        for tab in (0..ws.spaces[0].tabs.len()).chain([shown]) {
            ws.activate(tab, window, cx);
        }
    });
    std::fs::remove_file(&saved).unwrap();
    t.click(OPEN);
    assert_eq!((t.on(&saved).len(), t.notes()), (0, 1));
}

/// Its agent ended by its ×, the pane waits, and the canvas, which still
/// saves the conversation, is the one to open it.
#[gpui::test]
fn a_canvas_whose_agent_was_ended_opens_it_again(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let (canvas, _) = t.canvas(&dir, &saved);
    t.click("canvas-agent-close");
    assert!(t.drawn(NOTE), "nothing draws it any more");
    t.click(OPEN);
    assert_eq!(t.on(&saved).len(), 1);
    assert!(t.on(&saved)[0] == t.agent_of(canvas));

    // It works on another conversation by now: a tab gets this one, and the
    // canvas doesn't open it as well after a restart.
    t.click("canvas-agent-close");
    t.click(AGENT);
    assert!(t.on(&saved).is_empty());
    t.click(OPEN);
    assert_eq!(t.on(&saved).len(), 1);
    t.restart(|saved| saved);
    t.canvas_agent();
    assert_eq!(t.on(&saved).len(), 1);
}

/// Reopen closed brings back the tab that closed, not a canvas saved with its
/// conversation: that one is for a pane's button. With a surface's pane or
/// none, and the canvas shown or not since the app opened.
#[gpui::test]
fn a_closed_tab_comes_back_beside_its_canvas(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let (_, pane) = t.canvas(&dir, &saved);
    t.click("canvas-agent-close");
    let comes_back = |t: &mut Test| {
        let tab = t.open(&saved);
        t.close(tab);
        assert!(t.on(&saved).is_empty());
        t.reopen();
        assert_eq!(t.on(&saved).len(), 1);
        let tab = t.focused().unwrap();
        t.ws.read_with(&t.cx, |ws, _| assert!(ws.panes[&tab].session.is_some()));
        t.close(tab);
    };
    comes_back(&mut t);
    t.close(pane);
    comes_back(&mut t);
    t.another_tab();
    t.restart(|saved| saved);
    comes_back(&mut t);
}

/// A tab that has it goes before the canvas, neither shown since the app
/// opened: the tab would start on it as well.
#[gpui::test]
fn a_tab_goes_before_a_canvas(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let (_, pane) = t.canvas(&dir, &saved);
    t.click("canvas-agent-close");
    t.open(&saved);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(pane, window, cx);
        ws.move_pane_to_new_tab(pane, None, window, cx)
    });
    t.restart(|saved| saved);
    assert!(t.on(&saved).is_empty());
    t.click(OPEN);
    assert_eq!(t.on(&saved).len(), 1);
    let shown = t.focused().unwrap();
    t.ws.read_with(&t.cx, |ws, _| assert!(ws.panes[&shown].session.is_some()));
}

/// The agent hidden in a canvas shows again; ended after that, the next one
/// starts afresh.
#[gpui::test]
fn a_hidden_canvas_agent_shows_again(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let tab = t.open(&saved);
    t.close(tab);
    t.canvas(&dir, &saved);
    t.click("canvas-agent-hide");
    t.reopen();
    assert!(t.drawn("canvas-agent-card"));
    assert_eq!(t.on(&saved).len(), 1);
    t.click("canvas-agent-close");
    t.click(AGENT);
    assert!(t.on(&saved).is_empty());
}

// ── Another machine ─────────────────────────────────────────────────────────

impl Test {
    /// A tab on another machine's session, whose file has the path `saved`.
    fn remote_tab(&mut self, saved: &Path) -> PaneId {
        let at = SessionRef {
            machine: "far".into(),
            machine_name: "Far".into(),
            session: "s".into(),
            title: "T".into(),
        };
        let pane = self.ws.update_in(&mut self.cx, |ws, window, cx| {
            let root = ws.root();
            let view = cx.new(|cx| SessionView::new_remote(root.clone(), at, window, cx));
            let id = ws.agent_pane(view, root, None, window, cx);
            ws.push_pane_tab(id, window, cx);
            id
        });
        self.session = self.agent_now();
        self.session.update(&mut self.cx, |view, cx| {
            view.saved_in(Some(saved.into()), cx)
        });
        pane
    }
}

/// Another machine's conversation can't be opened from its path: its pane
/// isn't saved, and goes with its tab.
#[gpui::test]
fn a_remote_sessions_pane_goes_with_it(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    // The same path exists here.
    let here = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let tab = t.remote_tab(&here);
    t.show(board(1));
    t.click(PANE);
    let pane = t.focused().unwrap();
    t.ws.read_with(&t.cx, |ws, cx| {
        assert!(ws.saved_pane(pane, cx).is_none());
        let saved = serde_json::to_string(&ws.snapshot(cx)).unwrap();
        assert!(!saved.contains("surface"), "{saved}");
    });
    t.let_go();
    t.close(tab);
    assert_eq!((t.panes(), t.agents()), (1, 1));
}

/// Nor is it the conversation a pane of this machine waits for.
#[gpui::test]
fn a_remote_session_is_never_the_one_waited_for(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    let mut t = start(cx);
    let pane = t.saved_with_pane(&saved);
    t.let_go();
    t.close(t.agent);
    t.remote_tab(&saved);
    t.show(board(1));
    assert!(t.drawn(CARD) && !t.drawn(HERE));
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reveal_pane(pane, window, cx));
    assert!(t.drawn(NOTE));
    t.click(OPEN);
    let agents = t.on(&saved);
    let here = agents
        .iter()
        .filter(|a| !a.read_with(&t.cx, |a, _| a.is_remote()));
    assert_eq!((agents.len(), here.count()), (2, 1));
}

// ── This machine's server ───────────────────────────────────────────────────

/// A pane is saved with its conversation, and never with the session that
/// runs it: that can go on to another one.
#[gpui::test]
fn the_pane_names_no_session(cx: &mut TestAppContext) {
    let dir = crate::TestDir::new();
    let mut t = start(cx);
    let pane = t.saved_with_pane(&file(&dir, "a.jsonl"));
    t.run("mine");
    t.close(t.agent);
    let saved = t.ws.read_with(&t.cx, |ws, cx| ws.saved_pane(pane, cx));
    assert_eq!(saved.unwrap().served, None);
}

#[cfg(unix)]
mod server {
    use std::io::BufRead as _;
    use std::sync::mpsc::Receiver;
    use std::time::Instant;

    use pi_rpc::remote::relay::SessionInfo;
    use pi_rpc::remote::{Connection, Stream};

    use super::*;
    use crate::features::session::InertTestBackend;
    use crate::features::workspace::isolated_with_shell;

    fn session(id: &str, file: Option<&Path>) -> SessionInfo {
        SessionInfo {
            session_file: file.map(|file| file.to_string_lossy().into_owned()),
            cwd: Some(std::env::temp_dir().to_string_lossy().into_owned()),
            ..SessionInfo::named(id, id)
        }
    }

    impl Test {
        /// This machine's server, with `sessions`: what it is asked.
        fn serve(&mut self, sessions: Vec<SessionInfo>) -> Receiver<String> {
            self.cx.executor().allow_parking();
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            let connection = Connection::plain(Stream::Unix(ours), "here".into()).unwrap();
            let (sent, asked) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(theirs).lines() {
                    let Ok(line) = line else { break };
                    let message: Value = serde_json::from_str(&line).unwrap_or_default();
                    let kind = message["type"].as_str().unwrap_or_default();
                    if ["attach", "restart", "open", "close"].contains(&kind) {
                        let what = |key: &str| message[key].as_str().unwrap_or_default();
                        let said = format!("{kind} {} {}", what("session"), what("resume"));
                        let _ = sent.send(said);
                    }
                }
            });
            self.cx.update(|_, cx| {
                if remote::get(cx).is_none() {
                    remote::load(None, None, false, cx);
                }
                remote::serve_this_machine(connection, sessions, cx)
            });
            asked
        }

        /// Press the button, for real: the first thing the server is asked
        /// to do for it.
        fn opens(&mut self, asked: &Receiver<String>) -> String {
            self.starts(asked, |t| t.click(OPEN))
        }

        fn starts(&mut self, asked: &Receiver<String>, way: impl Fn(&mut Self)) -> String {
            self.clear_notes();
            self.cx.update(|_, cx| {
                if cx.has_global::<InertTestBackend>() {
                    cx.remove_global::<InertTestBackend>();
                }
            });
            std::thread::sleep(Duration::from_millis(100));
            let _ = asked.try_iter().count();
            way(self);
            let began = Instant::now();
            while began.elapsed() < Duration::from_secs(20) {
                self.cx.run_until_parked();
                if let Ok(asked) = asked.try_recv() {
                    return asked;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("the server was asked nothing");
        }

        /// The board of the agent in session `mine` in a pane of the other
        /// workspace, and what that server is asked.
        fn pane_elsewhere(&mut self, saved: &Path) -> (PaneId, Receiver<String>) {
            conversation(saved);
            let pane = self.saved_with_pane(saved);
            let asked = self.serve(vec![session("mine", Some(saved))]);
            self.run("mine");
            self.ws.update_in(&mut self.cx, |ws, window, cx| {
                ws.drop_pane_on_workspace(pane, 1, window, cx);
                ws.switch_workspace(0, window, cx);
            });
            (pane, asked)
        }

        fn show_pane(&mut self, pane: PaneId) {
            self.ws.update_in(&mut self.cx, |ws, window, cx| {
                ws.reveal_pane(pane, window, cx)
            });
            assert!(self.drawn(NOTE));
        }

        fn own_tab(&mut self) -> (usize, usize) {
            let agent = self.agent;
            self.ws.read_with(&self.cx, |ws, _| {
                let (space, index) = ws.pane_location(agent).unwrap();
                (space, ws.spaces[space].tabs[index].id)
            })
        }
    }

    macro_rules! isolated_test {
        ($(#[$doc:meta])* fn $name:ident($t:ident, $dir:ident, $saved:ident) $body:block) => {
            $(#[$doc])*
            #[gpui::test]
            fn $name(cx: &mut TestAppContext) {
                let name = stringify!($name);
                let of = "features::workspace::surface_pane::tests::one_agent::server::";
                if isolated_with_shell(&format!("{of}{name}"), false) {
                    return;
                }
                let $dir = crate::TestDir::new();
                let $saved = file(&$dir, "a.jsonl");
                let mut $t = start(cx);
                $body
            }
        };
    }

    isolated_test! {
        /// Its tab closed, the server keeps the agent for a while without
        /// listing it, and gives it to who asks for its file.
        fn it_asks_for_the_file_of_a_closed_tab(t, dir, saved) {
            let (pane, asked) = t.pane_elsewhere(&saved);
            t.another_tab();
            let (_, tab) = t.own_tab();
            t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_tab_by_id(tab, window, cx));
            t.show_pane(pane);
            assert_eq!(t.opens(&asked), format!("open  {}", saved.display()));
        }
    }

    isolated_test! {
        /// So it is with a session older than the last that had it: the app
        /// opens again without showing the pane, and the conversation opens in
        /// another tab and closes.
        fn it_asks_for_the_file_after_a_restart(t, dir, saved) {
            let (_, asked) = t.pane_elsewhere(&saved);
            t.another_tab();
            t.close(t.agent);
            t.restart(|saved| saved);
            let tab = t.open(&saved);
            t.session = t.agent_now();
            t.run("later");
            t.let_go();
            t.close(tab);
            t.ws.update_in(&mut t.cx, |ws, window, cx| ws.switch_workspace(1, window, cx));
            assert!(t.drawn(NOTE));
            assert_eq!(t.opens(&asked), format!("open  {}", saved.display()));
        }
    }

    isolated_test! {
        /// The conversation is loaded without the surface, its session goes on
        /// with another one, and its tab closes: that close stands.
        fn it_never_takes_the_session_that_went_on(t, dir, saved) {
            t.saved_with_pane(&saved);
            let asked = t.serve(vec![session("mine", Some(&saved))]);
            t.run("mine");
            t.session.update(&mut t.cx, |view, cx| view.turn_to(Some(saved.clone()), cx));
            t.show(json!({"id": "other", "version": 1, "kind": "checklist", "title": "Other",
                "inserted": true, "spec": {"items": ["First"]}}));
            let other = file(&dir, "b.jsonl");
            t.session.update(&mut t.cx, |view, cx| view.turn_to(Some(other), cx));
            t.close(t.agent);
            assert_eq!(t.opens(&asked), format!("open  {}", saved.display()));
            t.settle();
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(asked.try_iter().collect::<Vec<_>>(), Vec::<String>::new());
        }
    }

    isolated_test! {
        fn it_follows_one_left_running(t, dir, saved) {
            let (pane, asked) = t.pane_elsewhere(&saved);
            t.another_tab();
            let (space, tab) = t.own_tab();
            t.ws.update_in(&mut t.cx, |ws, window, cx| {
                ws.leave_tab_running(space, tab, window, cx)
            });
            t.show_pane(pane);
            assert_eq!(t.opens(&asked), "attach mine ");
        }
    }

    isolated_test! {
        fn it_follows_one_of_a_deleted_workspace(t, dir, saved) {
            let (pane, asked) = t.pane_elsewhere(&saved);
            t.ws.update_in(&mut t.cx, |ws, window, cx| ws.delete_workspace(0, window, cx));
            t.show_pane(pane);
            assert_eq!(t.opens(&asked), "attach mine ");
        }
    }

    isolated_test! {
        /// The server lists the conversation in a session no tab here ran.
        fn it_follows_the_session_listed_with_the_file(t, dir, saved) {
            t.saved_with_pane(&saved);
            let gone = session("mine", Some(&dir.0.join("b.jsonl")));
            let asked = t.serve(vec![gone, session("new", Some(&spelled(&saved)))]);
            t.run("mine");
            t.close(t.agent);
            assert_eq!(t.opens(&asked), "attach new ");
        }
    }

    isolated_test! {
        /// Reopen closed follows the closed tab's own session, as ever, and
        /// asks for the file when the server doesn't have that one.
        fn reopening_follows_the_tabs_own_session(t, dir, saved) {
            t.saved_with_pane(&saved);
            let asked = t.serve(vec![session("mine", Some(&saved))]);
            t.run("mine");
            t.close(t.agent);
            assert_eq!(t.starts(&asked, Test::reopen), "attach mine ");
            let tab = t.leaves()[0];
            t.close(tab);
            let asked = t.serve(vec![session("new", Some(&saved))]);
            assert_eq!(t.starts(&asked, Test::reopen), format!("open  {}", saved.display()));
        }
    }

    isolated_test! {
        /// With the server down, the tab that couldn't start comes forward
        /// and tries again, on its conversation.
        fn a_tab_that_could_not_start_tries_again(t, dir, saved) {
            use crate::features::remote::{MachineState, set_this_machine};

            t.saved_with_pane(&saved);
            t.close(t.agent);
            t.cx.executor().allow_parking();
            t.cx.update(|_, cx| {
                cx.remove_global::<InertTestBackend>();
                remote::load(None, None, false, cx);
                set_this_machine(MachineState::Refused("down.".into()), cx);
            });
            for _ in 0..3 {
                t.click(OPEN);
                let began = Instant::now();
                while !t.drawn("backend-restart") {
                    assert!(began.elapsed() < Duration::from_secs(20), "it never failed");
                    std::thread::sleep(Duration::from_millis(20));
                }
                assert_eq!(t.agents(), 1);
            }
            let asked = t.serve(Vec::new());
            assert_eq!(t.opens(&asked), format!("open  {}", saved.display()));
            assert_eq!(t.agents(), 1);
        }
    }

    isolated_test! {
        /// The session listed with it is in a tab that went on with another
        /// one, and the server doesn't say so yet.
        fn it_never_takes_the_session_of_another_tab(t, dir, saved) {
            t.saved_with_pane(&saved);
            let asked = t.serve(vec![session("mine", Some(&saved))]);
            t.run("mine");
            let other = file(&dir, "b.jsonl");
            t.session.update(&mut t.cx, |view, cx| view.turn_to(Some(other), cx));
            assert_eq!(t.opens(&asked), format!("open  {}", saved.display()));
        }
    }

    isolated_test! {
        /// Left running and opened from the sidebar, its tab doesn't know its
        /// file yet: it is that one all the same.
        fn it_shows_the_tab_that_follows_its_session(t, dir, saved) {
            t.saved_with_pane(&saved);
            t.run("mine");
            t.close(t.agent);
            let _asked = t.serve(vec![session("mine", Some(&saved))]);
            let pane = t.focused().unwrap();
            t.ws.update_in(&mut t.cx, |ws, window, cx| {
                let cwd = ws.root();
                let view = cx.new(|cx| {
                    SessionView::new_served(cwd.clone(), "mine".into(), None, window, cx)
                });
                let tab = ws.agent_pane(view, cwd, None, window, cx);
                ws.push_pane_tab(tab, window, cx);
            });
            let tab = t.focused();
            t.show_pane(pane);
            t.click(OPEN);
            assert_eq!((t.focused(), t.agents()), (tab, 1));
        }
    }

    impl Test {
        /// The conversation is chosen in Sessions, from the Command center.
        fn choose(&mut self, saved: &Path) {
            self.ws.update_in(&mut self.cx, |ws, window, cx| {
                ws.show_command_center(window, cx);
                ws.open_conversation(saved.into(), ws.root(), window, cx)
            });
            self.settle();
        }
    }

    isolated_test! {
        /// Chosen in Sessions, the conversation of a tab that knows only its
        /// session shows that tab.
        fn sessions_shows_the_tab_that_follows_its_session(t, dir, saved) {
            t.saved_with_pane(&saved);
            t.run("mine");
            t.close(t.agent);
            let _asked = t.serve(vec![session("mine", Some(&saved))]);
            t.ws.update_in(&mut t.cx, |ws, window, cx| {
                let cwd = ws.root();
                let view = cx.new(|cx| {
                    SessionView::new_served(cwd.clone(), "mine".into(), None, window, cx)
                });
                let tab = ws.agent_pane(view, cwd, None, window, cx);
                ws.push_pane_tab(tab, window, cx);
            });
            let tab = t.focused();
            t.choose(&saved);
            assert_eq!((t.focused(), t.agents()), (tab, 1));
        }
    }

    isolated_test! {
        /// And that of a tab that couldn't start tries that one again.
        fn sessions_tries_again_the_tab_that_could_not_start(t, dir, saved) {
            use crate::features::remote::{MachineState, set_this_machine};

            t.saved_with_pane(&saved);
            t.close(t.agent);
            t.cx.executor().allow_parking();
            t.cx.update(|_, cx| {
                cx.remove_global::<InertTestBackend>();
                remote::load(None, None, false, cx);
                set_this_machine(MachineState::Refused("down.".into()), cx);
            });
            t.click(OPEN);
            let began = Instant::now();
            while !t.drawn("backend-restart") {
                assert!(began.elapsed() < Duration::from_secs(20), "it never failed");
                std::thread::sleep(Duration::from_millis(20));
            }
            let asked = t.serve(Vec::new());
            let chosen = t.starts(&asked, |t| t.choose(&saved));
            assert_eq!(chosen, format!("open  {}", saved.display()));
            assert_eq!(t.agents(), 1);
        }
    }

    isolated_test! {
        /// A canvas's agent is followed as well, in the canvas.
        fn a_canvas_follows_its_agent(t, dir, saved) {
            let (canvas, _) = t.canvas(&dir, &saved);
            t.session = t.agent_of(canvas);
            t.run("mine");
            t.let_go();
            t.restart(|saved| saved);
            let asked = t.serve(vec![session("mine", Some(&saved))]);
            assert_eq!(t.opens(&asked), "attach mine ");
        }
    }
}
