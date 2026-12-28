use super::*;
use crate::db::model::{Field, TableId, TableInfo, TableKind};
use crate::table_query::Kind;

fn table(schema: &str, name: &str, columns: &[&str]) -> TableInfo {
    let field = |name: &&str| Field {
        name: name.to_string(),
        written: "integer".into(),
        kind: Kind::Number,
        nullable: true,
        default: None,
        comment: None,
        values: Vec::new(),
        presence: None,
    };
    TableInfo {
        id: TableId {
            schema: schema.into(),
            name: name.into(),
        },
        fields: columns.iter().map(field).collect(),
        ..Default::default()
    }
}

fn shop(engine: Engine) -> Catalog {
    let tables = match engine {
        Engine::Mongo => vec![
            TableInfo {
                kind: TableKind::Collection,
                ..table("", "pedidos", &["_id", "estado", "cliente.nombre"])
            },
            table("", "productos", &["_id", "precio"]),
        ],
        _ => vec![
            table("public", "clientes", &["id", "nombre", "País", "order"]),
            table("public", "pedidos", &["id", "cliente_id", "total"]),
            table("ventas", "Líneas", &["pedido", "total"]),
            table("ventas", "resumen", &["mes"]),
        ],
    };
    Catalog {
        engine,
        version: String::new(),
        tables,
        could_write: false,
    }
}

/// What is offered where the `|` is, as it would be written.
fn offered(engine: Engine, text: &str) -> Vec<String> {
    let found = at_mark(engine, text);
    found.items.into_iter().map(|item| item.insert).collect()
}

fn at_mark(engine: Engine, text: &str) -> Completion {
    let cursor = text.find('|').expect("a cursor");
    complete(&shop(engine), &text.replacen('|', "", 1), cursor)
}

/// The text once the first thing offered is chosen.
fn chosen(engine: Engine, text: &str) -> String {
    let found = at_mark(engine, text);
    let mut text = text.replacen('|', "", 1);
    text.replace_range(found.range, &found.items[0].insert);
    text
}

/// The statement where the `|` is.
fn under(engine: Engine, text: &str) -> String {
    let cursor = text.find('|').expect("a cursor");
    let text = text.replacen('|', "", 1);
    text[statement_at(engine, &text, cursor)].to_string()
}

#[test]
fn the_statement_is_the_one_under_the_cursor() {
    use Engine::*;
    let two = "SELECT 1;\n\nSELECT 2;\n";
    for (at, wanted) in [
        (0, "SELECT 1"),
        (9, "SELECT 1"),
        (11, "SELECT 2"),
        (21, "SELECT 2"),
    ] {
        assert_eq!(&two[statement_at(Postgres, two, at)], wanted, "{at}");
    }
    // At the end of all, after a line, it is still the last one.
    assert_eq!(under(Postgres, "SELECT 1;\nSELECT 2;\n|"), "SELECT 2");
    assert_eq!(under(Postgres, "  -- nothing\n|"), "");
    assert_eq!(under(Postgres, "|\n\nSELECT 3"), "SELECT 3");
    // What is in quotes or in a comment parts nothing.
    assert_eq!(under(Postgres, "SELECT ';|'; SELECT 2"), "SELECT ';'");
    assert_eq!(
        under(Postgres, "SELECT 1 /* ; */ + 1|; SELECT 2"),
        "SELECT 1 /* ; */ + 1"
    );
    assert_eq!(
        under(Postgres, "SELECT $a$ ; | $a$; SELECT 2"),
        "SELECT $a$ ;  $a$"
    );
    assert_eq!(under(MySql, r"SELECT '\';|'; SELECT 2"), r"SELECT '\';'");
    assert_eq!(under(Sqlite, "SELECT [a;b]|; SELECT 2"), "SELECT [a;b]");
    // One with no end takes the rest, and nothing breaks.
    assert_eq!(under(Postgres, "SELECT 'a; b|"), "SELECT 'a; b");
    assert_eq!(under(Postgres, "SELECT 'ñ;|"), "SELECT 'ñ;");
}

#[test]
fn for_mongo_it_is_the_object_under_the_cursor() {
    let one = r#"{"collection": "a", "filter": {"b": "}"}}"#;
    let two = format!("{one}\n\n{{\"collection\": \"c\"}}\n");
    let text = |at| &two[statement_at(Engine::Mongo, &two, at)];
    assert_eq!(text(0), one);
    assert_eq!(text(one.len()), one);
    assert_eq!(text(one.len() + 4), "{\"collection\": \"c\"}");
    assert_eq!(text(two.len()), "{\"collection\": \"c\"}");
    assert_eq!(under(Engine::Mongo, "{\"a\": |"), "{\"a\":");
}

/// What is of its console goes whole, to be told so: not only its `{}`.
#[test]
fn an_order_of_mongosh_is_whole() {
    use Engine::Mongo;
    for text in [
        "db.user.find({|})",
        "db.user.find(\n  { a: 1 },|\n  { b: 1 }\n).sort({ a: 1 })",
        "show collections|",
    ] {
        assert_eq!(under(Mongo, text), text.replace('|', ""));
    }
    let one = r#"{"collection": "a"}"#;
    let both = format!("{one}\ndb.b.find({{}})\n\n{one}\n");
    let at = |at| &both[statement_at(Mongo, &both, at)];
    assert_eq!(at(3), one);
    assert_eq!(at(one.len() + 12), "db.b.find({})");
    assert_eq!(at(both.len() - 3), one);
}

#[test]
fn tables_are_offered_where_a_table_goes() {
    use Engine::Postgres;
    let offers = offered(Postgres, "SELECT * FROM |");
    // The ones of the usual schema without it, the others with it, quoted
    // when their name asks for it.
    assert_eq!(
        offers[..4],
        ["clientes", "pedidos", "ventas.\"Líneas\"", "ventas.resumen"]
    );
    assert!(offers.contains(&"ventas".to_string()), "and the schemas");
    assert_eq!(
        offered(Postgres, "SELECT * FROM pe|")[0],
        "pedidos",
        "what begins so goes first"
    );
    assert_eq!(
        chosen(Postgres, "select * from CLI|"),
        "select * from clientes"
    );
    // The word is taken whole when the cursor is in the middle.
    assert_eq!(
        chosen(Postgres, "select * from pe|xx where 1"),
        "select * from pedidos where 1"
    );
    assert_eq!(
        offered(Postgres, "SELECT * FROM a, clientes c JOIN |")[0],
        "clientes"
    );
    assert_eq!(
        offered(Postgres, "SELECT * FROM ventas.|"),
        ["\"Líneas\"", "resumen"]
    );
    assert_eq!(
        chosen(Postgres, "SELECT * FROM \"Lí|"),
        "SELECT * FROM ventas.\"Líneas\""
    );
}

#[test]
fn columns_are_offered_after_an_alias_or_a_name() {
    use Engine::*;
    let columns = ["id", "nombre", "\"País\"", "\"order\""];
    for text in [
        "SELECT c.| FROM clientes c",
        "SELECT c.| FROM public.clientes AS c WHERE 1 = 1",
        "SELECT clientes.| FROM clientes",
        "SELECT * FROM pedidos p JOIN clientes c ON c.|",
        "SELECT 1; SELECT * FROM clientes C WHERE c.|",
    ] {
        assert_eq!(offered(Postgres, text), columns, "{text}");
    }
    assert_eq!(
        offered(MySql, "SELECT c.| FROM clientes c"),
        ["id", "nombre", "País", "`order`"]
    );
    assert_eq!(
        offered(Postgres, "SELECT c.no| FROM clientes c"),
        ["nombre"]
    );
    assert_eq!(
        chosen(Postgres, "SELECT c.pa| FROM clientes c"),
        "SELECT c.\"País\" FROM clientes c"
    );
    // An alias of another statement is nobody here.
    assert!(offered(Postgres, "SELECT * FROM clientes c; SELECT c.|").is_empty());
}

#[test]
fn the_columns_of_the_tables_in_use_go_before_the_words() {
    use Engine::Postgres;
    let offers = offered(Postgres, "SELECT n| FROM clientes");
    assert_eq!(offers[0], "nombre");
    assert!(offers.contains(&"NOT".to_string()) || offers.contains(&"not".to_string()));
    // One that two tables have says whose it is.
    let offers = offered(Postgres, "SELECT i| FROM clientes c JOIN pedidos ON 1 = 1");
    assert_eq!(offers[..2], ["c.id", "pedidos.id"]);
    let found = at_mark(Postgres, "SELECT tot| FROM pedidos");
    assert_eq!(found.items[0].detail.as_deref(), Some("integer · pedidos"));
    assert_eq!(found.items[0].what, What::Column);
}

#[test]
fn words_are_the_ones_of_the_dialect_as_they_are_being_written() {
    use Engine::*;
    assert_eq!(chosen(Postgres, "SEL|"), "SELECT");
    assert_eq!(chosen(Postgres, "sel|"), "select");
    assert!(offered(Postgres, "SELECT 1 WHERE a IL|").contains(&"ILIKE".to_string()));
    assert!(offered(MySql, "SELECT 1 WHERE a IL|").is_empty());
    assert!(offered(MySql, "SHO|").contains(&"SHOW".to_string()));
    assert!(offered(Sqlite, "PRAG|").contains(&"PRAGMA".to_string()));
    // Only to read: nothing that writes is offered.
    for word in ["INS|", "UPD|", "DEL|", "DRO|", "ALT|", "TRUN|"] {
        assert_eq!(offered(Postgres, word), [""; 0], "{word}");
    }
}

#[test]
fn it_opens_by_itself_only_when_it_has_something_to_say() {
    use Engine::Postgres;
    let opens = |text| at_mark(Postgres, text).by_itself;
    assert!(opens("SELECT * FROM |"));
    assert!(opens("SELECT c.| FROM clientes c"));
    assert!(opens("SELECT no| FROM clientes"));
    assert!(!opens("SELECT | FROM clientes"), "it was only a space");
    assert!(!opens("|"));
    assert!(!opens("SELECT * FROM clientes c|"), "it is its alias");
    assert!(opens("SELECT * FROM clientes wh|"));
    // In a text, a comment or a number there is nothing to complete, nor in
    // what is written whole already: Enter goes on to the next line.
    for text in [
        "SELECT 'cli|'",
        "SELECT 1 -- cli|",
        "SELECT 12|",
        "SELECT * FROM clientes|",
        "SELECT|",
    ] {
        assert!(at_mark(Postgres, text).items.is_empty(), "{text}");
    }
}

#[test]
fn a_name_is_quoted_only_when_its_dialect_asks_for_it() {
    use Engine::*;
    for (engine, name, wanted) in [
        (Postgres, "pedidos", "pedidos"),
        (Postgres, "Pedidos", "\"Pedidos\""),
        (Postgres, "select", "\"select\""),
        (Postgres, "a\"b", "\"a\"\"b\""),
        (Postgres, "2026", "\"2026\""),
        (MySql, "Pedidos", "Pedidos"),
        (MySql, "a b", "`a b`"),
        (MySql, "a`b", "`a``b`"),
        (Sqlite, "Order", "\"Order\""),
        (Mongo, "a b", "a b"),
    ] {
        assert_eq!(quoted(engine, name), wanted);
    }
}

#[test]
fn mongo_offers_its_form_the_collections_and_their_fields() {
    let offers = |text| offered(Engine::Mongo, text);
    assert_eq!(
        offers(r#"{"|"}"#),
        [
            "collection",
            "filter",
            "projection",
            "sort",
            "limit",
            "pipeline"
        ]
    );
    assert_eq!(offers(r#"{"collection": "|"}"#), ["pedidos", "productos"]);
    assert_eq!(
        chosen(Engine::Mongo, r#"{"collection": "ped|"}"#),
        r#"{"collection": "pedidos"}"#
    );
    let fields = offers(r#"{"collection": "pedidos", "filter": {"|"}}"#);
    assert_eq!(fields[..3], ["_id", "estado", "cliente.nombre"]);
    assert!(fields.contains(&"$or".to_string()));
    let inside = offers(r#"{"collection": "pedidos", "filter": {"estado": {"$i|"}}}"#);
    assert_eq!(inside[0], "$in");
    assert_eq!(
        offers(r#"{"collection": "pedidos", "pipeline": [{"$group": {"_id": "$est|"}}]}"#),
        ["$estado"]
    );
    assert_eq!(
        offers(r#"{"collection": "pedidos", "pipeline": [{"$mat|"}]}"#),
        ["$match"]
    );
    // What a stage would write isn't offered.
    assert_eq!(
        offers(r#"{"collection": "pedidos", "pipeline": [{"$ou|"}]}"#),
        [""; 0]
    );
    assert_eq!(offers(r#"{"collection": |}"#), [""; 0]);
}

#[test]
fn a_new_query_of_mongo_begins_with_an_example_that_runs() {
    let catalog = shop(Engine::Mongo);
    let text = starter(Engine::Mongo, catalog.tables.first());
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["collection"], "pedidos");
    assert_eq!(value["limit"], 100);
    assert_eq!(starter(Engine::Postgres, catalog.tables.first()), "");
    let none = starter(Engine::Mongo, None);
    assert!(serde_json::from_str::<serde_json::Value>(&none).is_ok());
}

#[test]
fn an_error_marks_a_word_of_the_text() {
    let text = "SELECT nmbre\nFROM clientes ñu";
    assert_eq!(&text[word_from(text, 7)], "nmbre");
    assert_eq!(&text[word_from(text, 9)], "nmbre");
    assert_eq!(&text[word_from(text, 6)], "nmbre", "the next one");
    // At the end, or past it, the last one.
    assert_eq!(&text[word_from(text, text.len())], "ñu");
    assert_eq!(&text[word_from(text, 999)], "ñu");
    // In the middle of a letter nothing breaks.
    let inside = text.find('ñ').unwrap() + 1;
    assert_eq!(&text[word_from(text, inside)], "ñu");
    assert_eq!(&"a ) b"[word_from("a ) b", 2)], ")");
    assert_eq!(word_from("", 3), 0..0);
    assert_eq!(line_and_column(text, 7), (1, 8));
    assert_eq!(line_and_column(text, 13), (2, 1));
    assert_eq!(line_and_column(text, 999), (2, 17));
}
