//! The panel: the summary of a column and the groups.

use gentle_core::table_query::Filter;

use super::*;

fn asked_of_the_panel(s: &Screen) -> Vec<Asked> {
    let mut asked = s.fake.asked();
    asked.retain(|asked| matches!(asked, Asked::Summary(..) | Asked::Groups(..)));
    asked
}

impl Screen {
    /// Choose the option `at` of a list that opens.
    fn choose(&mut self, list: &str, at: usize) {
        self.click(list);
        let keys = vec!["down"; at + 1].join(" ");
        self.keys(&format!("{keys} enter"));
    }
}

#[gpui::test]
fn the_summary_says_how_a_column_is(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-menu-2");
    s.click("table-menu-summary");
    assert_eq!(
        s.says("table-summary"),
        "Total, De todas las filas, Tipo Número, Vacías 1 · 16,7 %, Distintas 5, Mínimo 65,16, \
         Máximo 260,87, Media 123,78"
    );
    assert_eq!(s.says("table-bar-0"), "de 0 a 100: 2 filas");
    // A list says its values.
    s.choose("table-panel-column", 3);
    assert!(s.says("table-summary").starts_with("País, "));
    assert_eq!(s.says("table-top-0"), "España: 3 · 50 %");
}

#[gpui::test]
fn a_bar_a_value_and_the_empty_ones_filter(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-menu-2");
    s.click("table-menu-summary");
    s.fake.asked();
    s.click("table-bar-1");
    // The end of a bar isn't in it: the next one starts there.
    let filter = Filter::Numbers {
        column: 2,
        from: Some(100.),
        to: Some(200f64.next_down()),
    };
    let query = Query {
        filters: vec![filter],
        ..Default::default()
    };
    let asked = s.fake.asked();
    assert!(asked.contains(&Asked::Count(query.clone())));
    assert_eq!(s.says("table-chip-2"), "Total: de 100 a 200");
    assert_eq!(s.says("table-count"), "2 de 6 filas");
    // The figures are of what is left; the other bars stay, to choose.
    assert!(s.says("table-summary").contains("Mínimo 100,27"));
    assert_eq!(s.says("table-bar-0"), "de 0 a 100: 2 filas");
    assert!(asked.contains(&Asked::Summary(query, 2)));
    assert!(asked.contains(&Asked::Summary(Query::default(), 2)));
    // Its menu takes it as it is when nothing is typed.
    s.click("table-menu-2");
    s.click("table-menu-apply");
    assert_eq!(s.says("table-count"), "2 de 6 filas");
    s.click("table-bar-1");
    assert_eq!(s.says("table-count"), "6 filas, sin filtros");
    s.click("table-empties");
    assert_eq!(s.says("table-chip-2"), "Total: solo vacías");
    s.click("table-unchip-2");
    s.choose("table-panel-column", 3);
    s.click("table-top-0");
    s.click("table-top-1");
    assert_eq!(s.says("table-count"), "4 de 6 filas");
    s.click("table-top-0");
    assert_eq!(s.says("table-count"), "1 de 6 filas");
}

#[gpui::test]
fn groups_are_counted_added_and_averaged_and_filter(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-panel-toggle");
    s.click("table-tab-group");
    s.choose("table-group-by", 3);
    assert_eq!(s.says("table-group-0"), "España: 3");
    s.choose("table-group-measure", 1);
    // Of the first column of numbers.
    assert_eq!(s.says("table-group-0"), "España: 448,69");
    s.choose("table-group-measure", 2);
    assert_eq!(s.says("table-group-0"), "España: 149,56");
    s.click("table-group-copy");
    assert!(
        s.copied()
            .starts_with("País\tMedia de Total\nEspaña\t149,56")
    );
    s.click("table-group-0");
    assert_eq!(s.says("table-chip-3"), "País: España");
    // Only its rows are left, and it is the only group.
    assert!(!s.shows("table-group-1"));
    s.click("table-group-0");
    assert_eq!(s.says("table-count"), "6 filas, sin filtros");
    let empty = (0..4).find(|at| s.says(&format!("table-group-{at}")).starts_with("vacías"));
    s.click(&format!("table-group-{}", empty.expect("a group of them")));
    assert_eq!(s.says("table-chip-3"), "País: solo vacías");
}

#[gpui::test]
fn days_spread_in_bars_and_go_by_months(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-menu-1");
    s.click("table-menu-summary");
    assert_eq!(s.says("table-bar-0"), "de 01/01/2026 a 01/07/2026: 3 filas");
    // The next bar starts on the day this one ends.
    s.click("table-bar-0");
    assert_eq!(
        s.says("table-chip-1"),
        "Fecha: del 01/01/2026 al 30/06/2026"
    );
    assert_eq!(s.says("table-count"), "3 de 6 filas");
    s.click("table-bar-0");
    s.click("table-tab-group");
    s.choose("table-group-by", 1);
    let january = (0..5).find(|at| s.says(&format!("table-group-{at}")).starts_with("2026-01"));
    let january = format!("table-group-{}", january.expect("a month"));
    assert_eq!(s.says(&january), "2026-01: 2");
    s.click(&january);
    assert_eq!(
        s.says("table-chip-1"),
        "Fecha: del 01/01/2026 al 31/01/2026"
    );
    assert_eq!(s.says("table-count"), "2 de 6 filas");
}

#[gpui::test]
fn only_what_is_in_sight_is_worked_out_and_again_when_the_filters_change(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.only(&[0]);
    s.click("table-unchip-3");
    assert_eq!(asked_of_the_panel(&s), [], "it is closed");
    s.click("table-panel-toggle");
    assert!(matches!(asked_of_the_panel(&s)[..], [Asked::Summary(..)]));
    s.click("table-head-1");
    s.choose("table-panel-column", 1);
    assert_eq!(
        asked_of_the_panel(&s).len(),
        1,
        "an order changes no figure"
    );
    s.only(&[0]);
    assert!(matches!(asked_of_the_panel(&s)[..], [Asked::Summary(..)]));
    s.click("table-tab-group");
    assert!(matches!(asked_of_the_panel(&s)[..], [Asked::Groups(..)]));
    s.click("table-tab-summary");
    assert_eq!(asked_of_the_panel(&s), [], "it is the same");
    s.click("table-panel-close");
    s.click("table-unchip-3");
    assert_eq!(asked_of_the_panel(&s), []);
}

#[gpui::test]
fn the_former_figures_stay_until_the_new_ones_come(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    s.click("table-panel-toggle");
    s.click("table-tab-group");
    s.choose("table-group-by", 3);
    s.fake.asked();
    // The groups are asked for: the next filter comes before the answer.
    s.click("table-menu-0");
    s.write("PED-1");
    s.press("table-menu-apply");
    assert!(s.drawn("table-group-1"), "the former groups stay");
    assert!(s.drawn("table-panel-former"), "dimmed");
    s.settle();
    assert!(!s.shows("table-group-1") && !s.shows("table-panel-former"));
    assert_eq!(s.says("table-group-0"), "España: 1");
}
