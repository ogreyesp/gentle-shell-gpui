//! SQLite needs no server: every pragma it has, in each way of writing one,
//! over a file as each kind of journal leaves it.

use super::*;
use std::{collections::BTreeMap, fs, path::Path};

fn files(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let all = fs::read_dir(folder).unwrap().flatten();
    let one = |entry: fs::DirEntry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        (name, fs::read(entry.path()).unwrap())
    };
    all.map(one).collect()
}

#[test]
#[ignore = "takes some seconds"]
fn no_pragma_changes_a_file_or_a_setting() {
    for (sql, stays_open) in [
        ("", false),
        ("PRAGMA journal_mode = WAL;", false),
        (
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;",
            true,
        ),
    ] {
        let folder = crate::TestDir::new();
        let path = folder.0.join("a.db");
        let own = rusqlite::Connection::open(&path).unwrap();
        own.execute_batch(&format!(
            "PRAGMA foreign_keys = OFF; PRAGMA auto_vacuum = INCREMENTAL; {sql} \
             CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT, p REFERENCES t); \
             CREATE INDEX i ON t (a); \
             CREATE VIRTUAL TABLE f USING fts5(b); INSERT INTO f VALUES ('x'); \
             WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 5000) \
             INSERT INTO t SELECT x, hex(randomblob(20)), 9999 FROM n; \
             DELETE FROM t WHERE id > 100;"
        ))
        .unwrap();
        let names: Vec<String> = {
            let mut all = own.prepare("SELECT name FROM pragma_pragma_list").unwrap();
            let names = all.query_map([], |row| row.get(0)).unwrap();
            names.flatten().collect()
        };
        assert!(names.len() > 50);
        let _open = stays_open.then_some(own);
        let to = Connection {
            engine: Some(Engine::Sqlite),
            database: path.to_string_lossy().into_owned(),
            ..Connection::default()
        };
        let db = connect(&to, None).unwrap();
        let state = || {
            let settings = [
                "journal_mode",
                "query_only",
                "locking_mode",
                "cache_size",
                "synchronous",
                "writable_schema",
                "trusted_schema",
                "temp_store",
                "mmap_size",
                "foreign_keys",
                "user_version",
                "schema_version",
                "freelist_count",
                "wal_autocheckpoint",
                "busy_timeout",
                "secure_delete",
                "analysis_limit",
            ];
            let one = |name| ask(&*db, &format!("PRAGMA {name}")).map(|(taken, _)| taken.rows);
            (files(&folder.0), settings.map(one))
        };
        let before = state();
        let (mut ran, mut tried) = (0, 0);
        for name in &names {
            for text in [
                format!("PRAGMA {name}"),
                format!("PRAGMA main.{name}"),
                format!("PRAGMA \"{name}\"('t')"),
                format!("PRAGMA {name}(1)"),
                format!("PRAGMA temp.{name}(f)"),
                format!("PRAGMA {name} = t"),
                format!("PRAGMA {name} = 1"),
                format!("PRAGMA main.{name} = 'off'"),
                format!("EXPLAIN PRAGMA {name}"),
                format!("SELECT * FROM pragma_{name}"),
                format!("SELECT * FROM pragma_{name}('off')"),
                format!("SELECT * FROM pragma_{name}(1, 'main')"),
                format!("SELECT * FROM pragma_{name} WHERE arg = 'truncate'"),
                format!("SELECT * FROM pragma_{name} WHERE schema = 'main'"),
                format!("SELECT (SELECT 1 FROM pragma_{name}(x)) FROM (SELECT 'exclusive' AS x)"),
                format!("SELECT * FROM \"PRAGMA_{name}\"(0x10002)"),
            ] {
                tried += 1;
                ran += u32::from(db.run(&text, 10, &mut Taken::default()).is_ok());
                assert!(state() == before, "{text}: something changed");
            }
        }
        println!("{} pragmas, {tried} ways, {ran} ran", names.len());
        assert!(ran > 100);
        for name in [
            "table_info",
            "table_xinfo",
            "index_list",
            "foreign_key_list",
        ] {
            let [is, inside] = ["= t", "(t)"].map(|of| {
                let told = ask(&*db, &format!("PRAGMA {name} {of}"));
                told.unwrap().0.rows
            });
            assert!(!is.is_empty() && is == inside, "{name}");
        }
    }
}
