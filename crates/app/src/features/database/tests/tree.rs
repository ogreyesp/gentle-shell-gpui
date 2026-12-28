//! The schemas and the tables at the left.

use super::*;

impl Screen {
    /// What each row says, from top to bottom.
    fn rows(&mut self) -> Vec<String> {
        let mut rows = Vec::new();
        for at in 0..12 {
            let row = format!("database-row-{at}");
            if self.shows(&row) {
                rows.push(self.says(&row));
            }
        }
        rows
    }

    /// The one marked as shown.
    fn current(&mut self) -> String {
        let mut current = String::new();
        for at in 0..12 {
            for node in self.nodes(&format!("database-row-{at}")) {
                if node["aria"]["selected"] == true {
                    current = node["aria"]["label"]
                        .as_str()
                        .unwrap()
                        .replace('\u{a0}', " ");
                }
            }
        }
        current
    }
}

const ALL: [&str; 6] = [
    "public",
    "clientes, tabla, unas 1.200 filas",
    "pedidos, tabla, unas 3.400.000 filas",
    "resumen, vista",
    "ventas",
    "Líneas, tabla",
];

/// Its figures with the language's own spaces or points.
fn plain(rows: Vec<String>) -> Vec<String> {
    let plain = |row: String| row.replace([' ', '.'], "");
    rows.into_iter().map(plain).collect()
}

#[gpui_kit::test]
fn the_tables_go_by_schema_and_say_what_they_are(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    let wanted = ALL.map(String::from).to_vec();
    assert_eq!(plain(s.rows()), plain(wanted));
    s.click("database-row-2");
    assert!(s.current().starts_with("pedidos"));
    assert_eq!(s.says("database-table-name"), "pedidos");
    // Its schema folds, and stays so.
    s.click("database-row-0");
    assert_eq!(s.rows().len(), 3);
    s.click("database-row-0");
    assert_eq!(s.rows().len(), 6);
}

#[gpui_kit::test]
fn the_filter_leaves_the_ones_that_have_it(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-filter");
    s.write("LINEAS");
    s.until("only that one", |s| s.rows().len() == 2);
    assert_eq!(s.rows()[1], "Líneas, tabla");
    s.keys("secondary-a");
    s.write("nada");
    s.until("none", |s| s.shows("database-tree-none"));
    // Down goes on to the list.
    s.keys("secondary-a");
    s.write("e");
    s.until("some", |s| s.rows().len() > 2);
    s.keys("down enter");
    s.until("one is shown", |s| s.shows("database-table-name"));
}

#[gpui_kit::test]
fn the_arrows_go_through_it(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-row-1");
    assert_eq!(s.says("database-table-name"), "clientes");
    s.keys("down enter");
    assert_eq!(s.says("database-table-name"), "pedidos");
    s.keys("end enter");
    assert_eq!(s.says("database-table-name"), "Líneas");
    // From a table, left goes to its schema, and once there it folds it.
    s.keys("home down left left");
    assert_eq!(s.rows().len(), 3);
    s.keys("right");
    assert_eq!(s.rows().len(), 6);
}

#[gpui_kit::test]
fn asking_again_brings_what_there_is_now(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    let mut catalog = s.fake.catalog.lock().unwrap();
    catalog.tables.retain(|table| table.id.schema == "public");
    catalog.tables[2].id.name = "nueva".into();
    drop(catalog);
    s.click("database-refresh");
    s.until("the new one", |s| {
        s.rows().last().is_some_and(|row| row == "nueva, vista")
    });
    // With a single schema there is nothing to tell apart.
    assert_eq!(s.rows().len(), 3);
}
