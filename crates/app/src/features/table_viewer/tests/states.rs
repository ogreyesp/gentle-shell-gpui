//! What it shows while the table isn't there, or not all of it.

use gentle_core::table_query::csv::OPEN_QUOTE;
use gentle_core::table_query::{Unread, Why};

use super::*;

#[gpui::test]
fn the_first_rows_show_while_the_rest_is_read_and_sorting_waits(cx: &mut TestAppContext) {
    let mut s = opened(Fake::new(), cx);
    assert!(s.shows("table-opening"));
    s.fake.tell(s.fake.first());
    s.fake.tell(Progress::Reading(Some(38)));
    assert_eq!(s.first_cells().len(), 6);
    assert_eq!(s.says("table-reading"), "Leyendo… 38 %");
    assert_eq!(s.says("table-count"), "Las primeras filas");
    assert!(s.says("table-about").contains("contando filas…"));
    // Nothing is asked until then.
    s.click("table-head-2");
    s.click("table-menu-2");
    s.click("table-panel-toggle");
    assert!(!s.shows("table-order") && !s.shows("table-menu-apply"));
    assert!(s.shows("table-panel-waits"));
    assert_eq!(s.fake.asked(), []);
    let head = s.nodes("table-head-2");
    let why = head[0]["aria"]["description"].as_str().unwrap_or_default();
    assert!(why.contains("esperan a que se termine de leer"), "{why}");
    s.fake.tell(Progress::Ready(s.fake.meta()));
    assert_eq!(s.says("table-count"), "6 filas, sin filtros");
    assert!(!s.shows("table-reading") && !s.shows("table-panel-waits"));
    s.click("table-head-2");
    assert!(s.shows("table-order"));
}

#[gpui::test]
fn the_reading_is_stopped_and_goes_on(cx: &mut TestAppContext) {
    let mut s = opened(Fake::new(), cx);
    s.fake.tell(s.fake.first());
    s.fake.tell(Progress::Reading(None));
    assert_eq!(s.says("table-reading"), "Leyendo…");
    s.click("table-cancel");
    assert_eq!(s.fake.asked(), [Asked::Cancel]);
    s.fake.tell(Progress::Stopped(s.fake.meta()));
    let note = "Paraste la lectura. Solo están las primeras 6 filas.";
    assert_eq!(s.says("table-stopped"), note);
    // What was read can be sorted and filtered.
    s.click("table-head-2");
    assert_eq!(s.first_cells()[1], "PED-2");
    s.fake.asked();
    s.click("table-resume");
    assert_eq!(s.fake.asked(), [Asked::Resume]);
    assert!(!s.shows("table-stopped") && s.shows("table-reading"));
    // The order comes back with it.
    s.fake.tell(s.fake.first());
    s.fake.tell(Progress::Ready(s.fake.meta()));
    assert_eq!(s.first_cells()[1], "PED-2");
}

#[gpui::test]
fn a_reading_that_stops_by_itself_says_that_the_file_changed(cx: &mut TestAppContext) {
    let mut s = opened(Fake::new(), cx);
    s.fake.tell(s.fake.first());
    s.fake.tell(Progress::Stopped(s.fake.meta()));
    let note = "El archivo cambió mientras se leía. Solo están las primeras 6 filas.";
    assert_eq!(s.says("table-changed"), note);
    assert!(!s.shows("table-stopped"), "nobody stopped it");
    s.click("table-read-again");
    assert!(s.fake.asked().contains(&Asked::Resume));
    assert!(!s.shows("table-changed"));
}

#[gpui::test]
fn the_rows_that_could_not_be_read_are_listed_with_why(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let unread = |line, why| Unread {
        line,
        text: "PED-9;2026".into(),
        why,
    };
    {
        let mut meta = fake.read.lock().unwrap();
        meta.unread = vec![
            unread(48_211, Why::Cells(14)),
            unread(50_000, Why::Kind("Total".into())),
            unread(50_001, Why::Other(OPEN_QUOTE.into())),
        ];
        meta.unread_total = 1_200;
    }
    let mut s = read(fake, cx);
    assert_eq!(s.says("table-unread"), "1 200 filas no se pudieron leer");
    s.click("table-unread-see");
    let line = s.says("table-unread-0");
    assert_eq!(
        line,
        "Línea 48 211 del archivo, Su número de valores es 14, y la tabla tiene 4 columnas., \
         PED-9;2026"
    );
    assert!(s.says("table-unread-1").contains("El valor de «Total»"));
    assert!(
        s.says("table-unread-2")
            .contains("Unas comillas se abren y no se cierran.")
    );
    assert!(s.shows("table-unread-more"), "they aren't all");
}

#[gpui::test]
fn without_results_it_says_so_and_gives_the_way_out(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-search");
    s.write("zanahoria");
    s.wait(300);
    assert!(s.shows("table-none"));
    assert_eq!(s.says("table-count"), "0 de 6 filas");
    s.click("table-none-search");
    assert!(!s.shows("table-none"));
    assert_eq!(s.first_cells().len(), 6);
    // A table with nothing in it isn't one with everything filtered.
    let mut empty = read(Fake::with(0, order), cx);
    assert!(empty.shows("table-no-rows") && !empty.shows("table-none"));
}

#[gpui::test]
fn each_problem_has_its_own_words_and_it_can_be_read_again(cx: &mut TestAppContext) {
    let mut s = opened(Fake::new(), cx);
    let room = Problem::NoRoom {
        needs: 3 << 30,
        free: 1 << 20,
    };
    for (problem, says) in [
        (Problem::Missing, "El archivo ya no está ahí."),
        (Problem::Unreadable("permiso".into()), "leer: permiso"),
        (Problem::NotUtf8, "UTF-8"),
        (room, "necesita 3,0 GB y quedan 1,0 MB"),
        (Problem::Other("raro".into()), "Algo falló: raro"),
    ] {
        s.fake.tell(Progress::Failed(problem));
        assert!(s.says("table-failed").contains(says), "{says}");
    }
    s.click("table-read-again");
    assert_eq!(s.fake.asked(), [Asked::Resume]);
    assert!(!s.shows("table-failed"));
}

#[gpui::test]
fn a_question_that_fails_says_why_and_can_be_asked_again(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    *s.fake.fails.lock().unwrap() = Some(Problem::Other("sin memoria".into()));
    s.click("table-head-2");
    assert!(s.says("table-problem").contains("sin memoria"));
    s.click("table-problem-again");
    assert!(!s.shows("table-problem"));
    assert_eq!(s.first_cells()[1], "PED-2");
}

#[gpui::test]
fn a_file_that_changed_is_offered_again_and_other_columns_drop_the_filters(
    cx: &mut TestAppContext,
) {
    let mut s = screen(cx);
    s.click("table-head-2");
    s.wait(6_000);
    assert!(!s.shows("table-changed"));
    *s.fake.changed.lock().unwrap() = true;
    s.wait(6_000);
    assert!(s.shows("table-changed"));
    s.fake.asked();
    *s.fake.changed.lock().unwrap() = false;
    s.click("table-read-again");
    assert_eq!(s.fake.asked(), [Asked::Resume]);
    assert!(!s.shows("table-changed"));
    // The same columns keep the order; others can't.
    s.fake.tell(s.fake.first());
    s.fake.tell(Progress::Ready(s.fake.meta()));
    assert!(s.shows("table-order"));
    let mut meta = s.fake.meta();
    meta.columns[2] = column("Importe", Kind::Text);
    s.fake.tell(Progress::Ready(meta));
    assert!(!s.shows("table-order"));
    assert!(s.says("table-said").contains("otras columnas"));
}
