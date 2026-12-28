//! What needs no server: SQLite whole, and what is of every driver.

use super::*;
use gentle_core::{
    db::model::{ForeignKey, TableKind, Tls},
    table_query::{Cell, Column, Kind},
};
use std::{
    fs, io,
    net::TcpListener,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
    time::Instant,
};

/// Keeps the rows it is given, `most` batches of them.
pub(super) struct Taken {
    pub(super) columns: Vec<Column>,
    pub(super) rows: Vec<Vec<Cell>>,
    pub(super) batches: usize,
    pub(super) most: usize,
}

impl Default for Taken {
    fn default() -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
            batches: 0,
            most: usize::MAX,
        }
    }
}

impl RowSink for Taken {
    fn columns(&mut self, columns: &[Column]) {
        assert!(
            self.columns.is_empty() && self.rows.is_empty(),
            "told once, first"
        );
        self.columns = columns.into();
    }

    fn rows(&mut self, mut rows: Vec<Vec<Cell>>) -> bool {
        self.batches += 1;
        self.rows.append(&mut rows);
        self.batches < self.most
    }
}

impl Taken {
    /// As one text, to look at it.
    pub(super) fn text(&self) -> Vec<Vec<&str>> {
        fn text(cell: &Cell) -> &str {
            cell.as_deref().unwrap_or("NULL")
        }
        let rows = self.rows.iter();
        rows.map(|row| row.iter().map(text).collect()).collect()
    }

    pub(super) fn kinds(&self) -> Vec<Kind> {
        self.columns.iter().map(|column| column.kind).collect()
    }
}

pub(super) fn ask(db: &dyn Database, text: &str) -> Result<(Taken, Ran), DbProblem> {
    let mut taken = Taken::default();
    let ran = db.run(text, 10_000, &mut taken)?;
    Ok((taken, ran))
}

/// The first cell of what a question gives.
pub(super) fn one(db: &dyn Database, text: &str) -> String {
    let (taken, _) = ask(db, text).unwrap_or_else(|problem| panic!("{text}: {problem:?}"));
    taken.text()[0][0].into()
}

/// A folder of a test's own.
pub(super) struct Folder(PathBuf);

impl Folder {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("gsg-database-test-{}-{next}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The names of what is in it.
    fn names(&self) -> Vec<String> {
        let all = fs::read_dir(&self.0).unwrap().flatten();
        let mut all: Vec<String> = all
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        all.sort();
        all
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn to_file(path: PathBuf) -> Connection {
    Connection {
        engine: Some(Engine::Sqlite),
        database: path.to_string_lossy().into_owned(),
        ..Connection::default()
    }
}

/// A shop, in a file: composite keys, one to itself, a view, what SQLite
/// takes in any column, and texts of any language.
const SHOP: &str = r#"
    CREATE TABLE category (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE,
        parent INTEGER REFERENCES category);
    CREATE TABLE product (sku VARCHAR(20) NOT NULL, region CHAR(2) DEFAULT 'EU' NOT NULL,
        name TEXT, price DECIMAL(30, 10), added DATETIME, picture BLOB, weight REAL,
        category INTEGER REFERENCES Category (ID) ON DELETE SET NULL,
        double_price GENERATED ALWAYS AS (price * 2) VIRTUAL,
        PRIMARY KEY (region, sku));
    CREATE INDEX by_name ON product (name, lower(sku));
    CREATE TABLE sale (id INTEGER PRIMARY KEY, region TEXT, sku TEXT, much INT,
        FOREIGN KEY (region, sku) REFERENCES product);
    CREATE VIEW cheap AS SELECT sku, price FROM product WHERE price < 10;
    CREATE VIEW broken AS SELECT * FROM nowhere;
    CREATE TABLE "odd ""name" ("a;b" TEXT, "select" ANY);
    CREATE VIRTUAL TABLE notes USING fts5(body);
    CREATE VIRTUAL TABLE places USING rtree(id, x0, x1);
    INSERT INTO category VALUES (1, 'Té', NULL), (2, '緑茶 🍵', 1), (3, '', 1);
    INSERT INTO product VALUES
        ('a1', 'EU', 'Sencha', '1234567890.1234567890', '2026-01-02 10:11:12', x'00ff', 0.1, 2),
        ('a2', 'EU', NULL, 5, '2026-01-03', NULL, 1e300, NULL),
        ('a3', 'EU', '', 7, NULL, zeroblob(100), 2.0, 3);
    INSERT INTO sale VALUES (9007199254740993, 'EU', 'a1', 9223372036854775807);
    INSERT INTO "odd ""name" VALUES ('x', 1), ('y', 'two');
    INSERT INTO notes VALUES ('green tea'), ('black coffee');
    INSERT INTO places VALUES (1, 0, 5);
"#;

fn made(folder: &Folder, sql: &str) -> PathBuf {
    let path = folder.path("shop.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(sql).unwrap();
    db.close().unwrap();
    path
}

fn shop(folder: &Folder) -> Arc<dyn Database> {
    connect(&to_file(made(folder, SHOP)), None).unwrap()
}

#[test]
fn a_file_tells_all_it_holds() {
    let folder = Folder::new();
    let db = shop(&folder);
    let all = db.catalog().unwrap();
    assert_eq!(all.engine, Engine::Sqlite);
    assert!(all.version.starts_with("SQLite 3."));
    let names: Vec<&str> = all.tables.iter().map(|table| &*table.id.name).collect();
    assert_eq!(
        names,
        [
            "broken",
            "category",
            "cheap",
            "notes",
            "odd \"name",
            "places",
            "product",
            "sale"
        ]
    );
    let find = |name: &str| {
        all.tables
            .iter()
            .find(|table| table.id.name == name)
            .unwrap()
    };
    let product = find("product");
    assert_eq!(product.primary, ["region", "sku"]);
    let written: Vec<(&str, Kind, bool)> = product
        .fields
        .iter()
        .map(|field| (&*field.written, field.kind, field.nullable))
        .collect();
    assert_eq!(written[0], ("VARCHAR(20)", Kind::Text, false));
    assert_eq!(written[3], ("DECIMAL(30, 10)", Kind::Number, true));
    assert_eq!(written[4], ("DATETIME", Kind::Date, true));
    assert_eq!(product.fields[1].default.as_deref(), Some("'EU'"));
    assert_eq!(product.fields.last().unwrap().name, "double_price");
    let own = |foreign: &ForeignKey| -> (String, Vec<String>, Vec<String>) {
        (
            foreign.to.name.clone(),
            foreign.columns.clone(),
            foreign.to_columns.clone(),
        )
    };
    // Written in other capitals; without its columns; and to itself.
    assert_eq!(own(&product.foreign[0]).0, "category");
    let keys = |all: [&str; 2]| all.map(String::from).to_vec();
    assert_eq!(
        own(&find("sale").foreign[0]),
        (
            "product".into(),
            keys(["region", "sku"]),
            keys(["region", "sku"])
        )
    );
    assert_eq!(
        own(&find("category").foreign[0]),
        ("category".into(), vec!["parent".into()], vec!["id".into()])
    );
    assert_eq!(product.indexes.len(), 1);
    assert_eq!(product.indexes[0].columns, ["name", "(expression)"]);
    assert!(find("category").indexes[0].unique);
    assert_eq!(find("cheap").kind, TableKind::View);
    assert_eq!(find("cheap").fields.len(), 2);
    assert!(find("broken").fields.is_empty());

    for table in &all.tables {
        let mut detailed = db.details(&table.id).unwrap();
        if table.kind == TableKind::Table {
            assert!(detailed.rows.is_some(), "{}", table.id.name);
        }
        detailed.rows = table.rows;
        assert_eq!(&detailed, table);
    }
    assert_eq!(db.details(&find("product").id).unwrap().rows, Some(3));
    let none = TableId {
        schema: String::new(),
        name: "none".into(),
    };
    assert!(matches!(db.details(&none), Err(DbProblem::Other(_))));
}

#[test]
fn values_come_as_text_and_whole() {
    let folder = Folder::new();
    let db = shop(&folder);
    let (taken, ran) = ask(&*db, "SELECT * FROM product ORDER BY sku").unwrap();
    assert_eq!(
        ran,
        Ran {
            rows: 3,
            cut: false
        }
    );
    let rows = taken.text();
    assert_eq!(
        rows[0][2..7],
        [
            "Sencha",
            "1234567890.1234567",
            "2026-01-02 10:11:12",
            "0x00ff",
            "0.1"
        ]
    );
    // Nothing and an empty text aren't the same.
    assert_eq!((rows[1][2], rows[2][2]), ("NULL", ""));
    assert_eq!(rows[1][6], "1e300");
    assert!(rows[2][5].ends_with("… (100 bytes)"));
    use Kind::*;
    assert_eq!(
        taken.kinds(),
        [Text, Text, Text, Number, Date, Text, Number, Number, Number]
    );
    assert_eq!(one(&*db, "SELECT much FROM sale"), i64::MAX.to_string());
    assert_eq!(one(&*db, "SELECT id FROM sale"), "9007199254740993");
    assert_eq!(
        one(&*db, "SELECT name FROM category WHERE id = 2"),
        "緑茶 🍵"
    );
    assert_eq!(
        one(&*db, "SELECT body FROM notes WHERE notes MATCH 'tea'"),
        "green tea"
    );
    assert_eq!(one(&*db, "SELECT id FROM places WHERE x0 < 1"), "1");
    assert_eq!(one(&*db, "PRAGMA table_info(sale)"), "0");
    // What a column is, without a type, its values say.
    let (taken, _) = ask(&*db, "SELECT count(*), 'x', date('now') FROM sale").unwrap();
    assert_eq!(taken.kinds(), [Number, Text, Date]);
    let (taken, _) = ask(&*db, "SELECT \"select\" FROM \"odd \"\"name\"").unwrap();
    assert_eq!(taken.kinds(), [Text]);
    let (taken, ran) = ask(&*db, "SELECT * FROM sale WHERE false").unwrap();
    assert_eq!((taken.columns.len(), ran.rows), (4, 0));
}

#[test]
fn the_first_rows_of_any_table_have_their_text() {
    let folder = Folder::new();
    let db = shop(&folder);
    for table in db.catalog().unwrap().tables {
        if table.id.name != "broken" {
            ask(&*db, &db.peek(&table.id)).unwrap();
        }
    }
    let odd = TableId {
        schema: String::new(),
        name: "odd \"name".into(),
    };
    assert_eq!(db.peek(&odd), "SELECT * FROM \"odd \"\"name\" LIMIT 1000;");
}

#[test]
fn a_limit_is_kept_and_said() {
    let folder = Folder::new();
    let db = shop(&folder);
    let many = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n";
    let mut taken = Taken::default();
    let ran = db.run(many, 2500, &mut taken).unwrap();
    assert_eq!(
        ran,
        Ran {
            rows: 2500,
            cut: true
        }
    );
    assert_eq!(taken.rows.len(), 2500);
    assert!(taken.batches > 2, "they come as they are read");
}

#[test]
fn an_error_says_where_it_is() {
    let folder = Folder::new();
    let db = shop(&folder);
    let text = "  SELECT ñ, missing FROM sale";
    let Err(DbProblem::Query { said, at }) = ask(&*db, text) else {
        panic!("it isn't there")
    };
    assert!(said.contains("no such column"), "{said}");
    assert_eq!(at, Some(9));
    let Err(DbProblem::Query { at, .. }) = ask(&*db, "SELECT 1 FRM sale x y") else {
        panic!("it is wrong")
    };
    assert_eq!(at, Some(13));
    assert!(matches!(
        ask(&*db, "SELECT 1; SELECT 2"),
        Err(DbProblem::NotReading(_))
    ));
}

#[test]
fn what_runs_is_stopped_and_what_comes_after_is_not() {
    let folder = Folder::new();
    let db = shop(&folder);
    // With nothing under way it does nothing.
    db.cancel();
    let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) \
                   SELECT sum(i) FROM n";
    for _ in 0..3 {
        let stopping = db.clone();
        let stop = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            let start = Instant::now();
            stopping.cancel();
            start.elapsed()
        });
        assert!(matches!(ask(&*db, endless), Err(DbProblem::Cancelled)));
        assert!(stop.join().unwrap() < Duration::from_secs(1));
        assert_eq!(one(&*db, "SELECT 1"), "1");
    }
}

/// What there is, byte by byte.
fn copy_of(path: &PathBuf) -> Vec<u8> {
    fs::read(path).unwrap()
}

#[test]
fn nothing_is_written_with_the_guard_or_without_it() {
    let folder = Folder::new();
    let path = made(&folder, SHOP);
    let other = folder.path("other.db");
    rusqlite::Connection::open(&other)
        .and_then(|db| db.execute_batch("CREATE TABLE t (a)"))
        .unwrap();
    let new = folder.path("new.db");
    let (before, names) = (copy_of(&path), folder.names());
    let db = connect(&to_file(path.clone()), None).unwrap();
    let new = new.to_string_lossy();
    let other = other.to_string_lossy();
    let ways = [
        "INSERT INTO sale (id) VALUES (1)".to_string(),
        "UPDATE sale SET much = 0".into(),
        "DELETE FROM sale".into(),
        "REPLACE INTO sale (id) VALUES (1)".into(),
        "INSERT INTO sale (id) VALUES (1) RETURNING id".into(),
        "WITH a AS (SELECT 1) DELETE FROM sale".into(),
        "WITH a AS (SELECT 1) DELETE FROM sale RETURNING id".into(),
        "WITH a AS (SELECT 1) INSERT INTO sale (id) SELECT 5 FROM a".into(),
        "CREATE TABLE a (b)".into(),
        "CREATE TABLE a AS SELECT 1".into(),
        "CREATE TEMP TABLE a (b)".into(),
        "CREATE VIEW a AS SELECT 1".into(),
        "CREATE INDEX a ON sale (much)".into(),
        "CREATE TRIGGER a AFTER INSERT ON sale BEGIN SELECT 1; END".into(),
        "CREATE VIRTUAL TABLE a USING fts5(b)".into(),
        "DROP TABLE sale".into(),
        "DROP VIEW cheap".into(),
        "DROP INDEX by_name".into(),
        "ALTER TABLE sale ADD COLUMN a".into(),
        "ALTER TABLE sale RENAME TO a".into(),
        "REINDEX".into(),
        "ANALYZE".into(),
        "VACUUM".into(),
        format!("VACUUM INTO '{new}'"),
        format!("ATTACH '{new}' AS a"),
        format!("ATTACH '{other}' AS a"),
        format!("ATTACH 'file:{other}?mode=rwc' AS a"),
        "DETACH main".into(),
        "BEGIN".into(),
        "BEGIN IMMEDIATE".into(),
        "COMMIT".into(),
        "SAVEPOINT a".into(),
        "PRAGMA user_version = 7".into(),
        "PRAGMA application_id(7)".into(),
        "PRAGMA journal_mode = WAL".into(),
        "PRAGMA journal_mode = DELETE".into(),
        "PRAGMA query_only = OFF".into(),
        "PRAGMA writable_schema = ON".into(),
        "PRAGMA wal_checkpoint(TRUNCATE)".into(),
        "PRAGMA incremental_vacuum".into(),
        "PRAGMA optimize".into(),
        "PRAGMA temp_store_directory = '/tmp'".into(),
        "INSERT INTO notes (notes) VALUES ('optimize')".into(),
        "INSERT INTO places VALUES (2, 0, 1)".into(),
        "DELETE FROM places_node".into(),
        "UPDATE sqlite_schema SET sql = ''".into(),
        "SELECT load_extension('/tmp/a')".into(),
        "SELECT fts3_tokenizer('a', x'00')".into(),
        "SELECT 1; DELETE FROM sale".into(),
        "SELECT 1; COMMIT; DROP TABLE sale".into(),
        "/* SELECT */ DELETE FROM sale".into(),
        "EXPLAIN DELETE FROM sale; DELETE FROM sale".into(),
    ];
    for way in &ways {
        let guarded = db.run(way, 10, &mut Taken::default());
        assert!(
            matches!(guarded, Err(DbProblem::NotReading(_))),
            "{way}: {guarded:?}"
        );
        let alone = db.run_unguarded(way, 10, &mut Taken::default());
        assert!(alone.is_err(), "{way}: {alone:?}");
        // One of them said that it doesn't write, and it still doesn't.
        assert_eq!(one(&*db, "SELECT count(*) FROM sale"), "1", "{way}");
        assert_eq!(copy_of(&path), before, "{way}");
        assert_eq!(folder.names(), names, "{way}");
    }
    assert!(ways.len() >= 40);
    drop(db);
    assert_eq!(copy_of(&path), before);
    assert_eq!(folder.names(), names);
}

#[test]
fn the_pragmas_that_tell_run_and_change_nothing() {
    let folder = Folder::new();
    let path = made(&folder, SHOP);
    let (before, names) = (copy_of(&path), folder.names());
    let db = connect(&to_file(path.clone()), None).unwrap();
    let mut fails = Vec::new();
    for (name, is) in [
        ("journal_mode", "delete"),
        ("main.journal_mode", "delete"),
        ("cache_size", "-2000"),
        ("synchronous", "2"),
        ("foreign_keys", "1"),
        ("busy_timeout", "3000"),
        ("locking_mode", "normal"),
        ("temp_store", "2"),
        ("query_only", "1"),
        ("wal_autocheckpoint", "1000"),
        ("journal_size_limit", "-1"),
        ("writable_schema", "0"),
        ("page_count", ""),
        ("max_page_count", ""),
        ("mmap_size", ""),
        ("data_version", ""),
    ] {
        match ask(&*db, &format!("PRAGMA {name}")) {
            Ok((taken, _)) if is.is_empty() || taken.text()[0][0] == is => {}
            ended => fails.push((name, ended.map(|(taken, _)| format!("{:?}", taken.text())))),
        }
    }
    // Of nothing to say, in a file as good as this one.
    let checked = ask(&*db, "PRAGMA foreign_key_check").map(|(_, ran)| ran.rows);
    drop(db);
    assert!(fails.is_empty(), "{fails:#?}");
    assert_eq!(checked, Ok(0));
    assert_eq!((copy_of(&path), folder.names()), (before, names));
}

#[test]
fn a_file_that_another_program_writes_is_read() {
    let folder = Folder::new();
    let path = folder.path("the wal ñ%41?#.db");
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE t (a); INSERT INTO t VALUES (1)")
        .unwrap();
    let db = connect(&to_file(path.clone()), None).unwrap();
    assert_eq!(one(&*db, "SELECT count(*) FROM t"), "1");
    writer.execute_batch("INSERT INTO t VALUES (2)").unwrap();
    assert_eq!(one(&*db, "SELECT count(*) FROM t"), "2");
    drop(writer);
    drop(db);
    // Closed by its writer, and asked alone: nothing stays beside it.
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("INSERT INTO t VALUES (3)").unwrap();
    writer.close().unwrap();
    let names = folder.names();
    let db = connect(&to_file(path.clone()), None).unwrap();
    assert_eq!(one(&*db, "SELECT count(*) FROM t"), "3");
    assert_eq!(folder.names(), names);
    // Somebody writes it again while it is open here.
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("INSERT INTO t VALUES (4)").unwrap();
    assert_eq!(one(&*db, "SELECT count(*) FROM t"), "4");
    drop(writer);
    drop(db);
}

/// What is written meanwhile is beside the file, and not beside its links.
#[cfg(unix)]
#[test]
fn a_link_to_a_file_that_is_written_is_that_file() {
    let folder = Folder::new();
    let path = folder.path("real.db");
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE t (a); INSERT INTO t VALUES (1)")
        .unwrap();
    writer
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    writer
        .execute_batch("INSERT INTO t VALUES (2), (3)")
        .unwrap();
    let (link, other) = (folder.path("link.db"), Folder::new());
    let far = other.path("far.db");
    std::os::unix::fs::symlink("real.db", &link).unwrap();
    std::os::unix::fs::symlink(&link, &far).unwrap();
    for path in [&path, &link, &far] {
        let db = connect(&to_file(path.clone()), None).unwrap();
        assert_eq!(one(&*db, "SELECT count(*) FROM t"), "3", "{path:?}");
    }
    assert_eq!(other.names(), ["far.db"]);
}

#[test]
fn what_is_no_database_says_so() {
    let folder = Folder::new();
    let text = folder.path("notes.txt");
    fs::write(&text, "nothing of a database here, only words\n".repeat(50)).unwrap();
    for path in [folder.path("none.db"), folder.0.clone(), text] {
        let opened = connect(&to_file(path), None).err();
        assert!(
            matches!(opened, Some(DbProblem::Unreachable(_))),
            "{opened:?}"
        );
    }
    // It isn't made by being asked for.
    assert_eq!(folder.names(), ["notes.txt"]);
    assert!(matches!(
        connect(&Connection::default(), None).err(),
        Some(DbProblem::Other(_))
    ));
}

#[test]
fn a_thousand_tables_are_told_at_once() {
    let folder = Folder::new();
    let many: String = (0..1000)
        .map(|n| {
            format!(
                "CREATE TABLE t{n} (id INTEGER PRIMARY KEY, a TEXT, b INT REFERENCES t{}, \
                 c REAL, d TEXT UNIQUE);",
                n / 2
            )
        })
        .collect();
    let path = made(&folder, &format!("BEGIN;{many}COMMIT;"));
    let db = connect(&to_file(path), None).unwrap();
    let start = Instant::now();
    let all = db.catalog().unwrap();
    println!("SQLite, 1,000 tables: {:?}", start.elapsed());
    assert_eq!(all.tables.len(), 1000);
    assert!(all.tables.iter().all(|table| table.foreign.len() == 1));
    assert!(start.elapsed() < Duration::from_secs(2));
}

/// The engines that are reached by a network.
const SERVERS: [Engine; 3] = [Engine::Postgres, Engine::MySql, Engine::Mongo];
const PASSWORD: &str = "hunter2-Ñ@/:x";

/// Neither as it is nor as an address writes it.
pub(super) fn assert_clean(said: &str) {
    for way in [PASSWORD, "hunter2", "%C3%91%40", "%c3%91%40"] {
        assert!(!said.contains(way), "{said}");
    }
}

#[test]
fn nobody_there_is_said_without_the_password() {
    // A port that was free just now.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let secret = Secret::new(PASSWORD);
    for engine in SERVERS {
        for (host, tls) in [
            ("127.0.0.1", Tls::Off),
            ("127.0.0.1", Tls::Verify),
            ("nobody.invalid", Tls::Require),
        ] {
            let to = Connection {
                engine: Some(engine),
                host: host.into(),
                port: Some(port),
                user: "ana".into(),
                database: "shop".into(),
                tls,
                ..Connection::default()
            };
            let Err(problem) = connect(&to, Some(&secret)) else {
                panic!("nobody is there")
            };
            assert!(
                matches!(problem, DbProblem::Unreachable(_)),
                "{engine:?} at {host}: {problem:?}"
            );
            assert_clean(&format!("{problem:?}"));
        }
        // The whole address in the place of the host.
        let to = Connection {
            engine: Some(engine),
            host: format!("ana:{PASSWORD}@127.0.0.1"),
            ..Connection::default()
        };
        let problem = connect(&to, Some(&secret)).err().unwrap();
        assert_clean(&format!("{problem:?}"));
    }
}

#[test]
fn a_server_that_speaks_nonsense_or_nothing_is_left() {
    let secret = Secret::new(PASSWORD);
    let calls = |answer: Option<&'static [u8]>| {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        thread::spawn(move || {
            let mut open = Vec::new();
            for call in server.incoming().flatten() {
                if let Some(answer) = answer {
                    let _ = io::Write::write_all(&mut &call, answer);
                }
                open.push(call);
            }
        });
        port
    };
    let all: Vec<_> = SERVERS
        .into_iter()
        .flat_map(|engine| {
            let nonsense = calls(Some(b"hunter2 nothing that anybody understands \xff\xff\n"));
            [(engine, nonsense), (engine, calls(None))]
        })
        .map(|(engine, port)| {
            let secret = Secret::new(secret.reveal());
            thread::spawn(move || {
                let to = Connection {
                    engine: Some(engine),
                    host: "127.0.0.1".into(),
                    port: Some(port),
                    user: "ana".into(),
                    tls: Tls::Off,
                    ..Connection::default()
                };
                let start = Instant::now();
                let problem = connect(&to, Some(&secret)).err().expect("it is no server");
                assert!(start.elapsed() < Duration::from_secs(14), "{engine:?}");
                assert_clean(&format!("{problem:?}").replace("hunter2 nothing", ""));
            })
        })
        .collect();
    for one in all {
        one.join().unwrap();
    }
}
