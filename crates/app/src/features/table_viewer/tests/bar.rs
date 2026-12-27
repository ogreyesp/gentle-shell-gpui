//! The header and the bar over the grid: what table it is, the search, and
//! what is in use of filters, order and columns.

use gentle_core::table_query::{Filter, Sort};

use super::super::{Place, TableEvent};
use super::*;

#[gpui::test]
fn the_header_says_what_table_it_is(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let path = format!("~{0}tienda{0}pedidos-2026.csv", std::path::MAIN_SEPARATOR);
    assert_eq!(
        s.says("table-about"),
        format!("pedidos-2026.csv, {path}, 6 filas, 4 columnas, 214,0 MB")
    );
    assert_eq!(s.says("table-count"), "6 filas, sin filtros");
}

#[gpui::test]
fn a_table_of_a_conversation_says_so_and_fixes_nothing(cx: &mut TestAppContext) {
    let source = Source::Rows {
        title: "Ventas".into(),
        columns: vec!["Pedido".into()],
        rows: Vec::new(),
    };
    let mut s = opened_from(source, Fake::new(), cx);
    {
        let mut meta = s.fake.read.lock().unwrap();
        (meta.title, meta.path, meta.size) = ("Ventas".into(), None, None);
    }
    s.fake.tell(Progress::Ready(s.fake.meta()));
    assert_eq!(
        s.says("table-about"),
        "Ventas, Tabla de una conversación, 6 filas, 4 columnas"
    );
    s.width(520.);
    let before = s.at("table-cell-0-0").left();
    s.wheel(-60., 0.);
    assert_eq!(s.at("table-cell-0-0").left(), before - px(60.));
}

#[gpui::test]
fn the_window_button_asks_for_it_and_says_the_way_back(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    assert!(!s.shows("table-to-pane"));
    s.click("table-to-window");
    assert_eq!(s.heard(), [TableEvent::ToWindow]);
    s.view
        .update(&mut s.cx, |view, cx| view.set_place(Place::Window, cx));
    assert!(!s.shows("table-to-window"));
    s.click("table-to-pane");
    assert_eq!(s.heard(), [TableEvent::ToPane]);
}

#[gpui::test]
fn the_search_waits_for_the_typing_and_its_chip_empties_it(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.fake.asked();
    s.click("table-search");
    s.write("port");
    assert_eq!(s.fake.asked(), [], "asked while it was typed");
    s.wait(300);
    // Portugal, and "portería" in the long note.
    assert_eq!(s.says("table-count"), "2 de 6 filas");
    assert_eq!(s.says("table-chip-search"), "Buscar: «port»");
    s.click("table-unchip-search");
    assert_eq!(s.says("table-count"), "6 filas, sin filtros");
    assert!(!s.shows("table-chip-search"));
    s.click("table-search");
    s.write("zz");
    s.wait(300);
    assert_eq!(s.says("table-chip-search"), "Buscar: «zz»");
}

#[gpui::test]
fn each_filter_has_a_chip_that_changes_it_and_one_press_takes_it_away(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.only(&[0]);
    assert_eq!(s.says("table-count"), "3 de 6 filas");
    assert_eq!(s.says("table-chip-3"), "País: España");
    assert!(!s.shows("table-clear"), "one filter has its own ×");
    s.click("table-menu-2");
    s.write("100");
    s.click("table-menu-apply");
    assert_eq!(s.says("table-count"), "2 de 6 filas");
    assert_eq!(s.says("table-chip-2"), "Total: desde 100");
    // Its chip opens the same menu, with what it has.
    s.click("table-chip-2");
    s.click("table-menu-to");
    s.write("200,5");
    s.click("table-menu-apply");
    assert_eq!(s.says("table-chip-2"), "Total: de 100 a 200,5");
    assert_eq!(s.says("table-count"), "1 de 6 filas");
    s.click("table-unchip-3");
    assert_eq!(s.says("table-count"), "2 de 6 filas");
    s.only(&[0]);
    s.click("table-clear");
    assert_eq!(s.says("table-count"), "6 filas, sin filtros");
    assert!(!s.shows("table-chip-2") && !s.shows("table-chip-3"));
}

#[gpui::test]
fn the_order_has_a_chip_too(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-head-2");
    assert_eq!(s.says("table-order"), "Orden: Total, de menor a mayor");
    s.fake.asked();
    s.click("table-unchip-order");
    assert!(!s.shows("table-order"));
    assert_eq!(s.first_cells()[0], "PED-1");
    // It leaves the same rows: they aren't counted again.
    let asked = s.fake.asked();
    assert!(!asked.iter().any(|asked| matches!(asked, Asked::Count(_))));
}

#[gpui::test]
fn a_column_is_hidden_and_shown_and_one_always_stays(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-columns");
    s.click("table-show-1");
    assert!(!s.shows("table-head-1"));
    assert_eq!(s.says("table-columns"), "Columnas · 1 oculta");
    s.click("table-show-0");
    s.click("table-show-2");
    s.click("table-show-3");
    assert!(s.shows("table-head-3"), "the last one stays");
    s.click("table-show-all");
    for column in 0..4 {
        assert!(s.shows(&format!("table-head-{column}")));
    }
}

#[gpui::test]
fn the_panel_is_closed_at_first_and_its_holder_keeps_it(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    assert!(!s.shows("table-panel"));
    s.click("table-panel-toggle");
    assert!(s.shows("table-panel"));
    s.click("table-panel-close");
    assert!(!s.shows("table-panel"));
    let heard = [TableEvent::Panel(true), TableEvent::Panel(false)];
    assert_eq!(s.heard(), heard);
    s.view
        .update(&mut s.cx, |view, cx| view.set_panel(true, cx));
    assert!(s.shows("table-panel"));
    assert_eq!(s.heard(), [], "its holder knows it");
}

#[gpui::test]
fn the_rows_filtered_are_exported_and_never_over_the_file(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("table-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = screen(cx);
    s.click("table-export");
    assert!(!s.cx.did_prompt_for_new_path(), "which rows, first");
    assert!(!s.shows("table-export-some"), "nothing is filtered");
    s.keys("escape");
    s.only(&[0]);
    s.fake.asked();
    s.click("table-export");
    s.click("table-export-some");
    let to = dir.join("some.csv");
    let chosen = to.clone();
    s.cx.simulate_new_path_selection(move |_| Some(chosen));
    s.settle();
    let filter = Filter::OneOf {
        column: 3,
        values: vec![Some("España".into())],
    };
    let query = Query {
        filters: vec![filter],
        ..Default::default()
    };
    assert_eq!(s.fake.asked(), [Asked::Export(query, to.clone())]);
    assert!(s.says("table-said").starts_with("3 filas en "));
    // All of them, in the order in use.
    s.click("table-head-0");
    s.fake.asked();
    s.click("table-export");
    s.click("table-export-all");
    let chosen = to.clone();
    s.cx.simulate_new_path_selection(move |_| Some(chosen));
    s.settle();
    let sort = Some(Sort {
        column: 0,
        descending: false,
    });
    let query = Query {
        sort,
        ..Default::default()
    };
    assert_eq!(s.fake.asked(), [Asked::Export(query, to)]);
    // The file itself is refused before anything is asked.
    s.click("table-export");
    s.click("table-export-all");
    s.cx.simulate_new_path_selection(|_| Some(file()));
    s.settle();
    assert_eq!(s.fake.asked(), []);
    assert!(s.says("table-said").starts_with("Ese es el archivo"));
    std::fs::remove_dir_all(dir).unwrap();
}
