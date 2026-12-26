//! A Mermaid diagram as a surface: the real [`PanelView`] in a headless
//! window, looked at with the pointer and the keyboard.

use gentle_core::genui::export::Format;
use gpui_kit::{
    Bounds, Entity, Modifiers, PinchEvent, Pixels, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, px, size,
};

use super::super::panel::{Body, PanelView};
use super::super::share;
use super::Seen;
use super::panels::{Host, bounds, click, drag, host};
use crate::features::files::{DiagramRenderer, DiagramRendererState as Renderer};
use crate::shared::{language, themes};

const SOURCE: &str = "pie title Pets\n \"Dogs\": 3\n";
const PICTURE: &str = "mermaid-picture";

/// The diagram as in a pane of `room`, drawn.
fn diagram(cx: &mut TestAppContext, room: (f32, f32)) -> (Entity<Host>, &mut VisualTestContext) {
    diagram_of(SOURCE, cx, room)
}

fn diagram_of<'a>(
    source: &str,
    cx: &'a mut TestAppContext,
    room: (f32, f32),
) -> (Entity<Host>, &'a mut VisualTestContext) {
    cx.update(Renderer::use_for_test);
    let (host, cx) = host(cx, |cx| {
        let mut view = PanelView::mermaid("app:mermaid:a:1".into(), source, cx);
        view.set_expanded(true, cx);
        view
    });
    host.update(cx, |host, cx| {
        host.size = size(px(room.0), px(room.1));
        cx.notify();
    });
    settle(cx);
    (host, cx)
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
    }
    cx.run_until_parked();
}

fn picture(cx: &mut VisualTestContext) -> Bounds<Pixels> {
    settle(cx);
    bounds(cx, PICTURE)
}

fn near(a: Pixels, b: f32) -> bool {
    (f32::from(a) - b).abs() < 1.
}

#[gpui::test]
fn it_is_fitted_whole_at_first(cx: &mut TestAppContext) {
    let (host, cx) = diagram(cx, (900., 460.));
    let canvas = bounds(cx, "genui-canvas");
    let at = picture(cx);
    assert!(
        near(at.size.width, 400.) && near(at.size.height, 200.),
        "{at:?}"
    );
    assert!(near(at.center().x, canvas.center().x.into()));
    // Much bigger than the room it has: small, but all of it.
    host.update(cx, |host, cx| {
        host.size = size(px(160.), px(260.));
        cx.notify();
    });
    let (at, canvas) = (picture(cx), bounds(cx, "genui-canvas"));
    assert!(
        at.left() > canvas.left() && at.right() < canvas.right(),
        "{at:?}"
    );
    assert!(at.top() > canvas.top() && at.bottom() < canvas.bottom());
}

/// Smaller than the zoom of any other picture, it is still seen whole, and
/// no smaller than that.
#[gpui::test]
fn a_picture_many_times_its_room_is_whole_too(cx: &mut TestAppContext) {
    let (host, cx) = diagram_of("pie title wide\n", cx, (900., 460.));
    let inside = |cx: &mut VisualTestContext, what: &str| {
        let (at, canvas) = (picture(cx), bounds(cx, "genui-canvas"));
        assert!(
            at.left() > canvas.left() && at.right() < canvas.right(),
            "{what}: {at:?} in {canvas:?}"
        );
        at
    };
    let whole = inside(cx, "at first");
    click(cx, "genui-canvas-zoom-out");
    assert_eq!(picture(cx), whole, "all of it is the smallest");
    click(cx, "genui-canvas-zoom-in");
    assert!(near(
        picture(cx).size.width,
        f32::from(whole.size.width) * 1.25
    ));
    cx.simulate_click(whole.center(), Modifiers::none());
    cx.simulate_keystrokes("0");
    assert_eq!(inside(cx, "fitted again"), whole);
    host.update(cx, |host, cx| {
        host.size = size(px(500.), px(300.));
        cx.notify();
    });
    inside(cx, "with less room");
}

/// One that fits is zoomed out as far as before.
#[gpui::test]
fn the_smallest_zoom_of_other_pictures_stays(cx: &mut TestAppContext) {
    let (_, cx) = diagram(cx, (900., 460.));
    for _ in 0..20 {
        click(cx, "genui-canvas-zoom-out");
    }
    assert!(near(picture(cx).size.width, 400. * 0.05));
}

#[gpui::test]
fn it_is_zoomed_dragged_and_fitted_again(cx: &mut TestAppContext) {
    let (_, cx) = diagram(cx, (900., 460.));
    let whole = picture(cx);
    let width = |cx: &mut VisualTestContext, times: f32, what: &str| {
        let at = picture(cx);
        assert!(near(at.size.width, 400. * times), "{what}: {at:?}");
    };
    click(cx, "genui-canvas-zoom-in");
    width(cx, 1.25, "the button");
    click(cx, "genui-canvas-zoom-out");
    // The keyboard, once the picture was pressed.
    drag(cx, whole.center(), whole.center() + point(px(60.), px(30.)));
    let moved = picture(cx);
    assert!(near(moved.left() - whole.left(), 60.) && near(moved.top() - whole.top(), 30.));
    for (keys, times) in [("+", 1.25), ("=", 1.5625), ("-", 1.25), ("0", 1.)] {
        cx.simulate_keystrokes(keys);
        width(cx, times, keys);
    }
    assert_eq!(picture(cx), whole, "fitted");
    cx.simulate_mouse_move(whole.center(), None, Modifiers::none());
    cx.simulate_event(PinchEvent {
        position: whole.center(),
        delta: 0.5,
        ..Default::default()
    });
    width(cx, 1.5, "a pinch");
    click(cx, "genui-canvas-fit");
    width(cx, 1., "the button that fits");
    let scroll = |cx: &mut VisualTestContext, modifiers| {
        cx.simulate_event(ScrollEvent {
            position: whole.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(75.))),
            modifiers,
            ..Default::default()
        })
    };
    let zooms = cx.update(|_, cx| Modifiers::secondary_key(cx));
    scroll(cx, zooms);
    width(cx, 1.25, "the wheel");
    let before = picture(cx);
    scroll(cx, Modifiers::none());
    assert!(near(picture(cx).top() - before.top(), 75.), "it moves");
}

/// The part in sight has a pixel of its own for each one of the screen.
#[gpui::test]
fn it_is_sharp_at_any_zoom(cx: &mut TestAppContext) {
    let (host, cx) = diagram(cx, (900., 460.));
    for step in 0..6 {
        if step > 0 {
            click(cx, "genui-canvas-zoom-in");
        }
        settle(cx);
        host.read_with(cx, |host, cx| {
            let view = host.view.read(cx);
            let Some(Body::Mermaid(s)) = &view.body else {
                panic!("a diagram")
            };
            let shot = s.sharp.as_ref().expect("a sharp picture");
            let zoom = s.canvas.scale(px(16.));
            assert_eq!(shot.scale, zoom * 2., "step {step}: twice, on this screen");
            let (seen, at) = (s.canvas.visible(px(16.)), shot.at);
            assert!(at.x <= seen.x.max(0.) && at.y <= seen.y.max(0.));
            assert!(at.right() >= seen.right().min(399.9));
            assert!(at.bottom() >= seen.bottom().min(199.9));
        });
    }
}

/// Moved past what is sharp, all that is in sight is drawn at once, before
/// the next sharp part is there.
#[gpui::test]
fn no_part_in_sight_is_ever_missing(cx: &mut TestAppContext) {
    let (host, cx) = diagram_of("pie title wide\n", cx, (900., 460.));
    for _ in 0..12 {
        click(cx, "genui-canvas-zoom-in");
    }
    settle(cx);
    let drawn = |cx: &mut VisualTestContext| {
        // Without the work under way: it is this frame that is looked at.
        let shot = cx.debug_bounds("mermaid-shot").expect("the picture");
        let all = cx.debug_bounds(PICTURE).unwrap();
        let canvas = cx.debug_bounds("genui-canvas").unwrap();
        let seen = all.intersect(&canvas);
        assert!(near(
            shot.intersect(&seen).size.width,
            seen.size.width.into()
        ));
        assert!(near(
            shot.intersect(&seen).size.height,
            seen.size.height.into()
        ));
        near(shot.size.width, all.size.width.into())
    };
    assert!(!drawn(cx), "only a part of it is sharp");
    let view = host.read_with(cx, |host, _| host.view.clone());
    view.update(cx, |view, cx| {
        view.canvas_mut().unwrap().pan.x -= 4000.;
        cx.notify();
    });
    assert!(drawn(cx), "all of it, meanwhile");
    settle(cx);
    assert!(!drawn(cx), "sharp again");
}

/// What a screen reader gets: each role with its name.
fn named(cx: &mut VisualTestContext) -> Vec<(String, String)> {
    cx.simulate_accessibility_activation();
    settle(cx);
    let tree: serde_json::Value = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .and_then(|json| serde_json::from_str(&json).ok())
        .expect("an accessibility tree");
    let nodes = tree["nodes"].as_object().expect("nodes").values();
    let text = |node: &serde_json::Value, key: &str| {
        node["aria"][key].as_str().unwrap_or_default().to_string()
    };
    nodes
        .map(|node| (text(node, "role"), text(node, "label")))
        .collect()
}

#[gpui::test]
fn a_screen_reader_hears_what_the_picture_is(cx: &mut TestAppContext) {
    let (_, cx) = diagram(cx, (900., 460.));
    let image = ("Image".to_string(), "Pie chart · Pets".to_string());
    assert!(named(cx).contains(&image), "{:?}", named(cx));
}

/// The agent's surfaces have versions, this one hasn't.
#[gpui::test]
fn it_shows_no_version(cx: &mut TestAppContext) {
    let (_, cx) = diagram(cx, (900., 460.));
    assert!(cx.debug_bounds("genui-version").is_none());
    let (_, cx) = super::panels::open(cx, "checklist", serde_json::json!({"items": ["One"]}));
    assert!(cx.debug_bounds("genui-version").is_some());
}

/// Its two forms to copy or save, and no more: it is no one's template, nor
/// the docs'.
#[gpui::test]
fn it_is_only_copied_and_saved(cx: &mut TestAppContext) {
    let (_, cx) = diagram(cx, (900., 460.));
    click(cx, "genui-export");
    let menu = named(cx);
    let entries: Vec<&str> = menu
        .iter()
        .filter(|(role, _)| role.starts_with("MenuItem"))
        .map(|(_, label)| label.as_str())
        .collect();
    assert_eq!(entries.len(), 2, "{entries:?}");
    for entry in ["Copy to clipboard", "Save to file…"] {
        assert!(entries.contains(&entry), "{entries:?}");
    }
}

/// The first time it is drawn, its source shows meanwhile.
#[gpui::test]
fn its_source_shows_until_it_is_drawn(cx: &mut TestAppContext) {
    cx.update(|cx| Renderer::set_for_test(DiagramRenderer::Missing, cx));
    let (_, cx) = host(cx, |cx| {
        PanelView::mermaid("app:mermaid:a:1".into(), SOURCE, cx)
    });
    settle(cx);
    assert!(cx.debug_bounds("mermaid-install").is_some());
    // Drawn from here on; this is the frame before it is.
    cx.update(|_, cx| Renderer::use_for_test(cx));
    assert!(cx.debug_bounds("mermaid-install").is_none());
    let source = cx.debug_bounds("mermaid-source").expect("its source");
    let spinner = cx.debug_bounds("mermaid-drawing").expect("it is at work");
    assert!(spinner.bottom() <= source.top() && source.size.height > px(0.));
    settle(cx);
    assert!(cx.debug_bounds(PICTURE).is_some());
    assert!(cx.debug_bounds("mermaid-source").is_none());
    assert!(cx.debug_bounds("mermaid-drawing").is_none());
}

/// Another theme draws it again, at the same zoom and place.
#[gpui::test]
fn another_theme_draws_it_again_in_its_place(cx: &mut TestAppContext) {
    if crate::features::workspace::isolate_test_homes(
        "features::genui::tests::mermaid::another_theme_draws_it_again_in_its_place",
    ) {
        return;
    }
    cx.update(|cx| {
        gpui_kit::init(cx);
        themes::init(cx);
    });
    let (host, cx) = diagram(cx, (900., 460.));
    click(cx, "genui-canvas-zoom-in");
    drag(cx, point(px(400.), px(300.)), point(px(300.), px(260.)));
    let place = picture(cx);
    let svg = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, cx| {
            let source = host.view.read(cx).source();
            source.spec["svg"].as_str().unwrap_or_default().to_string()
        })
    };
    use crate::features::files::mermaid_dark as is_dark;
    for _ in 0..2 {
        cx.update(|_, cx| {
            let dark = is_dark(cx);
            let catalog = &cx.global::<themes::Themes>().catalog;
            let other = catalog.iter().position(|theme| theme.light == dark);
            themes::select(other.expect("a theme of each"), cx);
        });
        settle(cx);
        let dark = cx.update(|_, cx| is_dark(cx));
        let fill = if dark { "#112233" } else { "#ddeeff" };
        assert!(svg(cx).contains(fill), "{fill}");
        assert_eq!(picture(cx), place);
    }
}

/// Its source on the clipboard with one press, and both formats in Export.
#[gpui::test]
fn its_source_is_copied_and_it_is_exported(cx: &mut TestAppContext) {
    let (host, cx) = diagram(cx, (900., 460.));
    click(cx, "genui-copy-source");
    let copied = |cx: &mut VisualTestContext| {
        settle(cx);
        cx.read_from_clipboard().and_then(|item| item.text())
    };
    assert_eq!(copied(cx).as_deref(), Some(SOURCE));
    host.read_with(cx, |host, _| {
        let said = "Copied “Pie chart · Pets” as Mermaid".to_string();
        assert_eq!(host.seen, [Seen::Notice(Ok(said))]);
    });
    assert!(cx.debug_bounds("genui-export").is_some());
    assert_eq!(share::formats("mermaid"), [Format::Mermaid, Format::Svg]);
    let view = host.read_with(cx, |host, _| host.view.clone());
    for (format, starts) in [(Format::Mermaid, "pie title"), (Format::Svg, "<svg ")] {
        view.update(cx, |view, cx| {
            share::run(share::Action::Copy(format), view.source(), cx)
        });
        assert!(copied(cx).unwrap().starts_with(starts), "{format:?}");
    }
    // Called as it is in the language of now.
    cx.update(|_, cx| language::use_for_test("es", cx));
    host.update(cx, |host, _| host.seen.clear());
    click(cx, "genui-copy-source");
    settle(cx);
    host.read_with(cx, |host, _| {
        let said = "Copied “Gráfico circular · Pets” as Mermaid".to_string();
        assert_eq!(host.seen, [Seen::Notice(Ok(said))]);
    });
}

/// What can't be drawn shows its source and the error, as its answer does.
#[gpui::test]
fn a_refused_diagram_says_why(cx: &mut TestAppContext) {
    cx.update(Renderer::use_for_test);
    let (host, cx) = host(cx, |cx| {
        PanelView::mermaid("app:mermaid:a:1".into(), "graph TD\n broken", cx)
    });
    settle(cx);
    let (source, why) = (bounds(cx, "mermaid-source"), bounds(cx, "mermaid-refused"));
    assert!(source.top() < why.top() && why.size.height > px(0.));
    assert!(cx.debug_bounds("genui-canvas").is_none());
    // Nor is there anything to export, said in the language of the app.
    let view = host.read_with(cx, |host, _| host.view.clone());
    for code in ["en", "es"] {
        cx.update(|_, cx| language::use_for_test(code, cx));
        for action in [share::Action::Copy, share::Action::Save] {
            view.update(cx, |view, cx| {
                share::run(action(Format::Svg), view.source(), cx)
            });
        }
        settle(cx);
        let seen = host.update(cx, |host, _| std::mem::take(&mut host.seen));
        let said = match code {
            "en" => "The diagram isn't drawn",
            _ => "El diagrama no está dibujado",
        };
        let said = || Seen::Notice(Err(said.into()));
        assert_eq!(seen, [said(), said()], "{code}");
    }
}
