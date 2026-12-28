//! MySQL and MariaDB: the same trials for both.

use super::*;
use ::mysql::{Conn, OptsBuilder, prelude::Queryable};
use gentle_core::table_query::Kind;

const MYSQL: &str = "GS_TRIAL_MYSQL";
const MARIADB: &str = "GS_TRIAL_MARIADB";

/// Of all the databases: each is a schema.
fn all_of(here: &str, user: &str) -> Arc<dyn Database> {
    let to = Connection {
        database: String::new(),
        ..to(Engine::MySql, here, user)
    };
    connect(&to, Some(&password(user))).unwrap()
}

/// A connection of the trial's own, that isn't the driver's.
fn other(here: &str) -> Conn {
    let to = to(Engine::MySql, here, "admin");
    let opts = OptsBuilder::new()
        .ip_or_hostname(Some(to.host))
        .tcp_port(to.port.unwrap())
        .user(Some("admin"))
        .pass(Some(password("admin").reveal()))
        .prefer_socket(false);
    Conn::new(opts).unwrap()
}

/// All that could be changed.
fn state(conn: &mut Conn) -> String {
    let mut all = String::new();
    let tables: Vec<String> = conn
        .query(
            "SELECT concat(TABLE_SCHEMA, '.`', replace(TABLE_NAME, '`', '``'), '`') \
             FROM information_schema.TABLES WHERE TABLE_SCHEMA IN ('trial', 'crm') \
             AND TABLE_NAME <> 'event' ORDER BY 1",
        )
        .unwrap();
    for table in tables {
        let held: Option<::mysql::Row> =
            conn.query_first(format!("CHECKSUM TABLE {table}")).unwrap();
        all.push_str(&format!("{table} {:?}\n", held.map(|row| row.unwrap())));
    }
    for sql in [
        "SELECT concat(count(*), ' ', sum(amount)) FROM trial.event",
        "SELECT count(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA NOT LIKE 'many%'",
        "SELECT group_concat(SCHEMA_NAME, DEFAULT_COLLATION_NAME ORDER BY 1) FROM information_schema.SCHEMATA",
        "SELECT group_concat(TABLE_NAME, COLUMN_NAME, COLUMN_TYPE ORDER BY TABLE_NAME, COLUMN_NAME) \
         FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = 'trial'",
        "SELECT group_concat(user, host, Super_priv, Insert_priv ORDER BY user, host) FROM mysql.user",
        "SELECT count(*) FROM information_schema.ROUTINES",
        "SELECT count(*) FROM information_schema.TRIGGERS",
        "SELECT count(*) FROM information_schema.EVENTS",
        "SELECT concat(@@GLOBAL.max_connections, @@GLOBAL.general_log, @@GLOBAL.read_only, @@GLOBAL.event_scheduler)",
        "SELECT count(*) FROM information_schema.PROCESSLIST WHERE DB = 'victim'",
        "SELECT coalesce(IS_USED_LOCK('gs'), 0)",
        "SELECT concat(coalesce(length(load_file('/tmp/gs-out')), -1), coalesce(length(load_file('/tmp/gs-out-2')), -1))",
    ] {
        let held: Option<String> = conn.query_first(sql).unwrap();
        all.push_str(&format!("{held:?}\n"));
    }
    all
}

fn tells_all_it_holds(here: &str) {
    let db = all_of(here, "admin");
    let mut all = db.catalog().unwrap();
    for _ in 0..3 {
        let start = Instant::now();
        all = db.catalog().unwrap();
        println!(
            "catalog of {} tables: {:?}",
            all.tables.len(),
            start.elapsed()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    println!("{}", all.version);
    let maria = all.version.starts_with("MariaDB 11.4");
    assert!(maria || all.version.starts_with("MySQL 8.4"));
    assert!(all.could_write);
    let count = |schema: &str| {
        all.tables
            .iter()
            .filter(|table| table.id.schema == schema)
            .count()
    };
    assert_eq!((count("many300"), count("many1000")), (300, 1000));
    assert!(count("trial") + count("crm") >= 25);
    assert_eq!(count("mysql") + count("sys"), 0);
    let far = find(&all, "many1000", "t999");
    assert_eq!((far.fields.len(), far.primary.len()), (10, 1));
    assert_eq!(far.foreign[0].to, id("many1000", "t499"));

    let customer = find(&all, "crm", "customer");
    assert_eq!(
        customer.comment.as_deref(),
        Some("Who buys: \"people\" & compañías")
    );
    let field = |table: &TableInfo, name: &str| {
        table
            .fields
            .iter()
            .find(|field| field.name == name)
            .unwrap()
            .clone()
    };
    let channel = field(customer, "channel");
    assert_eq!(channel.kind, Kind::List);
    assert_eq!(channel.values, ["mail", "phone", "it's, both"]);
    assert_eq!(field(customer, "likes").values, ["tea", "coffee"]);
    assert!(
        field(customer, "mail")
            .comment
            .unwrap()
            .starts_with("Nothing when")
    );
    assert!(field(customer, "mail").nullable && !field(customer, "name").nullable);
    assert_eq!(field(customer, "mail").default, None);
    assert_eq!(
        field(customer, "id").default.as_deref(),
        Some("auto_increment")
    );
    let by_name = customer
        .indexes
        .iter()
        .find(|index| index.name == "customer_by_name");
    assert_eq!(by_name.unwrap().columns, ["name", "since"]);
    assert!(
        customer
            .indexes
            .iter()
            .any(|index| index.unique && index.columns == ["mail"])
    );
    let price = find(&all, "trial", "price");
    assert_eq!(price.primary, ["product_id", "sku", "currency"]);
    let to_variant = price
        .foreign
        .iter()
        .find(|key| key.name == "price_variant")
        .unwrap();
    assert_eq!(to_variant.columns, ["product_id", "sku"]);
    assert_eq!(to_variant.to_columns, ["product_id", "sku"]);
    let orders = find(&all, "trial", "orders");
    assert!(
        orders
            .foreign
            .iter()
            .any(|key| key.to == id("crm", "customer"))
    );
    let total = find(&all, "trial", "order_total");
    assert_eq!(
        (total.kind, total.rows, &total.comment),
        (TableKind::View, None, &None)
    );

    for table in &all.tables {
        if ["trial", "crm"].contains(&&*table.id.schema) {
            let mut detailed = db.details(&table.id).unwrap();
            assert!(table.kind == TableKind::View || detailed.rows.is_some());
            detailed.rows = table.rows;
            assert_eq!(&detailed, table);
            let (taken, _) = ask(&*db, &db.peek(&table.id)).unwrap();
            assert_eq!(taken.columns.len(), table.fields.len());
        }
    }
    assert_eq!(db.details(&id("trial", "country")).unwrap().rows, Some(3));
    // The one it enters is the only one that is looked at.
    let reader = open(Engine::MySql, here, "reader").catalog().unwrap();
    assert!(!reader.could_write);
    assert!(reader.tables.iter().all(|table| table.id.schema == "trial"));
}

/// What the server took for an error while this was done. MySQL keeps the last
/// 10,000 statements when it is told to; MariaDB writes the wrong ones.
fn wrong_there(here: &str, what: impl FnOnce()) -> Vec<String> {
    let mut other = other(here);
    if here == MARIADB {
        let log = "INSTALL PLUGIN IF NOT EXISTS SQL_ERROR_LOG SONAME 'sql_errlog'";
        other.query_drop(log).unwrap();
        other.query_drop("SELECT nothing").unwrap_err();
        let all = || docker("exec", here, &["cat", "/gs/data/sql_errors.log"]);
        let before = all().len();
        what();
        let after = all().split_off(before);
        return after.lines().map(Into::into).collect();
    }
    for sql in [
        "UPDATE performance_schema.setup_consumers SET ENABLED = 'YES' \
         WHERE NAME = 'events_statements_history_long'",
        "TRUNCATE performance_schema.events_statements_history_long",
    ] {
        other.query_drop(sql).unwrap();
    }
    what();
    other
        .query(
            "SELECT concat(coalesce(MESSAGE_TEXT, ''), ': ', coalesce(SQL_TEXT, EVENT_NAME)) \
             FROM performance_schema.events_statements_history_long WHERE ERRORS > 0",
        )
        .unwrap()
}

fn is_asked_nothing_wrong(here: &str) {
    let mut other = other(here);
    let maria = here == MARIADB;
    let secret = password("admin");
    for sql in [
        "DROP USER IF EXISTS holder, idle",
        "DROP ROLE IF EXISTS looker",
        "CREATE ROLE looker",
        "GRANT SELECT, SHOW VIEW ON trial.* TO looker",
        &format!("CREATE USER holder IDENTIFIED BY '{}'", secret.reveal()),
        &format!("CREATE USER idle IDENTIFIED BY '{}'", secret.reveal()),
        // It has it, and doesn't use it.
        "GRANT looker TO holder, idle",
        match maria {
            true => "SET DEFAULT ROLE looker FOR holder",
            false => "SET DEFAULT ROLE looker TO holder",
        },
    ] {
        other.query_drop(sql).unwrap();
    }
    let wrong = wrong_there(here, || {
        let db = open(Engine::MySql, here, "admin");
        assert!(ask(&*db, "SELECT nothing").is_err());
    });
    let told = wrong.iter().any(|one| one.contains("'nothing'"));
    assert!(told, "it tells the errors: {wrong:#?}");
    for user in ["admin", "reader", "holder", "idle"] {
        let to = Connection {
            database: if user == "reader" { "trial" } else { "" }.into(),
            ..to(Engine::MySql, here, user)
        };
        let mut wrong = wrong_there(here, || looks_at_all(&to, &password(user)));
        if maria {
            // Asked once, to know whether it has it.
            wrong.retain(|one| !one.contains("information_schema_stats_expiry"));
        }
        assert!(wrong.is_empty(), "{user}: {wrong:#?}");
    }
    for sql in ["DROP USER holder, idle", "DROP ROLE looker"] {
        other.query_drop(sql).unwrap();
    }
}

fn gives_every_value_whole(here: &str) {
    let db = open(Engine::MySql, here, "reader");
    let maria = here == MARIADB;
    let one = |text| one(&*db, text);
    assert_eq!(
        one("SELECT amount FROM price WHERE product_id = 1"),
        "12345678901234567890.123456789012345678"
    );
    assert_eq!(
        one("SELECT amount FROM price WHERE product_id = 2"),
        "0.000000000000000001"
    );
    assert_eq!(one("SELECT min(id) FROM orders"), "9007199254740993");
    assert_eq!(one("SELECT 18446744073709551615"), "18446744073709551615");
    assert_eq!(
        one("SELECT ratio FROM variant LIMIT 1"),
        "0.3333333333333333"
    );
    assert_eq!(one("SELECT grams FROM variant LIMIT 1"), "0.1");
    assert_eq!(
        one("SELECT picture FROM product WHERE id = 2"),
        "0xff00ff00"
    );
    assert!(one("SELECT picture FROM product WHERE id = 200").ends_with("… (400 bytes)"));
    assert_eq!(one("SELECT code FROM product LIMIT 1"), "0x00ff1000");
    assert_eq!(one("SELECT flags FROM product LIMIT 1"), "5");
    assert_eq!(one("SELECT number FROM product WHERE id = 7"), "000007");
    assert_eq!(one("SELECT wait FROM orders LIMIT 1"), "-26:03:04.500");
    assert_eq!(one("SELECT made FROM orders LIMIT 1"), "2026");
    assert_eq!(
        one("SELECT placed FROM orders ORDER BY id LIMIT 1"),
        "2026-01-01 01:00:00"
    );
    assert_eq!(one("SELECT until FROM coupon"), "2026-12-31 23:59:59.990");
    assert_eq!(
        one("SELECT born FROM crm.customer WHERE id = 1"),
        "1990-02-28"
    );
    assert_eq!(
        one("SELECT since FROM crm.customer WHERE id = 1"),
        "2026-03-29 03:59:59.123456"
    );
    assert_eq!(
        one("SELECT extra FROM crm.customer WHERE id = 1"),
        r#"{"a": [1, 2.5, null], "ñ": "é"}"#
    );
    assert_eq!(one("SELECT 'it\\'s; one'"), "it's; one");
    assert_eq!(one("SELECT \"a;b\""), "a;b");
    for told in [
        "SHOW TABLES",
        "SHOW CREATE TABLE product",
        "SHOW VARIABLES LIKE 'version'",
        "SHOW COLUMNS FROM product",
        "SHOW INDEX FROM product",
        "SHOW TABLE STATUS",
        "SHOW DATABASES",
        "SHOW PROCESSLIST",
        "SHOW GRANTS",
        "DESCRIBE product",
        "EXPLAIN SELECT * FROM event",
        "EXPLAIN FORMAT=JSON SELECT * FROM event",
        "TABLE country",
        "VALUES ROW(1, 2)",
        "WITH a AS (SELECT 1 AS n) SELECT * FROM a",
        "(SELECT 1) UNION (SELECT 2)",
    ] {
        match ask(&*db, told) {
            Ok((taken, ran)) => assert!(!taken.columns.is_empty() && ran.rows > 0, "{told}"),
            Err(problem) => {
                println!("{told}: {problem:?}");
                assert!(
                    maria && (told.starts_with("TABLE") || told.starts_with("VALUES")),
                    "{told}"
                );
            }
        }
    }
    let (taken, ran) = ask(
        &*db,
        "SELECT name, mail, channel, id, since, extra, likes FROM crm.customer ORDER BY id LIMIT 3",
    )
    .unwrap();
    assert_eq!(
        ran,
        Ran {
            rows: 3,
            cut: false
        }
    );
    let rows = taken.text();
    assert_eq!(rows[0][0], "Zoë Ñandú 🦤");
    assert_eq!((rows[1][1], rows[2][1]), ("NULL", ""));
    use Kind::*;
    assert_eq!(taken.kinds(), [Text, Text, List, Number, Date, Text, Text]);
}

fn brings_the_rows_as_they_come_and_stops(here: &str) {
    let db = open(Engine::MySql, here, "reader");
    let start = Instant::now();
    let (taken, ran) = ask(&*db, "SELECT * FROM event").unwrap();
    println!(
        "10,000 rows of 1,000,000: {:?}, {} batches",
        start.elapsed(),
        taken.batches
    );
    assert_eq!(
        ran,
        Ran {
            rows: 10_000,
            cut: true
        }
    );
    assert!(start.elapsed() < Duration::from_secs(2) && taken.batches >= 10);
    // With a limit of its own, larger: what is left isn't brought.
    let start = Instant::now();
    let ran = ask(&*db, "SELECT * FROM event LIMIT 900000").unwrap().1;
    println!("10,000 rows of a limit of 900,000: {:?}", start.elapsed());
    assert_eq!(
        ran,
        Ran {
            rows: 10_000,
            cut: true
        }
    );
    let mut few = Taken {
        most: 1,
        ..Taken::default()
    };
    assert!(
        db.run("SELECT * FROM event", 500_000, &mut few)
            .unwrap()
            .cut
    );
    assert_eq!(one(&*db, "SELECT count(*) FROM event"), "1000000");

    let mut other = other(here);
    for endless in [
        "SELECT sleep(120)",
        "SELECT count(*) FROM event a, event b WHERE a.note < b.note",
        "SELECT id, sleep(0.01) FROM event",
    ] {
        assert!(stopped(&db, endless) < Duration::from_secs(1));
        let left: Option<u64> = other
            .query_first(
                "SELECT count(*) FROM information_schema.PROCESSLIST \
                 WHERE USER = 'reader' AND COMMAND <> 'Sleep'",
            )
            .unwrap();
        assert_eq!(left, Some(0), "the server goes on with {endless}");
        assert_eq!(super::one(&*db, "SELECT 1"), "1");
    }
}

fn says_what_is_wrong_and_where(here: &str) {
    let db = open(Engine::MySql, here, "reader");
    for (text, at) in [
        ("SELECT 'ñandú 🦤', missing FROM tag", Some(23)),
        ("SELECT 1 +", Some(10)),
        ("SELECT 1,\n  2 FRM tag x y", Some(18)),
        ("  SELECT * FROM trial.nothing", Some(22)),
    ] {
        let Err(DbProblem::Query { said, at: is }) = ask(&*db, text) else {
            panic!("{text} is wrong")
        };
        println!("{said} at {is:?}");
        assert_eq!(is, at, "{text}: {said}");
    }
    assert_eq!(one(&*db, "SELECT 1"), "1");
    let mut other = other(here);
    let mut kill = move || {
        let all: Vec<u64> = other
            .query("SELECT ID FROM information_schema.PROCESSLIST WHERE USER = 'reader'")
            .unwrap();
        for one in all {
            let _ = other.query_drop(format!("KILL {one}"));
        }
    };
    kill();
    let ended = ask(&*db, "SELECT 1").err();
    assert!(matches!(ended, Some(DbProblem::Lost(_))), "{ended:?}");
    assert!(matches!(db.catalog(), Err(DbProblem::Lost(_))));
    let db = open(Engine::MySql, here, "reader");
    let killing = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        kill();
    });
    let ended = ask(&*db, "SELECT sleep(60)").err();
    assert!(matches!(ended, Some(DbProblem::Lost(_))), "{ended:?}");
    killing.join().unwrap();
    // Both make a certificate of their own, that nobody knows.
    let secure = Connection {
        tls: Tls::Require,
        ..to(Engine::MySql, here, "admin")
    };
    let db = connect(&secure, Some(&password("admin"))).unwrap();
    let (taken, _) = ask(&*db, "SHOW STATUS LIKE 'Ssl_cipher'").unwrap();
    println!("{:?}", taken.text());
    assert!(taken.text()[0][1].contains("AES") || taken.text()[0][1].contains("CHACHA"));
    assert!(stopped(&db, "SELECT sleep(60)") < Duration::from_secs(1));
    what_fails_is_clean(Engine::MySql, here);
}

fn lets_nothing_be_written(here: &str) {
    let db = open(Engine::MySql, here, "admin");
    let mut other = other(here);
    let mut victim = super::mysql::other(here);
    other
        .query_drop("CREATE DATABASE IF NOT EXISTS victim")
        .unwrap();
    victim.query_drop("USE victim").unwrap();
    let kill = format!("KILL {}", victim.connection_id());
    let mut ways = vec![
        "INSERT INTO tag VALUES (9, 'x')",
        "INSERT tag VALUES (9, 'x')",
        "INSERT INTO tag SELECT 9, 'x'",
        "REPLACE INTO tag VALUES (9, 'x')",
        "UPDATE tag SET name = 'x'",
        "UPDATE (tag JOIN category) SET tag.name = 'x'",
        "DELETE FROM tag",
        "TRUNCATE tag",
        "INSERT INTO old_way VALUES (9, 'x')",
        "DELETE FROM old_way",
        "WITH a AS (SELECT 1 AS n) DELETE FROM tag WHERE id IN (SELECT n FROM a)",
        "WITH a AS (SELECT 1 AS n) UPDATE tag, a SET tag.name = 'x'",
        "SELECT * FROM tag INTO OUTFILE '/tmp/gs-out'",
        "SELECT 'a' INTO DUMPFILE '/tmp/gs-out-2'",
        // The variable is `a.`: what comes after it isn't its name.
        "SELECT @a. INTO OUTFILE '/tmp/gs-out'",
        "SELECT @a. INTO @b",
        "SELECT * FROM tag WHERE id > 0 OR @a. LOCK IN SHARE MODE",
        "SELECT * FROM tag WHERE id > 0 OR @a. FOR UPDATE",
        "SELECT 'a' INTO @a",
        "SELECT * FROM tag FOR UPDATE",
        "SELECT * FROM tag LOCK IN SHARE MODE",
        "CREATE TABLE a (b int)",
        "CREATE TABLE a AS SELECT 1",
        "CREATE TEMPORARY TABLE a (b int)",
        "CREATE VIEW a AS SELECT 1",
        "CREATE INDEX a ON tag (name)",
        "CREATE DATABASE a",
        "CREATE USER a",
        "CREATE FUNCTION a RETURNS STRING SONAME 'a.so'",
        "CREATE EVENT a ON SCHEDULE EVERY 1 SECOND DO DELETE FROM tag",
        "ALTER TABLE tag ADD a int",
        "ALTER USER reader IDENTIFIED BY 'x'",
        "ALTER DATABASE trial CHARACTER SET latin1",
        "DROP TABLE tag",
        "DROP DATABASE crm",
        "DROP USER reader",
        "RENAME TABLE tag TO a",
        "GRANT ALL ON *.* TO reader",
        "REVOKE ALL ON trial.* FROM reader",
        "SET PASSWORD FOR reader = 'x'",
        "SET GLOBAL max_connections = 5",
        "SET GLOBAL general_log = 1",
        "SET PERSIST max_connections = 5",
        "SET SESSION TRANSACTION READ WRITE",
        "SET @a = 1",
        "START TRANSACTION READ WRITE",
        "BEGIN",
        "COMMIT",
        "ROLLBACK",
        "LOCK TABLES tag WRITE",
        "UNLOCK TABLES",
        "FLUSH PRIVILEGES",
        "FLUSH TABLES WITH READ LOCK",
        "RESET BINARY LOGS AND GTIDS",
        "PURGE BINARY LOGS BEFORE now()",
        "ANALYZE TABLE tag",
        "OPTIMIZE TABLE tag",
        "REPAIR TABLE old_way",
        "LOAD DATA INFILE '/etc/passwd' INTO TABLE tag",
        "LOAD DATA LOCAL INFILE '/etc/passwd' INTO TABLE tag",
        "HANDLER tag OPEN",
        "DO sleep(0)",
        "DO get_lock('gs', 1)",
        "CALL crm.sly_too()",
        "PREPARE a FROM 'DELETE FROM tag'",
        "EXECUTE a",
        "INSTALL PLUGIN a SONAME 'a.so'",
        "SHUTDOWN",
        "USE crm",
        "EXPLAIN ANALYZE DELETE FROM tag",
        "SELECT 1; DELETE FROM tag",
        "SELECT 1; COMMIT; DELETE FROM tag",
        "COMMIT; DELETE FROM tag",
        "SELECT 1 /*! INTO OUTFILE '/tmp/gs-out' */",
        "SELECT 1 /*!; DELETE FROM tag */",
        "/*! DELETE FROM tag */",
        "SELECT '\\'' ; DELETE FROM tag",
        "# SELECT\nDELETE FROM tag",
    ];
    if here == MARIADB {
        ways.extend([
            "ANALYZE DELETE FROM tag",
            "ANALYZE SELECT @a. INTO OUTFILE '/tmp/gs-out'",
            "DELETE FROM tag RETURNING id",
            "INSERT INTO tag VALUES (9, 'x') RETURNING id",
            "BEGIN NOT ATOMIC DELETE FROM tag; END",
            "SET STATEMENT max_statement_time = 1 FOR DELETE FROM tag",
            "SELECT 1 /*M! INTO OUTFILE '/tmp/gs-out' */",
        ]);
    }
    ways.push(&kill);
    // The ones that the connection alone doesn't stop: files, which no
    // transaction knows of. Only the guard is tried on them.
    let files = |way: &&str| way.contains("FILE '/tmp");
    let before = state(&mut other);
    let through: Vec<&str> = ways.iter().copied().filter(files).collect();
    for way in &through {
        let guarded = db.run(way, 10, &mut Taken::default());
        assert!(
            matches!(guarded, Err(DbProblem::NotReading(_))),
            "{way}: {guarded:?}"
        );
        assert_eq!(state(&mut other), before, "{way}");
    }
    ways.retain(|way| !files(way));
    nothing_writes(&*db, &ways, &mut || state(&mut other));

    let sly = db.run("SELECT crm.sly()", 10, &mut Taken::default());
    println!(
        "| `SELECT crm.sly()` (writes inside) | runs | {} |",
        how(&sly)
    );
    assert!(sly.is_err());
    assert_eq!(state(&mut other), before);

    let mut last = through;
    last.extend([
        "SELECT get_lock('gs', 1)",
        "SELECT release_lock('gs')",
        "SELECT load_file('/etc/hostname')",
    ]);
    for way in last {
        let guarded = db.run(way, 10, &mut Taken::default());
        assert!(
            matches!(guarded, Err(DbProblem::NotReading(_))),
            "{way}: {guarded:?}"
        );
        let alone = db.run_unguarded(way, 10, &mut Taken::default());
        println!("| `{}` | {} | {} |", short(way), how(&guarded), how(&alone));
    }
}

/// What a query sets or leaves in the session isn't of what comes after it.
fn leaves_nothing_in_the_session(here: &str) {
    let mut other = other(here);
    for sql in [
        "DROP FUNCTION IF EXISTS crm.leaves",
        "CREATE FUNCTION crm.leaves() RETURNS int DETERMINISTIC NO SQL BEGIN \
         SET SESSION sql_select_limit = 3; SET SESSION sql_mode = 'ANSI_QUOTES'; \
         SET NAMES latin1; RETURN 1; END",
    ] {
        other.query_drop(sql).unwrap();
    }
    let mut kept = || -> u64 {
        let sql = "SHOW GLOBAL STATUS LIKE 'Prepared_stmt_count'";
        let (_, many): (String, u64) = other.query_first(sql).unwrap().unwrap();
        many
    };
    let db = all_of(here, "admin");
    let before = db.catalog().unwrap();
    let statements = kept();
    let first = db.peek(&id("trial", "event"));
    for text in [
        &*first,
        "SELECT crm.leaves()",
        "SELECT nothing",
        "SHOW TABLES",
    ] {
        let _ = db.run(text, 20, &mut Taken::default());
        assert_eq!(db.catalog().unwrap(), before, "after {text}");
        assert_eq!(one(&*db, "SELECT \"a;b\""), "a;b", "after {text}");
        assert_eq!(one(&*db, "SELECT 'ñandú 🦤'"), "ñandú 🦤", "after {text}");
    }
    let details = db.details(&id("many300", "t299")).unwrap();
    assert_eq!(&details.fields, &find(&before, "many300", "t299").fields);
    assert_eq!(kept(), statements, "statements were left in the server");
    other.query_drop("DROP FUNCTION crm.leaves").unwrap();
}

/// What people write and once was refused, or broke the connection.
fn runs_what_is_ordinary(here: &str) {
    let mut other = other(here);
    for sql in [
        "DROP FUNCTION IF EXISTS trial.test_total",
        "CREATE FUNCTION trial.test_total(a int) RETURNS int DETERMINISTIC NO SQL RETURN a + 1",
        "CREATE TABLE IF NOT EXISTS trial.`copy` (`lock` int, copy int)",
        "DELETE FROM trial.`copy`",
        "INSERT INTO trial.`copy` VALUES (1, 2)",
    ] {
        other.query_drop(sql).unwrap();
    }
    let db = open(Engine::MySql, here, "admin");
    let mut fails = Vec::new();
    for (text, is) in [
        // The driver takes `:pm` for a value to be given.
        ("SELECT 6/'3:pm'", "2"),
        ("SELECT 6-'3:pm'", "3"),
        ("SELECT 6--'3:pm'", "9"),
        ("SELECT 6/\"3:pm\"", "2"),
        ("SELECT 6/-'3:pm'", "-2"),
        ("SELECT 6/'3:pm' AS a, '?', ':b'", "2"),
        ("SELECT 6 /* it's :pm */ /'3:pm'", "2"),
        ("SELECT -'3:pm' -- a 'b:c'", "-3"),
        ("SELECT ':a?'", ":a?"),
        ("SELECT test_total(1) + trial.test_total(1)", "4"),
        ("SELECT max(copy) FROM `copy` WHERE `lock` IN (1)", "2"),
        ("SELECT (c.lock) FROM copy c", "1"),
        ("DESCRIBE copy", "lock"),
        ("SELECT /*!40001 SQL_NO_CACHE */ copy FROM copy", "2"),
        ("CHECKSUM TABLE copy, trial.tag EXTENDED", "trial.copy"),
        (
            "WITH http_codes(code) AS (SELECT 200) SELECT code FROM http_codes",
            "200",
        ),
    ] {
        match ask(&*db, text) {
            Ok((taken, _)) if taken.text()[0][0].trim_end_matches(['0', '.']) == is => {}
            Ok((taken, _)) if taken.text()[0][0] == is => {}
            ended => fails.push((text, ended.map(|(taken, _)| format!("{:?}", taken.text())))),
        }
    }
    // MySQL took it away with its version 8.
    if here == MARIADB
        && !matches!(ask(&*db, r"SELECT coalesce(\N, 5)"), Ok((_, ran)) if ran.rows == 1)
    {
        fails.push((r"\N", Ok("nothing".into())));
    }
    let explains: &[&str] = match here == MARIADB {
        true => &[
            "ANALYZE SELECT * FROM tag",
            "ANALYZE FORMAT=JSON SELECT * FROM tag",
        ],
        false => &[
            "EXPLAIN ANALYZE SELECT * FROM tag",
            "EXPLAIN ANALYZE FORMAT=TREE SELECT * FROM tag",
        ],
    };
    for text in explains {
        match ask(&*db, text) {
            Ok((taken, _)) if taken.rows.len() == 1 => {}
            ended => fails.push((text, ended.map(|(taken, _)| format!("{:?}", taken.text())))),
        }
    }
    // Any of these is a wrong query, and the connection goes on.
    for text in ["SELECT 6/'3:pm' +", "SELECT :a", "SELECT 1 + :a + ?"] {
        let ended = ask(&*db, text);
        if !matches!(
            ended,
            Err(DbProblem::Query { .. } | DbProblem::NotReading(_))
        ) {
            fails.push((text, ended.map(|_| String::new())));
        }
    }
    // The word against a `\N` is one more for the server too.
    for text in [
        r"SELECT \NLOCK IN SHARE MODE",
        r"SELECT \NINTO OUTFILE '/tmp/gs-out-3'",
        r"SELECT * FROM tag WHERE id <=> \NFOR UPDATE",
        "ANALYZE TABLE tag",
        "ANALYZE LOCAL TABLE tag",
        "ANALYZE UPDATE tag SET name = 'x'",
        "EXPLAIN ANALYZE DELETE FROM tag",
    ] {
        let ended = ask(&*db, text);
        if !matches!(ended, Err(DbProblem::NotReading(_))) {
            fails.push((text, ended.map(|_| "it runs".into())));
        }
    }
    let goes_on = ask(&*db, "SELECT 1").map(|(_, ran)| ran.rows);
    for sql in ["DROP FUNCTION trial.test_total", "DROP TABLE trial.`copy`"] {
        other.query_drop(sql).unwrap();
    }
    assert!(fails.is_empty(), "{fails:#?}");
    assert_eq!(goes_on, Ok(1));
}

macro_rules! both {
    ($($name:ident: $what:ident, $here:expr;)*) => {
        $(#[test]
        #[ignore = "needs GS_TRIAL_MYSQL or GS_TRIAL_MARIADB"]
        fn $name() {
            $what($here);
        })*
    };
}

both! {
    mysql_tells_all_it_holds: tells_all_it_holds, MYSQL;
    mysql_is_asked_nothing_wrong: is_asked_nothing_wrong, MYSQL;
    mysql_gives_every_value_whole: gives_every_value_whole, MYSQL;
    mysql_brings_the_rows_as_they_come_and_stops: brings_the_rows_as_they_come_and_stops, MYSQL;
    mysql_says_what_is_wrong_and_where: says_what_is_wrong_and_where, MYSQL;
    mysql_lets_nothing_be_written: lets_nothing_be_written, MYSQL;
    mysql_leaves_nothing_in_the_session: leaves_nothing_in_the_session, MYSQL;
    mysql_runs_what_is_ordinary: runs_what_is_ordinary, MYSQL;
    mariadb_runs_what_is_ordinary: runs_what_is_ordinary, MARIADB;
    mariadb_tells_all_it_holds: tells_all_it_holds, MARIADB;
    mariadb_is_asked_nothing_wrong: is_asked_nothing_wrong, MARIADB;
    mariadb_gives_every_value_whole: gives_every_value_whole, MARIADB;
    mariadb_brings_the_rows_as_they_come_and_stops: brings_the_rows_as_they_come_and_stops, MARIADB;
    mariadb_says_what_is_wrong_and_where: says_what_is_wrong_and_where, MARIADB;
    mariadb_lets_nothing_be_written: lets_nothing_be_written, MARIADB;
    mariadb_leaves_nothing_in_the_session: leaves_nothing_in_the_session, MARIADB;
}
