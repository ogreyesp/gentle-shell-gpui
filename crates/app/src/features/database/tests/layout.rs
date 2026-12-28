//! It lays itself out by the width it gets, at every size of the interface.

use super::super::AskTo;
use super::*;

/// Whole inside the window, and with nothing over them.
fn in_sight(s: &mut Screen, width: f32, what: &[&str]) {
    let mut before: Vec<(String, Bounds<Pixels>)> = Vec::new();
    for one in what {
        let at = s.at(one);
        assert!(
            at.left() >= px(0.) && at.right() <= px(width + 0.5),
            "{one} at {width}: {at:?}"
        );
        assert!(at.size.width > px(8.), "{one} at {width}: {at:?}");
        for (other, there) in &before {
            let over = at.intersect(there);
            let covers = over.size.width > px(1.) && over.size.height > px(1.);
            assert!(!covers, "{one} over {other} at {width}");
        }
        before.push((one.to_string(), at));
    }
}

const ZOOMS: [u16; 3] = [80, 100, 150];
const WIDTHS: [f32; 5] = [320., 420., 700., 900., 1300.];

#[gpui_kit::test]
fn what_is_needed_is_in_sight_at_every_width(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.new_query("SELECT * FROM pedidos WHERE total > 100 ORDER BY total DESC");
    s.click("database-run");
    s.until("its rows", |s| s.cells().len() == 3);
    let title = "Una conversación con un título mucho más largo que su sitio";
    let to = AskTo::Conversation(title.into());
    s.view.update(&mut s.cx, |view, cx| view.set_ask_to(to, cx));
    assert_eq!(s.says("table-ask-to"), format!("Para «{title}»"));
    for zoom in ZOOMS {
        s.zoom(zoom);
        for width in WIDTHS {
            s.width(width);
            in_sight(
                &mut s,
                width,
                &[
                    "database-readonly",
                    "database-list",
                    "database-disconnect",
                    "database-to-window",
                ],
            );
            in_sight(
                &mut s,
                width,
                &["database-run", "database-limit", "database-history"],
            );
            in_sight(&mut s, width, &["table-ask", "table-ask-to"]);
            assert!(s.at("database-editor").size.height >= px(48.), "{width}");
            assert!(s.shows("table"), "{width} {zoom}");
        }
    }
}

#[gpui_kit::test]
fn the_list_and_the_form_fit_too(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    for zoom in ZOOMS {
        s.zoom(zoom);
        for width in WIDTHS {
            s.width(width);
            in_sight(
                &mut s,
                width,
                &[
                    "database-connect-c-1",
                    "database-edit-c-1",
                    "database-remove-c-1",
                ],
            );
            s.click("database-new");
            in_sight(
                &mut s,
                width,
                &["database-form-cancel", "database-try", "database-save"],
            );
            in_sight(
                &mut s,
                width,
                &[
                    "database-engine-postgres",
                    "database-engine-mysql",
                    "database-engine-sqlite",
                    "database-engine-mongo",
                ],
            );
            s.click("database-form-cancel");
        }
    }
}

#[gpui_kit::test]
fn when_narrow_the_tables_go_to_a_drawer(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    assert!(s.shows("database-row-1") && !s.shows("database-tree-toggle"));
    s.width(320.);
    assert!(!s.shows("database-row-1"));
    s.click("database-tree-toggle");
    let drawer = s.at("database-tree");
    assert!(drawer.right() <= px(320. - 40.), "a way out: {drawer:?}");
    // Choosing one puts it away.
    s.click("database-row-1");
    assert!(!s.shows("database-row-1"));
    assert_eq!(s.says("database-table-name"), "clientes");
    s.click("database-tree-toggle");
    s.keys("escape");
    assert!(!s.shows("database-row-1"));
    // With room again they are beside.
    s.width(1300.);
    assert!(s.shows("database-row-1"));
    let (tree, table) = (s.at("database-tree"), s.at("database-table-name"));
    assert!(tree.right() <= table.left());
}
