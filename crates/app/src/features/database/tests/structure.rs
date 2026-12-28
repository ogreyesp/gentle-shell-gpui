//! What a table is, its first rows, and its place in the diagram.

use super::*;

#[gpui_kit::test]
fn a_table_says_its_columns_its_keys_and_who_points_to_it(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-row-1");
    assert_eq!(s.says("database-column-0"), "id, bigint, clave primaria");
    assert_eq!(
        s.says("database-column-1"),
        "nombre, text, admite NULL, Como lo escribe"
    );
    assert_eq!(
        s.says("database-column-2"),
        "pais, pais_t, por defecto 'ES', valores: ES, PT"
    );
    assert_eq!(
        s.says("database-index-0"),
        "clientes_nombre, nombre, pais, único"
    );
    assert_eq!(s.says("database-incoming-0"), "pedidos (cliente_id)");
    // From one to the other, by its key.
    s.click("database-incoming-0");
    assert_eq!(s.says("database-table-name"), "pedidos");
    assert_eq!(s.says("database-foreign-1-0"), "Ir a clientes (id)");
    s.click("database-foreign-1-0");
    assert_eq!(s.says("database-table-name"), "clientes");
}

#[gpui_kit::test]
fn what_the_catalog_left_out_is_asked_for(cx: &mut TestAppContext) {
    let mut s = screen(cx);
    let mut catalog = s.fake.catalog.lock().unwrap();
    catalog.engine = Engine::Mongo;
    catalog.version = "MongoDB 8.0".into();
    catalog.tables = vec![TableInfo {
        id: id("", "pedidos"),
        kind: TableKind::Collection,
        ..Default::default()
    }];
    drop(catalog);
    s.click("database-connect-c-1");
    s.until("its collections", |s| s.shows("database-row-0"));
    assert_eq!(s.says("database-row-0"), "pedidos, colección");
    let mut catalog = s.fake.catalog.lock().unwrap();
    catalog.tables[0].fields = vec![Field {
        presence: Some(0.82),
        ..field("cliente.nombre", "string", Kind::Text)
    }];
    drop(catalog);
    s.click("database-row-0");
    s.until("its fields", |s| s.shows("database-column-0"));
    assert_eq!(
        s.says("database-column-0"),
        "cliente.nombre, string, en el 82 % de la muestra"
    );
    assert!(s.shows("database-sample"));
}

#[gpui_kit::test]
fn its_first_rows_come_when_they_are_asked_for(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-row-1");
    assert!(s.fake.ran().is_empty());
    s.click("database-tab-data");
    s.until("its rows", |s| s.cells() == ["1", "2", "3"]);
    assert_eq!(s.fake.ran(), ["PEEK public.clientes"]);
    // Back to them, they are the same ones; for another table, others.
    s.click("database-tab-structure");
    s.click("database-tab-data");
    assert_eq!(s.fake.ran().len(), 1);
    s.click("database-row-2");
    s.until("the others", |s| s.fake.ran().len() == 2);
    assert_eq!(s.fake.ran()[1], "PEEK public.pedidos");
    s.until("their rows", |s| s.cells().len() == 3);
    s.click("database-data-again");
    s.until("again", |s| s.fake.ran().len() == 3);
}

/// Another one asked for while the first is on its way takes its place.
#[gpui_kit::test]
fn the_rows_shown_are_of_the_last_table_asked_for(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-row-1");
    s.fake.hold();
    s.click("database-tab-data");
    s.until("it asks", |s| s.fake.ran().len() == 1);
    s.click("database-row-2");
    s.fake.let_go();
    s.until("the last one", |s| {
        s.fake.ran().last().unwrap() == "PEEK public.pedidos" && s.cells().len() == 3
    });
}

#[gpui_kit::test]
fn the_diagram_is_of_all_of_them_or_from_one(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-tab-diagram");
    assert!(s.shows("db-diagram"));
    s.click("database-row-2");
    assert_eq!(s.says("database-table-name"), "pedidos");
    s.click("database-see-diagram");
    assert!(s.shows("db-diagram"));
    s.wait(1_000);
    // Its places are kept with the rest.
    assert!(s.files().contains("\"diagram\""));
    // It has the keyboard, and the rows of the table chosen are a key away.
    s.keys("enter");
    s.until("its rows", |s| s.fake.ran() == ["PEEK public.pedidos"]);
}

/// A query to go on from, with the text its database writes.
#[gpui_kit::test]
fn a_table_gives_a_query_to_go_on_from(cx: &mut TestAppContext) {
    let mut s = connected(cx);
    s.click("database-row-1");
    s.click("database-see-query");
    s.until("its text", |s| {
        s.tree().to_string().contains("PEEK public.clientes") && s.shows("database-editor")
    });
    assert!(s.fake.ran().is_empty(), "and it doesn't run");
}
