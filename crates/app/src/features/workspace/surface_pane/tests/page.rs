//! An agent's page (`html`) in a pane and in a window of its own. A headless
//! window has no web view: what is tested is the one that would be placed
//! there: which one, in which window, and whether it shows.

use gpui_kit::component::notification::Notification;
use gpui_kit::{AnyWindowHandle, WindowId, point};

use super::super::ClosePane;
use super::*;
use crate::features::browser::{WebSurface, set_card_layout};
use crate::features::genui::{DiagramEvent, HtmlView};

const PAGE: &str = "genui-html-page";
const OPENED: &str = "genui-html-collapse";
/// The window's tool isn't offered where a page can't change windows.
const WINDOWS: bool = cfg!(not(target_os = "linux"));

fn page(version: u64, html: &str) -> Value {
    json!({"id": "plan", "version": version, "kind": "html", "title": "Page",
        "inserted": version == 1, "spec": {"html": html}})
}

/// The view that would show the page, from when it was made on.
struct Live(gpui_kit::Entity<WebSurface>);

impl Live {
    /// Drawn in `window`, whether it shows there, and how often it was made.
    fn at(&self, t: &mut Test) -> (Option<WindowId>, bool, usize) {
        t.settle();
        self.0.read_with(&t.cx, |page, _| {
            let placed = page.placements.as_ref().unwrap().get().1;
            let shows = placed && !page.is_covered();
            (page.window(), shows, page.stand_in.0)
        })
    }

    fn shows(&self, t: &mut Test) -> bool {
        self.at(t).1
    }
}

impl Test {
    fn html(&self) -> gpui_kit::Entity<HtmlView> {
        self.session
            .read_with(&self.cx, |view, _| view.surface_page("plan"))
    }

    /// The page that runs, with a stand-in for its web view.
    fn live(&mut self) -> Live {
        let (page, _) = self.running().expect("a page that runs");
        page.update(&mut self.cx, |page, cx| {
            page.stand_in();
            cx.notify();
        });
        self.settle();
        Live(page)
    }

    fn running(&self) -> Option<(gpui_kit::Entity<WebSurface>, u64)> {
        self.html().read_with(&self.cx, |view, _| view.running())
    }

    /// Whether `live` runs, loaded once.
    fn never_reloaded(&self, live: &Live) -> bool {
        self.running() == Some((live.0.clone(), 1))
    }

    fn asks(&mut self, event: DiagramEvent) {
        self.html().update(&mut self.cx, |_, cx| cx.emit(event));
        self.settle();
    }

    fn says(&mut self, message: &str) {
        self.html()
            .update(&mut self.cx, |view, cx| view.hear(message, cx));
        self.settle();
    }

    fn main(&mut self) -> AnyWindowHandle {
        self.cx.update(|window, _| window.window_handle())
    }
}

/// An agent whose page is open in place of the conversation.
fn opened(cx: &mut TestAppContext) -> (Test, Live) {
    let mut t = start(cx);
    t.show(page(1, "<p>hi</p>"));
    t.asks(DiagramEvent::Expand);
    let live = t.live();
    let main = t.main().window_id();
    assert_eq!(live.at(&mut t), (Some(main), true, 1));
    (t, live)
}

/// The page itself goes to the pane and comes back, never loaded again, by
/// every way; from its card, it is only a card again.
#[gpui::test]
fn a_page_goes_to_a_pane_and_back_as_it_runs(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    let main = t.main().window_id();
    for back in [HERE, BACK, "close"] {
        let expanded = t.cx.debug_bounds(PAGE).unwrap();
        t.click(PANE);
        let pane = t.pane();
        assert_eq!(t.leaves(), [t.agent, pane]);
        assert_eq!(t.focused(), Some(pane));
        let here = t.cx.debug_bounds(HERE).expect("where it went");
        assert!(t.cx.debug_bounds(PAGE).unwrap().left() > here.right());
        assert!(!t.drawn("genui-pin") && !t.drawn(OPENED) && !t.drawn(PANE));
        assert_eq!(t.drawn(WINDOW), WINDOWS);
        assert_eq!(live.at(&mut t), (Some(main), true, 1), "{back}");
        match back {
            "close" => t.close(pane),
            tool => t.click(tool),
        }
        assert_eq!((t.leaves(), t.panes()), (vec![t.agent], 1));
        assert_eq!(t.cx.debug_bounds(PAGE), Some(expanded), "{back}");
        assert_eq!(live.at(&mut t), (Some(main), true, 1), "{back}");
        assert!(t.never_reloaded(&live), "{back}");
    }
    t.click(OPENED);
    t.cx.executor().advance_clock(Duration::from_secs(1));
    assert!(t.running().is_none(), "collapsed as always");
    t.click(PANE);
    let live = t.live();
    assert!(live.shows(&mut t));
    t.click(BACK);
    t.cx.executor().advance_clock(Duration::from_secs(1));
    assert!(!t.drawn(PAGE) && t.drawn(PANE));
    assert!(t.running().is_none());
}

/// Away from the conversation the page has all the room of its place, over
/// the conversation the height it prefers: its spec's, then what it says.
#[gpui::test]
fn a_page_fills_the_place_it_is_in(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let mut tall = page(1, "<p>hi</p>");
    tall["spec"]["height"] = json!(420);
    t.show(tall);
    t.asks(DiagramEvent::Expand);
    t.live();
    let height = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        f32::from(cx.debug_bounds(PAGE).unwrap().size.height)
    };
    for preferred in [420., 300.] {
        assert_eq!(height(&mut t.cx), preferred);
        t.click(PANE);
        let place = t.cx.debug_bounds("workspace-sibling-pane").unwrap();
        let filled = height(&mut t.cx);
        // But for its header and its footer.
        assert!(filled > f32::from(place.size.height) - 110., "{filled}");
        if WINDOWS {
            t.click(WINDOW);
            assert!(height(&mut t.own_window()) > 680. - 150.);
            t.click(HERE);
        } else {
            t.click(BACK);
        }
        t.says(
            r#"{"jsonrpc":"2.0","method":"ui/notifications/size-changed","params":{"height":300}}"#,
        );
    }
    // Said away from the conversation, it is for when it is back.
    t.click(PANE);
    let filled = height(&mut t.cx);
    t.says(r#"{"jsonrpc":"2.0","method":"ui/notifications/size-changed","params":{"height":200}}"#);
    assert_eq!(height(&mut t.cx), filled);
    t.click(BACK);
    assert_eq!(height(&mut t.cx), 200.);
}

/// Whatever is over the pane hides the page, which would be drawn above it,
/// and so does its tab going behind; it shows again after.
#[gpui::test]
fn the_page_hides_under_what_covers_its_pane(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    t.click(PANE);
    let pane = t.pane();
    let agent = t.agent;
    type Do = Box<dyn Fn(&mut Test)>;
    let ws = |act: fn(
        &mut Workspace,
        PaneId,
        PaneId,
        &mut gpui_kit::Window,
        &mut gpui_kit::Context<Workspace>,
    )| {
        Box::new(move |t: &mut Test| {
            t.ws.update_in(&mut t.cx, |ws, window, cx| act(ws, pane, agent, window, cx))
        }) as Do
    };
    let popover = |open: bool| {
        Box::new(move |t: &mut Test| {
            t.cx.update(|window, cx| {
                crate::features::browser::popover_open("test", open, window, cx)
            })
        }) as Do
    };
    let covers: Vec<(&str, Do, Do)> = vec![
        (
            "a screen",
            ws(|ws, _, _, w, cx| ws.open_docs(w, cx)),
            ws(|ws, _, _, w, cx| ws.close_overlay(w, cx)),
        ),
        (
            "the palette",
            ws(|ws, _, _, w, cx| ws.open_palette(crate::features::palette::Category::All, w, cx)),
            ws(|ws, _, _, w, cx| ws.close_overlay(w, cx)),
        ),
        (
            "a dialog",
            Box::new(|t| {
                t.cx.update(|window, cx| {
                    window.open_alert_dialog(cx, |alert, _, _| alert.title("Over it"));
                })
            }),
            Box::new(|t| {
                t.cx.update(|window, cx| {
                    window.close_dialog(cx);
                })
            }),
        ),
        (
            "a notice",
            Box::new(|t| {
                t.cx.update(|window, cx| {
                    window.push_notification(Notification::warning("Over it").autohide(false), cx)
                })
            }),
            Box::new(|t| t.clear_notes()),
        ),
        ("a menu", popover(true), popover(false)),
        (
            "the other pane zoomed",
            ws(|ws, _, agent, w, cx| {
                ws.focus_pane(agent, w, cx);
                ws.toggle_pane_zoom(w, cx)
            }),
            ws(|ws, _, _, w, cx| ws.toggle_pane_zoom(w, cx)),
        ),
        (
            "another tab",
            ws(|ws, _, _, w, cx| ws.open_agent_tab(ws.root(), w, cx)),
            ws(|ws, _, _, w, cx| ws.activate(0, w, cx)),
        ),
        (
            "another workspace",
            ws(|ws, _, _, w, cx| ws.switch_workspace(1, w, cx)),
            ws(|ws, _, _, w, cx| ws.switch_workspace(0, w, cx)),
        ),
    ];
    for (what, cover, uncover) in covers {
        assert!(live.shows(&mut t), "before {what}");
        cover(&mut t);
        assert!(!live.shows(&mut t), "under {what}");
        uncover(&mut t);
        assert!(live.shows(&mut t), "after {what}");
    }
    // Zoomed itself, and in a tab of its own, it goes on.
    let half = t.cx.debug_bounds(PAGE).unwrap().size.width;
    ws(|ws, pane, _, w, cx| {
        ws.focus_pane(pane, w, cx);
        ws.toggle_pane_zoom(w, cx)
    })(&mut t);
    assert!(live.shows(&mut t));
    assert!(t.cx.debug_bounds(PAGE).unwrap().size.width > half);
    ws(|ws, pane, _, w, cx| {
        ws.toggle_pane_zoom(w, cx);
        ws.move_pane_to_new_tab(pane, None, w, cx)
    })(&mut t);
    assert!(live.shows(&mut t));
    ws(|ws, _, agent, w, cx| ws.reveal_pane(agent, w, cx))(&mut t);
    assert!(!live.shows(&mut t), "its tab is behind");
    ws(|ws, pane, _, w, cx| ws.reveal_pane(pane, w, cx))(&mut t);
    assert!(live.shows(&mut t) && t.never_reloaded(&live));
}

/// What the page's own header opens over it hides it: a tool's name, the
/// Export menu. So does a card floating over the pane.
#[gpui::test]
fn the_page_hides_under_its_tools_and_a_card(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    t.click(PANE);
    t.clear_notes();
    let away = |t: &mut Test| {
        t.cx.simulate_mouse_move(point(px(0.), px(0.)), None, Modifiers::none());
        t.cx.executor().advance_clock(Duration::from_secs(2));
    };
    away(&mut t);
    assert!(live.shows(&mut t));
    for tool in [BACK, "genui-export"] {
        let at = t.cx.debug_bounds(tool).unwrap().center();
        t.cx.simulate_mouse_move(at, None, Modifiers::none());
        t.cx.executor().advance_clock(Duration::from_secs(2));
        assert!(!live.shows(&mut t), "under the name of {tool}");
        away(&mut t);
        assert!(live.shows(&mut t), "after the name of {tool}");
    }
    let at = t.cx.debug_bounds("genui-export").unwrap().center();
    t.cx.simulate_click(at, Modifiers::none());
    away(&mut t);
    assert!(!live.shows(&mut t), "under the menu");
    t.cx.simulate_keystrokes("escape");
    assert!(live.shows(&mut t), "the menu is closed");
    // Open, it goes with its tab: nothing closes it.
    t.cx.simulate_click(at, Modifiers::none());
    assert!(!live.shows(&mut t));
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_agent_tab(ws.root(), window, cx)
    });
    t.settle();
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.activate(0, window, cx));
    away(&mut t);
    assert!(live.shows(&mut t), "no menu came back");

    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        let floating = gentle_core::browser::CardLayout {
            docked: false,
            ..Default::default()
        };
        set_card_layout(floating, false, cx);
        ws.open_web("about:blank#over".into(), None, true, window, cx);
    });
    assert!(!live.shows(&mut t), "under a card");
    t.ws.update(&mut t.cx, |ws, cx| {
        ws.stages.clear();
        cx.notify();
    });
    assert!(live.shows(&mut t) && t.never_reloaded(&live));
}

/// Its keys: Esc leaves it where it is, the page's own request to close
/// brings it back, and closing a pane is about the one being typed in.
#[gpui::test]
fn the_keys_of_a_page_in_a_pane(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    t.click(PANE);
    let pane = t.pane();
    t.says(r#"{"gentle":"escape"}"#);
    assert!(t.pane() == pane && t.never_reloaded(&live));
    // A click in the page is unknown to GPUI, whose keyboard stays put.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.focus_pane(t.agent, window, cx)
    });
    live.0.update(&mut t.cx, |page, _| page.stand_in.2 = true);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.on_close_pane(&ClosePane, window, cx)
    });
    assert_eq!(t.leaves(), [t.agent]);
    assert!(t.never_reloaded(&live));

    live.0.update(&mut t.cx, |page, _| page.stand_in.2 = false);
    t.click(PANE);
    t.says(r#"{"jsonrpc":"2.0","method":"ui/notifications/request-teardown"}"#);
    assert_eq!(t.leaves(), [t.agent]);
}

/// A new page from the agent loads where the old one was, and its close takes
/// both away. In a narrow pane every tool stays.
#[gpui::test]
fn the_page_in_a_pane_follows_the_agent(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    t.click(PANE);
    let pane = t.pane();
    t.show(page(2, "<p>new</p>"));
    assert_eq!(t.running(), Some((live.0.clone(), 2)));
    assert!(live.shows(&mut t) && t.pane() == pane);
    for (width, rem) in [(700., 16.), (700., 24.), (1500., 12.8)] {
        t.cx.simulate_resize(size(px(width), px(900.)));
        t.cx.update(|window, _| window.set_rem_size(px(rem)));
        t.settle();
        let inside = t.cx.debug_bounds(PAGE).unwrap();
        assert!(inside.size.width > px(50.) && inside.size.height > px(50.));
        for tool in ["genui-export", BACK] {
            let tool = t.cx.debug_bounds(tool).expect(tool);
            assert!(tool.right() <= inside.right() + px(8.), "{width} at {rem}");
        }
    }
    t.show(closed(3));
    assert_eq!(t.panes(), 1);
}

/// After a restart the pane waits for its conversation and loads the page
/// again; Reopen closed does too.
#[gpui::test]
fn a_page_in_a_pane_is_back_after_a_restart(cx: &mut TestAppContext) {
    if isolated(
        "features::workspace::surface_pane::tests::page::a_page_in_a_pane_is_back_after_a_restart",
    ) {
        return;
    }
    let dir = crate::TestDir::new();
    let saved = file(&dir, "a.jsonl");
    conversation_with(&saved, page(1, "<p>hi</p>"));
    let mut t = start(cx);
    t.session
        .update(&mut t.cx, |view, cx| view.saved_in(Some(saved.clone()), cx));
    t.show(page(1, "<p>hi</p>"));
    t.click(PANE);
    t.restart(|saved| saved);
    let pane = t.pane();
    assert!(t.drawn(NOTE) && !t.drawn(PAGE));
    t.load();
    assert!(t.drawn(PAGE) && !t.drawn(NOTE) && t.drawn(HERE));
    let live = t.live();
    assert!(live.shows(&mut t));

    t.close(pane);
    assert!(!t.drawn(PAGE));
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.reopen_closed(window, cx));
    assert!(t.drawn(PAGE) && t.drawn(HERE) && t.panes() == 2);
}

/// The page itself changes windows, and is back in the main one before its
/// own goes, however that one is closed.
#[gpui::test]
fn a_page_goes_to_its_window_and_back_as_it_runs(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    if !WINDOWS {
        assert!(!t.drawn(WINDOW) && t.drawn(PANE));
        return;
    }
    let main = t.main().window_id();
    let left = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let (seen, watched) = (left.clone(), live.0.clone());
    t.cx.update(|_, cx| {
        cx.on_window_closed(move |cx, _| seen.borrow_mut().push(watched.read(cx).window()))
            .detach()
    });
    for back in ["tool", "here", "the system", "keys", "pane"] {
        t.click(WINDOW);
        let mut own = t.own_window();
        let id = own.update(|window, _| window.window_handle().window_id());
        assert_eq!(live.at(&mut t), (Some(id), true, 1), "to it, then {back}");
        assert_eq!(own.window_title().as_deref(), Some("Page"));
        assert!(t.drawn(HERE) && !t.drawn(PAGE));
        match back {
            "tool" => {
                let at = own.debug_bounds(BACK).unwrap().center();
                own.simulate_click(at, Modifiers::none());
            }
            "here" => t.click(HERE),
            "the system" => assert!(!own.simulate_close(), "closed once the page is home"),
            // With the keyboard on nothing in particular.
            "keys" => own.dispatch_action(ClosePane),
            _ => {
                let at = own.debug_bounds(PANE).unwrap().center();
                own.simulate_click(at, Modifiers::none());
            }
        }
        assert_eq!(t.windows(), 1, "{back}");
        assert_eq!(
            left.borrow_mut().pop(),
            Some(Some(main)),
            "home before, by {back}"
        );
        assert_eq!(live.at(&mut t), (Some(main), true, 1), "{back}");
        assert_eq!(t.panes(), if back == "pane" { 2 } else { 1 });
        assert!(t.drawn(PAGE) && t.never_reloaded(&live), "{back}");
    }
}

/// A page that can't be moved is made again where it goes, each way.
#[gpui::test]
fn a_page_that_cannot_move_is_made_again(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    if !WINDOWS {
        return;
    }
    live.0.update(&mut t.cx, |page, _| page.stand_in.1 = true);
    let main = t.main().window_id();
    t.click(WINDOW);
    let mut own = t.own_window();
    let id = own.update(|window, _| window.window_handle().window_id());
    assert_eq!(live.at(&mut t), (Some(id), true, 2));
    own.simulate_close();
    assert_eq!(live.at(&mut t), (Some(main), true, 3));
}

/// In its window a notice hides the page, and nothing of the main window
/// does; Esc leaves the window open, and it goes with its conversation.
#[gpui::test]
fn the_page_in_its_window(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    if !WINDOWS {
        return;
    }
    t.click(WINDOW);
    let mut own = t.own_window();
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.open_docs(window, cx));
    assert!(live.shows(&mut t), "the main window's screen isn't over it");
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_overlay(window, cx));
    own.update(|window, cx| {
        window.push_notification(Notification::warning("Over it").autohide(false), cx)
    });
    own.run_until_parked();
    assert!(!live.shows(&mut t));
    own.update(|window, cx| window.clear_notifications(cx));
    own.executor().advance_clock(Duration::from_secs(1));
    own.run_until_parked();
    assert!(live.shows(&mut t));
    t.says(r#"{"gentle":"escape"}"#);
    assert_eq!(t.windows(), 2);
    t.session
        .update(&mut t.cx, |view, cx| view.turn_to(None, cx));
    t.show(board(1));
    assert_eq!(t.windows(), 1);
}
