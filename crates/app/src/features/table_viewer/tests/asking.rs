//! What is done with rows: copying them and asking the agent about them.

use super::super::TableEvent;
use super::*;

impl Screen {
    /// The question it left for a composer.
    fn question(&mut self) -> String {
        match &self.heard()[..] {
            [TableEvent::Ask(text)] => text.replace('\u{a0}', " "),
            other => panic!("{other:?}"),
        }
    }
}

#[gpui::test]
fn the_selected_rows_are_copied_as_they_are_seen(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-columns");
    s.click("table-show-1");
    s.keys("escape");
    s.click("table-head-2");
    s.click("table-number-0");
    s.click("table-number-2");
    s.click("table-copy");
    assert_eq!(
        s.copied(),
        "Pedido\tTotal\tPaís\nPED-1\t65,16\tEspaña\nPED-6\t100,27\t"
    );
    assert_eq!(s.says("table-said"), "2 filas copiadas");
}

#[gpui::test]
fn a_huge_selection_is_not_copied_and_says_what_to_do(cx: &mut TestAppContext) {
    let mut s = read(Fake::huge(), cx);
    s.click("table-number-0");
    s.keys("ctrl-shift-end");
    assert_eq!(s.says("table-selected"), "1 000 000 filas seleccionadas");
    s.fake.asked();
    s.click("table-copy");
    assert!(s.says("table-said").contains("usa Exportar"));
    assert_eq!(s.fake.asked(), []);
}

#[gpui::test]
fn few_rows_go_whole_with_a_question_and_it_says_so_before(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.only(&[0]);
    assert_eq!(s.says("table-ask-goes"), "Con 3 filas, enteras");
    s.click("table-ask");
    let said = s.question();
    assert!(said.starts_with("Tabla «pedidos-2026.csv»: 6 filas, 4 columnas.\n"));
    assert!(said.contains("Filtros: País: España.\n"));
    assert!(said.contains("Enteras, las filas que dejan los filtros: 3.\n"));
    assert!(said.contains("\n3\tPED-3\t2026-07-07\t122,66\tEspaña\n"));
    assert!(said.ends_with("Mi pregunta: "));
    // The marked ones, when there are.
    s.click("table-number-1");
    assert_eq!(s.says("table-ask-goes"), "Con 1 fila, enteras");
    s.click("table-ask");
    let said = s.question();
    assert!(said.contains("Enteras, las filas que seleccioné: 1.\n"));
    assert!(said.contains("PED-3") && !said.contains("PED-1\t"));
}

/// Three hundred rows: too many to go whole.
fn many() -> Arc<Fake> {
    Fake::with(300, |at| super::order(at % 6))
}

#[gpui::test]
fn many_rows_go_as_a_summary_with_a_few_of_them(cx: &mut TestAppContext) {
    let mut s = read(many(), cx);
    assert_eq!(
        s.says("table-ask-goes"),
        "Con un resumen de 300 filas y unas cuantas de muestra"
    );
    s.fake.asked();
    s.click("table-ask");
    let said = s.question();
    assert!(said.contains("Van un resumen y las 20 primeras."), "{said}");
    assert!(said.contains("- Total (Número): 50 vacías, 5 distintas, mínimo 65,16"));
    assert!(said.contains("- País (Lista): 50 vacías, 3 distintas"));
    assert!(said.contains("\n20\tPED-2\t") && !said.contains("\n21\t"));
    // Only a page of them was read for it.
    assert_eq!(s.fake.rows_asked(), [(0, 20)]);
    // Many chosen one by one have no summary: the first ones go.
    s.click("table-number-0");
    s.keys("ctrl-shift-end");
    assert_eq!(s.says("table-ask-goes"), "Con las 20 primeras de 300 filas");
    s.click("table-ask");
    let said = s.question();
    assert!(said.contains("Seleccioné 300 filas"));
    assert!(!said.contains("Resumen por columna"));
}

#[gpui::test]
fn few_rows_too_long_to_go_whole_say_that_a_summary_went(cx: &mut TestAppContext) {
    let long = Fake::with(190, |_| {
        [
            LONG,
            "2026-01-01",
            "1",
            "España, con una nota bien larga que ocupa lo suyo aquí",
        ]
    });
    let mut s = read(long, cx);
    assert_eq!(s.says("table-ask-goes"), "Con 190 filas, enteras");
    s.click("table-ask");
    assert!(s.question().contains("Resumen por columna"));
    assert!(s.says("table-said").starts_with("Eran demasiado largas"));
}

/// The user goes on while it is read: another order is on screen when the
/// rows copied come.
#[gpui::test]
fn what_is_copied_is_what_was_selected_whatever_comes_after(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-number-0");
    s.click("table-number-1");
    s.fake.asked();
    s.press("table-copy");
    while s.fake.rows_asked().is_empty() {
        assert!(s.cx.executor().tick(), "never asked");
    }
    s.press("table-head-2");
    s.press("table-head-2");
    s.settle();
    assert_eq!(
        s.copied(),
        "Pedido\tFecha\tTotal\tPaís\nPED-1\t2026-10-03\t65,16\tEspaña\n\
         PED-2\t2026-01-18\t69,94\tPortugal"
    );
    assert_eq!(s.first_cells()[..3], ["PED-5", "PED-3", "PED-6"]);
}

/// Its summaries may take long: the rows don't wait for them.
#[gpui::test]
fn the_rows_go_on_while_a_question_is_made(cx: &mut TestAppContext) {
    let mut s = read(many(), cx);
    s.fake.asked();
    s.press("table-ask");
    while s.fake.asked.lock().unwrap().is_empty() {
        assert!(s.cx.executor().tick(), "never asked");
    }
    s.press("table-head-2");
    s.settle();
    let asked = s.fake.asked();
    let rows = asked
        .iter()
        .position(|asked| matches!(asked, Asked::Rows(query, 0, 100) if query.sort.is_some()));
    let last = asked
        .iter()
        .rposition(|asked| matches!(asked, Asked::Summary(..)));
    assert!(rows.expect("the page") < last.expect("a summary"));
    // It is about what there was when it was asked for.
    assert!(!s.question().contains("Orden:"));
}

#[gpui::test]
fn the_panel_and_a_question_do_not_stop_each_other(cx: &mut TestAppContext) {
    let mut s = read(many(), cx);
    s.click("table-panel-toggle");
    s.heard();
    s.click("table-ask");
    assert!(s.question().contains("- País (Lista)"));
    assert!(s.says("table-summary").contains("De todas las filas"));
}
