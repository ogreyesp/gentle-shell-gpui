//! The grid: what it asks for, how it goes, and its columns.

use gentle_core::table_query::Sort;
use gpui_kit::MouseButton;

use super::*;

#[gpui::test]
fn a_million_rows_ask_only_for_what_is_in_sight_and_the_next_page(cx: &mut TestAppContext) {
    let mut s = read(Fake::huge(), cx);
    // The first rows are asked for again once it is read, and the next ones.
    assert_eq!(s.fake.rows_asked(), [(0, 100), (100, 100)]);
    assert!(s.shows("table-cell-0-0") && !s.shows("table-cell-60-0"));
    s.wheel(0., -32. * 40.);
    assert_eq!(s.fake.rows_asked(), [], "they were there already");
    assert!(s.shows("table-cell-40-0") && !s.shows("table-cell-39-0"));
    s.wheel(0., -32. * 60.);
    assert_eq!(s.fake.rows_asked(), [(200, 100)]);
    // Far away: only what is there, never what is between.
    s.wheel(0., -32. * 500_000.);
    assert_eq!(s.fake.rows_asked(), [(500_100, 100), (500_200, 100)]);
    assert!(s.says("table-cell-500100-2").contains(','));
    // Up, the next page is the one before.
    s.wheel(0., 32. * 200.);
    assert_eq!(s.fake.rows_asked(), [(499_900, 100), (499_800, 100)]);
    // The end is the last row, whole and at the bottom.
    s.wheel(0., -1e12);
    let (last, grid) = (s.at("table-cell-999999-0"), s.at("table-grid"));
    assert!(last.bottom() <= grid.bottom());
    assert!(!s.shows("table-cell-1000000-0"));
    assert_eq!(s.fake.rows_asked(), [(999_900, 100)], "nothing is after it");
}

#[gpui::test]
fn sideways_the_header_the_number_and_the_fixed_columns_stay(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.width(520.);
    let of = |s: &mut Screen, what: &str| s.at(what).left();
    let (fixed, number) = (of(&mut s, "table-cell-0-0"), of(&mut s, "table-number-0"));
    let moves = of(&mut s, "table-cell-0-2");
    s.wheel(-60., 0.);
    assert_eq!(of(&mut s, "table-cell-0-0"), fixed);
    assert_eq!(of(&mut s, "table-number-0"), number);
    assert_eq!(of(&mut s, "table-cell-0-2"), moves - px(60.));
    assert_eq!(of(&mut s, "table-head-2"), moves - px(60.), "with its name");
    // Its end, and no further.
    s.wheel(-10_000., 0.);
    let (last, grid) = (s.at("table-cell-0-3"), s.at("table-grid"));
    assert_eq!(last.right().round(), grid.right().round());
}

#[gpui::test]
fn a_press_on_a_header_sorts_up_then_down_then_not(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-head-2");
    assert_eq!(s.first_cells()[..3], ["PED-1", "PED-2", "PED-6"]);
    s.click("table-head-2");
    assert_eq!(s.first_cells()[..3], ["PED-5", "PED-3", "PED-6"]);
    // Each row keeps its place in the file.
    assert!(s.says("table-number-0").ends_with("fila 5"));
    s.click("table-head-2");
    assert_eq!(s.first_cells()[..3], ["PED-1", "PED-2", "PED-3"]);
}

#[gpui::test]
fn the_menu_of_a_column_filters_by_its_kind(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    // Text.
    s.click("table-menu-0");
    s.write("ped-5");
    s.keys("enter");
    assert_eq!(s.says("table-chip-0"), "Pedido contiene «ped-5»");
    assert_eq!(s.first_cells(), ["PED-5"]);
    s.click("table-menu-0");
    s.click("table-menu-drop");
    // Days, in the language's way.
    s.click("table-menu-1");
    s.write("1/7/2026");
    s.click("table-menu-apply");
    assert_eq!(s.says("table-chip-1"), "Fecha: desde 01/07/2026");
    assert_eq!(s.first_cells(), ["PED-1", "PED-3", "PED-6"]);
    s.click("table-unchip-1");
    // Numbers.
    s.click("table-menu-2");
    s.write("65,16");
    s.click("table-menu-to");
    s.write("70");
    s.keys("enter");
    assert_eq!(s.first_cells(), ["PED-1", "PED-2"]);
    s.click("table-unchip-2");
    // The values of a list, with how many of each.
    s.click("table-menu-3");
    assert_eq!(s.says("table-menu-value-0"), "España, 3");
    s.click("table-menu-value-1");
    s.click("table-menu-value-2");
    s.click("table-menu-apply");
    assert_eq!(s.says("table-count"), "2 de 6 filas");
    s.click("table-unchip-3");
    // Only the empty ones.
    s.click("table-menu-2");
    s.click("table-menu-empty");
    s.click("table-menu-apply");
    assert_eq!(s.says("table-chip-2"), "Total: solo vacías");
    assert_eq!(s.says("table-count"), "1 de 6 filas");
}

#[gpui::test]
fn what_cannot_be_read_is_said_and_nothing_is_filtered(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.fake.asked();
    for (column, from, to, says) in [
        (2, "doce", "", "Escribe un número, por ejemplo 49,90."),
        (1, "31/02/2026", "", "Escribe la fecha así: 14/11/2026."),
        (2, "9", "3", "«Desde» no puede ser mayor que «Hasta»."),
    ] {
        s.click(&format!("table-menu-{column}"));
        s.write(from);
        s.click("table-menu-to");
        s.write(to);
        s.click("table-menu-apply");
        assert_eq!(s.says("table-menu-bad"), says);
        s.keys("escape");
        assert!(!s.shows("table-menu-apply"));
    }
    assert_eq!(s.fake.asked(), []);
}

#[gpui::test]
fn the_menu_sorts_fixes_and_hides(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-menu-0");
    s.click("table-menu-down");
    assert_eq!(s.says("table-order"), "Orden: Pedido, de la Z a la A");
    // Fixed ones go first, in the order they were fixed.
    s.click("table-menu-2");
    s.click("table-menu-fix");
    let (first, second) = (s.at("table-head-0"), s.at("table-head-2"));
    assert_eq!(first.right(), second.left());
    assert_eq!(second.right(), s.at("table-head-1").left());
    s.click("table-menu-2");
    s.click("table-menu-fix");
    assert_eq!(s.at("table-head-1").right(), s.at("table-head-2").left());
    s.click("table-menu-1");
    s.click("table-menu-hide");
    assert!(!s.shows("table-head-1"));
}

#[gpui::test]
fn columns_are_as_wide_as_what_they_hold_and_can_be_dragged(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let (long, short) = (s.at("table-head-0"), s.at("table-head-3"));
    assert!(long.size.width > short.size.width);
    let edge = s.at("table-resize-3").center();
    let to = edge + point(px(70.), px(0.));
    s.cx.simulate_mouse_down(edge, MouseButton::Left, Modifiers::none());
    for at in [edge + point(px(10.), px(0.)), to] {
        let button = Some(MouseButton::Left);
        s.cx.simulate_mouse_move(at, button, Modifiers::none());
        s.settle();
    }
    s.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    let wider = s.at("table-head-3").size.width - short.size.width;
    assert!((wider - px(70.)).abs() <= px(4.), "{wider}");
    assert_eq!(s.at("table-cell-0-3").size, {
        let head = s.at("table-head-3").size;
        size(head.width, px(32.))
    });
    assert!(!s.shows("table-order"), "dragging isn't a press");
}

#[gpui::test]
fn numbers_go_at_the_right_and_an_empty_cell_says_so(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let gap = |s: &mut Screen, column: usize| {
        let (cell, text) = (
            s.at(&format!("table-cell-0-{column}")),
            s.at(&format!("table-text-0-{column}")),
        );
        (text.left() - cell.left(), cell.right() - text.right())
    };
    let (left, right) = gap(&mut s, 2);
    assert!(left > right, "{left} {right}");
    let (left, right) = gap(&mut s, 3);
    assert!(left < right, "{left} {right}");
    assert_eq!(s.says("table-cell-3-2"), "vacía");
    // As the file writes it.
    assert_eq!(s.says("table-cell-0-2"), "65,16");
    assert_eq!(s.says("table-cell-0-1"), "2026-10-03");
}

#[gpui::test]
fn a_press_on_a_cut_cell_shows_it_whole(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-cell-0-0");
    assert!(!s.shows("table-whole"), "it fits");
    s.click("table-cell-3-0");
    assert_eq!(s.says("table-whole"), LONG);
    s.click("table-whole-copy");
    assert_eq!(s.copied(), LONG);
    assert!(!s.shows("table-whole"));
    s.keys("enter");
    assert!(s.shows("table-whole"), "with the keyboard too");
    s.keys("escape");
    assert!(!s.shows("table-whole"));
}

#[gpui::test]
fn the_keyboard_goes_everywhere_in_the_grid(cx: &mut TestAppContext) {
    let mut s = read(Fake::with(300, huge), cx);
    s.click("table-cell-0-1");
    let on = |s: &mut Screen| {
        let row = s.nodes("table-grid")[0]["aria"]["value"].clone();
        row.as_str().unwrap_or_default().replace('\u{a0}', " ")
    };
    assert_eq!(on(&mut s), "Fecha, fila 1: 2026-10-03");
    s.keys("down right");
    assert_eq!(on(&mut s), "Total, fila 2: 69,94");
    s.keys("home");
    assert_eq!(on(&mut s), "Pedido, fila 2: PED-2");
    s.keys("end");
    assert_eq!(on(&mut s), "País, fila 2: Portugal");
    s.keys("pagedown");
    let page = s.at("table-grid").size.height / px(32.);
    let at: f32 = on(&mut s)
        .split(['a', ':'])
        .find_map(|part| part.trim().parse().ok())
        .expect("a row");
    assert!(at > 10. && at < page + 2., "{at} of {page}");
    s.keys("pageup up up");
    // Over the first row are the names.
    assert_eq!(on(&mut s), "País");
    s.keys("space");
    assert_eq!(s.says("table-order"), "Orden: País, de la A a la Z");
}

/// The workspace gives the keyboard to the pane, not to its grid.
#[gpui::test]
fn the_arrows_work_as_soon_as_the_pane_has_the_keyboard(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.view.update_in(&mut s.cx, |view, window, cx| {
        window.focus(&view.focus(), cx);
    });
    s.keys("down");
    let on = s.nodes("table-grid")[0]["aria"]["value"].clone();
    assert_eq!(on, "Pedido, fila 2: PED-2");
}

#[gpui::test]
fn the_ends_of_a_huge_table_are_one_key_away(cx: &mut TestAppContext) {
    let mut s = read(Fake::huge(), cx);
    s.click("table-cell-0-1");
    s.fake.asked();
    s.keys("ctrl-end");
    assert!(s.shows("table-cell-999999-1"));
    assert_eq!(s.fake.rows_asked()[0], (999_900, 100));
    s.keys("ctrl-home");
    assert!(s.shows("table-cell-0-1"));
}

#[gpui::test]
fn rows_are_selected_by_press_shift_and_keyboard(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-number-1");
    assert_eq!(s.says("table-selected"), "1 fila seleccionada");
    s.click_with("table-number-3", Modifiers::shift());
    assert_eq!(s.says("table-selected"), "3 filas seleccionadas");
    s.click("table-number-2");
    assert_eq!(s.says("table-selected"), "2 filas seleccionadas");
    s.click("table-unselect");
    assert!(!s.shows("table-selected"));
    s.click("table-cell-0-1");
    assert!(!s.shows("table-selected"), "a cell selects nothing");
    s.keys("space shift-down shift-down");
    assert_eq!(s.says("table-selected"), "3 filas seleccionadas");
    s.keys("escape");
    assert!(!s.shows("table-selected"));
    // Another order puts other rows in their place.
    s.keys("space");
    s.click("table-head-2");
    assert!(!s.shows("table-selected"));
}

#[gpui::test]
fn an_answer_for_an_older_question_is_dropped(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.fake.asked();
    s.click("table-head-2");
    s.fake.asked();
    // The next order is asked for and answered, but another one comes before
    // its rows get here.
    s.press("table-head-2");
    while s.fake.rows_asked().is_empty() {
        assert!(s.cx.executor().tick(), "never asked");
    }
    s.press("table-head-1");
    s.settle();
    assert_eq!(s.says("table-order"), "Orden: Fecha, más antiguas primero");
    assert_eq!(s.first_cells()[1], "PED-2");
    // And one that was stopped is asked for again.
    *s.fake.fails.lock().unwrap() = Some(Problem::Superseded);
    s.click("table-head-1");
    s.wait(200);
    assert_eq!(s.first_cells()[0], "PED-6");
    assert!(!s.shows("table-problem"));
    let sort = Sort {
        column: 1,
        descending: true,
    };
    let last = s.fake.asked().pop();
    assert!(matches!(last, Some(Asked::Rows(query, 0, 100)) if query.sort == Some(sort)));
}
