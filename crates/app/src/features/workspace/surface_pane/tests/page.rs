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

/// Another surface of the conversation, a board.
fn other(version: u64) -> Value {
    let mut other = board(version);
    other["id"] = json!("other");
    other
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

    fn rests(&self, t: &Test) -> bool {
        self.0.read_with(&t.cx, |page, _| page.resting)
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
        self.surface_event("plan", event);
    }

    fn page(&self, id: &str) -> gpui_kit::Entity<HtmlView> {
        self.session
            .read_with(&self.cx, |view, _| view.surface_page(id))
    }

    /// `event` from the surface `id`, of any kind.
    fn surface_event(&mut self, id: &str, event: DiagramEvent) {
        self.session
            .update(&mut self.cx, |view, cx| view.surface_event(id, event, cx));
        self.settle();
    }

    /// Longer than a page has to say goodbye.
    fn wait(&mut self) {
        self.settle();
        self.cx.executor().advance_clock(Duration::from_secs(1));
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
/// every way; from its card, it is only a card again, and goes on unseen.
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
    t.click(PANE);
    assert_eq!(live.at(&mut t), (Some(main), true, 1));
    t.click(BACK);
    t.wait();
    assert!(!t.drawn(PAGE) && t.drawn(PANE));
    assert!(t.never_reloaded(&live) && !live.shows(&mut t));
}

/// Collapsed by any way, the page is hidden and silent, and opens again as it
/// was left: from its card, in a pane, after its window.
#[gpui::test]
fn a_collapsed_page_goes_on_as_it_was_left(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    for back in ["the tool", "Esc in the page", "Esc", "a pin"] {
        match back {
            "the tool" => t.click(OPENED),
            "Esc in the page" => t.says(r#"{"gentle":"escape"}"#),
            "Esc" => t.session.update_in(&mut t.cx, |view, window, cx| {
                let composer = gpui_kit::Focusable::focus_handle(&view.composer(), cx);
                window.focus(&composer, cx);
                window.dispatch_action(Box::new(crate::features::session::Abort), cx);
            }),
            _ => t.asks(DiagramEvent::Pin(true)),
        }
        t.wait();
        assert!(!t.drawn(OPENED), "{back}");
        assert!(!live.shows(&mut t) && live.rests(&t), "{back}");
        // Esc there is nobody's.
        t.says(r#"{"gentle":"escape"}"#);
        // What it is given meanwhile reaches it.
        t.asks(DiagramEvent::Expand);
        assert!(live.shows(&mut t) && !live.rests(&t), "{back}");
        assert!(t.never_reloaded(&live), "{back}");
    }
    t.asks(DiagramEvent::Pin(false));
    t.click(OPENED);
    if WINDOWS {
        t.click(WINDOW);
        assert!(live.shows(&mut t) && !live.rests(&t));
        t.click(HERE);
        t.wait();
        let main = t.main().window_id();
        assert_eq!(live.at(&mut t), (Some(main), false, 1));
        t.asks(DiagramEvent::Expand);
        assert_eq!(live.at(&mut t), (Some(main), true, 1));
        assert!(t.never_reloaded(&live));
    }
}

/// What ends a page kept out of sight: the agent's close or another html, the
/// page asking for it, its conversation or its tab going. New data doesn't.
#[gpui::test]
fn what_ends_a_page_kept_out_of_sight(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    t.click(OPENED);
    let mut data = page(2, "<p>hi</p>");
    data["spec"]["data"] = json!({"rows": 2});
    t.show(data);
    t.wait();
    assert!(t.never_reloaded(&live), "new data reaches it");
    t.show(page(3, "<p>new</p>"));
    t.wait();
    assert!(t.running().is_none(), "another html");

    let again = |t: &mut Test| {
        t.asks(DiagramEvent::Expand);
        let live = t.live();
        t.click(OPENED);
        t.wait();
        assert!(t.running().is_some() && live.rests(t));
        live
    };
    let live = again(&mut t);
    let close = r#"{"jsonrpc":"2.0","method":"ui/notifications/request-teardown"}"#;
    // Not another surface's place.
    t.show(other(1));
    t.surface_event("other", DiagramEvent::Expand);
    t.says(close);
    t.wait();
    assert!(t.running().is_none(), "it asked, out of sight");
    assert!(
        t.drawn("genui-card-one") && !t.drawn(HERE),
        "the other stays"
    );
    drop(live);
    t.surface_event("other", DiagramEvent::Collapse);
    t.asks(DiagramEvent::Expand);
    t.says(close);
    t.wait();
    assert!(t.running().is_none() && !t.drawn(OPENED), "it asked, open");

    let gone = again(&mut t).0.downgrade();
    t.show(closed(4));
    assert!(gone.upgrade().is_none(), "the agent closed it");
    t.show(page(1, "<p>hi</p>"));

    again(&mut t);
    let html = t.html();
    t.session
        .update(&mut t.cx, |view, cx| view.turn_to(None, cx));
    t.show(page(1, "<p>hi</p>"));
    t.wait();
    assert!(html.read_with(&t.cx, |page, _| page.running().is_none()));

    again(&mut t);
    let html = t.html();
    let agent = t.agent;
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_agent_tab(ws.root(), window, cx);
        ws.close_pane(agent, window, cx)
    });
    t.wait();
    assert!(html.read_with(&t.cx, |page, _| page.running().is_none()));
}

/// Three pages at most are kept out of sight, whatever their tabs: the one
/// left first goes, and opens again from the start.
#[gpui::test]
fn the_page_left_first_makes_room_for_the_fourth(cx: &mut TestAppContext) {
    const IDS: [&str; 4] = ["a", "b", "c", "d"];
    let mut t = start(cx);
    for id in IDS {
        let mut shown = page(1, "<p>hi</p>");
        shown["id"] = json!(id);
        t.show(shown);
    }
    let run = |t: &mut Test| {
        t.wait();
        IDS.map(|id| {
            t.page(id)
                .read_with(&t.cx, |page, _| page.running().is_some())
        })
    };
    // From one to the next, and back to the first.
    for id in ["a", "b", "c", "a"] {
        t.surface_event(id, DiagramEvent::Expand);
    }
    assert_eq!(run(&mut t), [true, true, true, false]);
    // Open, it doesn't count.
    t.surface_event("d", DiagramEvent::Expand);
    assert_eq!(run(&mut t), [true; 4]);
    t.surface_event("d", DiagramEvent::Collapse);
    assert_eq!(run(&mut t), [true, false, true, true]);
    t.surface_event("b", DiagramEvent::Expand);
    let (_, loads) = t
        .page("b")
        .read_with(&t.cx, |page, _| page.running())
        .unwrap();
    assert_eq!(loads, 2, "from the start");
}

/// Out of sight a page is heard as one in a tab behind is: what it says goes
/// to its agent, and a link still waits for the person.
#[gpui::test]
fn a_page_out_of_sight_is_heard_as_one_behind(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    let sent = std::rc::Rc::new(std::cell::Cell::new((0, 0)));
    let (html, count) = (t.html(), sent.clone());
    t.cx.update(|_, cx| {
        cx.subscribe(&html, move |_, event: &DiagramEvent, _| {
            let (said, opened) = count.get();
            match event {
                DiagramEvent::Send(_) => count.set((said + 1, opened)),
                DiagramEvent::OpenWeb(_) => count.set((said, opened + 1)),
                _ => {}
            }
        })
        .detach()
    });
    t.click(OPENED);
    t.says(
        r#"{"jsonrpc":"2.0","id":1,"method":"ui/message","params":{"role":"user","content":[{"type":"text","text":"hi"}]}}"#,
    );
    t.says(r#"{"jsonrpc":"2.0","id":2,"method":"ui/open-link","params":{"url":"https://example.com"}}"#);
    assert_eq!(sent.get(), (1, 0));
    t.asks(DiagramEvent::Expand);
    assert!(!live.shows(&mut t), "the question is in its place");
    assert!(t.never_reloaded(&live));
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
    // A notice floats over it. On Windows the page it touches hides.
    #[cfg(not(windows))]
    {
        t.cx.update(|window, cx| {
            window.push_notification(Notification::warning("Over it").autohide(false), cx)
        });
        assert!(live.shows(&mut t), "under a notice");
        t.clear_notes();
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

fn away(t: &mut Test) {
    t.cx.simulate_mouse_move(point(px(0.), px(0.)), None, Modifiers::none());
    t.cx.executor().advance_clock(Duration::from_secs(2));
}

/// The name of each tool of the header is read whole, off the page, which
/// goes on showing: expanded, in a pane and in its window, at any size.
#[gpui::test]
fn the_names_of_its_tools_are_read_beside_the_page(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    t.clear_notes();
    let mut places = vec![
        ("", vec!["genui-pin", "genui-export", PANE, OPENED]),
        (PANE, vec!["genui-export", BACK]),
    ];
    if WINDOWS {
        places[0].1.push(WINDOW);
        places[1].1.push(WINDOW);
        places.push((WINDOW, vec!["genui-export", PANE, BACK]));
    }
    for (place, tools) in places {
        if !place.is_empty() {
            t.click(place);
        }
        let mut at = match place {
            WINDOW => t.own_window(),
            _ => VisualTestContext::from_window(t.main(), &t.cx),
        };
        for (tool, rem) in tools.iter().flat_map(|tool| [(tool, 24.), (tool, 16.)]) {
            at.update(|window, _| window.set_rem_size(px(rem)));
            t.settle();
            at.run_until_parked();
            let bounds = at.debug_bounds(tool).expect(tool);
            at.simulate_mouse_move(bounds.center(), None, Modifiers::none());
            at.executor().advance_clock(Duration::from_secs(2));
            let what = format!("{tool} at {rem} after {place:?}");
            assert!(live.shows(&mut t), "{what}");
            let html = t.html();
            let name = html.read_with(&t.cx, |page, _| page.tool_name());
            let name = name.unwrap_or_else(|| panic!("the name of {what}"));
            let page = html.read_with(&t.cx, |page, _| page.page_bounds()).unwrap();
            let window = at.update(|window, _| window.viewport_size());
            assert!(
                !name.intersects(&page) && !name.intersects(&bounds),
                "{what}"
            );
            assert!(name.left() >= px(0.) && name.top() >= px(0.), "{what}");
            assert!(name.right() <= window.width && name.bottom() <= window.height);
            at.simulate_mouse_move(page.center(), None, Modifiers::none());
            at.executor().advance_clock(Duration::from_secs(2));
            t.settle();
            assert!(html.read_with(&t.cx, |page, _| page.tool_name().is_none()));
        }
    }
}

/// The Export menu of another surface, in the conversation beside it, opens
/// over the page: it hides until the menu closes, or goes with its card.
#[gpui::test]
fn the_page_hides_under_the_menus_beside_it(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    t.click(PANE);
    t.show(other(1));
    away(&mut t);
    assert!(live.shows(&mut t));
    // Of the two Export tools, the one beside the only Pin.
    let pin = t.cx.debug_bounds("genui-pin").unwrap();
    let export = point(pin.right() + pin.size.width / 2. + px(2.), pin.center().y);
    for close in ["Esc", "its card goes"] {
        t.cx.simulate_click(export, Modifiers::none());
        assert!(!live.shows(&mut t), "open, then {close}");
        match close {
            "Esc" => t.cx.simulate_keystrokes("escape"),
            _ => {
                let mut gone = closed(2);
                gone["id"] = json!("other");
                t.show(gone);
            }
        }
        assert!(live.shows(&mut t), "{close}");
    }
    // The conversation's own: the model picker, over a page in either place.
    for place in ["a pane", "expanded"] {
        for open in [true, false] {
            t.session.update_in(&mut t.cx, |view, window, cx| {
                view.set_model_picker(open, window, cx)
            });
            assert_eq!(live.shows(&mut t), !open, "{place}");
        }
        if place == "a pane" {
            t.click(BACK);
        }
    }
    assert!(t.never_reloaded(&live));
}

/// The Export menu of the page's own header hides it, and so does a card
/// floating over the pane.
#[gpui::test]
fn the_page_hides_under_its_menu_and_a_card(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    t.clear_notes();
    let at = t.cx.debug_bounds("genui-export").unwrap().center();
    t.cx.simulate_click(at, Modifiers::none());
    away(&mut t);
    assert!(!live.shows(&mut t), "under the menu, expanded");
    t.cx.simulate_keystrokes("escape");
    assert!(live.shows(&mut t), "the menu is closed");
    t.click(PANE);
    away(&mut t);
    assert!(live.shows(&mut t));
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

/// Its pane itself can be what is in the window (the library's Open in a
/// window), and lets go of the page before that window closes: the page is
/// home by then too, by every way.
#[gpui::test]
fn a_page_in_a_window_with_its_pane_is_home_before_it_goes(cx: &mut TestAppContext) {
    let (mut t, live) = opened(cx);
    if !WINDOWS {
        return;
    }
    let main = t.main().window_id();
    let left = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let (seen, watched) = (left.clone(), live.0.clone());
    t.cx.update(|_, cx| {
        cx.on_window_closed(move |cx, _| seen.borrow_mut().push(watched.read(cx).window()))
            .detach()
    });
    let ways = ["tool", "here", "the system", "keys"];
    // In front too, as the window a person closes is: the system names it as
    // that for a moment after it is gone. To a pane last: it stays there.
    let behind = ways.map(|back| (back, false)).into_iter();
    let ways = behind.chain(ways.map(|back| (back, true)));
    for (back, front) in ways.chain([("pane", true)]) {
        t.click(PANE);
        let pane = t.pane();
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            let view = ws.surface_pane(pane).unwrap();
            ws.surface_to_window(&view, window, cx)
        });
        let mut own = t.own_window();
        let id = own.update(|window, _| window.window_handle().window_id());
        assert_eq!(live.at(&mut t), (Some(id), true, 1), "to it, then {back}");
        if front {
            own.update(|window, _| window.activate_window());
            own.run_until_parked();
        }
        match back {
            "tool" => {
                let at = own.debug_bounds(BACK).unwrap().center();
                own.simulate_click(at, Modifiers::none());
            }
            "here" => t.click(HERE),
            "the system" => assert!(!own.simulate_close(), "closed once the page is home"),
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
    #[cfg(not(windows))]
    assert!(live.shows(&mut t), "under a notice of its window");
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
