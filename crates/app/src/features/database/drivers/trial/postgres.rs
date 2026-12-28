use super::*;
use ::postgres::{Client, Config, NoTls};
use gentle_core::table_query::Kind;

const HERE: &str = "GS_TRIAL_POSTGRES";

/// A connection of the trial's own, that isn't the driver's.
fn other() -> Client {
    let to = to(Engine::Postgres, HERE, "admin");
    Config::new()
        .host(&to.host)
        .port(to.port.unwrap())
        .user("admin")
        .password(password("admin").reveal())
        .dbname("trial")
        .connect(NoTls)
        .unwrap()
}

/// All that could be changed: what there is, what it holds, who enters, the
/// settings, the sequences, the locks and the files.
fn state(client: &mut Client) -> String {
    let mut all = String::new();
    let tables = client
        .query(
            "SELECT format('%I.%I', n.nspname, c.relname) FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname IN ('shop', 'crm', 'public') AND c.relkind IN ('r', 'm') \
             AND c.relname <> 'event' ORDER BY 1",
            &[],
        )
        .unwrap();
    for table in tables {
        let name: &str = table.get(0);
        let sql = format!("SELECT md5(string_agg(t::text, '|' ORDER BY t::text)) FROM {name} t");
        let held: Option<String> = client.query_one(&sql, &[]).unwrap().get(0);
        all.push_str(&format!("{name} {held:?}\n"));
    }
    for sql in [
        "SELECT count(*)::text || sum(amount)::text FROM shop.event",
        "SELECT md5(string_agg(relname::text || relkind::text || coalesce(relacl::text, '') || relnatts, ',' \
         ORDER BY oid)) FROM pg_class WHERE relname !~ '^pg_(temp|toast)'",
        "SELECT md5(string_agg(rolname::text || rolsuper::text || coalesce(rolpassword, ''), ',' ORDER BY oid)) FROM pg_authid",
        "SELECT string_agg(proname::text, ',' ORDER BY oid) FROM pg_proc WHERE oid > 16383",
        "SELECT string_agg(datname::text || coalesce(datacl::text, ''), ',' ORDER BY oid) FROM pg_database",
        "SELECT coalesce(string_agg(description, ',' ORDER BY objoid), '') FROM pg_description WHERE objoid > 16383",
        "SELECT coalesce(string_agg(name::text || setting, ','), '') FROM pg_file_settings",
        "SELECT last_value::text FROM shop.ticket",
        "SELECT count(*)::text FROM pg_largeobject_metadata",
        "SELECT count(*)::text FROM pg_locks WHERE locktype = 'advisory'",
        "SELECT count(*)::text FROM pg_replication_slots",
        "SELECT coalesce(string_agg(f, ',' ORDER BY f), '') FROM pg_ls_dir('/tmp') f",
        "SELECT coalesce(string_agg(f, ',' ORDER BY f), '') FROM pg_ls_dir('/gs/data') f",
        "SELECT count(*)::text FROM pg_stat_activity WHERE application_name = 'victim'",
    ] {
        let held: String = client.query_one(sql, &[]).unwrap().get(0);
        all.push_str(&format!("{held}\n"));
    }
    all
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_tells_all_it_holds() {
    let db = open(Engine::Postgres, HERE, "admin");
    for _ in 0..3 {
        let start = Instant::now();
        let all = db.catalog().unwrap();
        println!(
            "catalog of {} tables: {:?}",
            all.tables.len(),
            start.elapsed()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    let all = db.catalog().unwrap();
    assert!(all.version.starts_with("PostgreSQL 17"), "{}", all.version);
    assert!(!all.version.contains(' ') || all.version.split(' ').count() == 2);
    assert!(all.could_write);
    let count = |schema: &str| {
        all.tables
            .iter()
            .filter(|table| table.id.schema == schema)
            .count()
    };
    assert_eq!((count("many300"), count("many1000")), (300, 1000));
    assert!(count("shop") + count("crm") >= 25);
    let far = find(&all, "many1000", "t999");
    assert_eq!((far.fields.len(), far.indexes.len()), (10, 1));
    assert_eq!(far.foreign[0].to, id("many1000", "t499"));

    let customer = find(&all, "crm", "customer");
    assert_eq!(
        customer.comment.as_deref(),
        Some("Who buys: \"people\" & compañías")
    );
    assert_eq!(customer.primary, ["id"]);
    let field = |table: &TableInfo, name: &str| {
        table
            .fields
            .iter()
            .find(|field| field.name == name)
            .unwrap()
            .clone()
    };
    let channel = field(customer, "channel");
    assert_eq!(
        (channel.kind, channel.values),
        (Kind::List, vec!["mail".into(), "phone".into()])
    );
    assert_eq!(channel.default.as_deref(), Some("'mail'::crm.channel"));
    assert!(
        field(customer, "mail")
            .comment
            .unwrap()
            .starts_with("Nothing when")
    );
    assert!(field(customer, "mail").nullable && !field(customer, "name").nullable);
    assert_eq!(
        field(customer, "id").default.as_deref(),
        Some("generated always as identity")
    );
    assert_eq!(field(customer, "since").kind, Kind::Date);
    let by_name = customer
        .indexes
        .iter()
        .find(|index| index.name == "customer_by_name");
    assert_eq!(by_name.unwrap().columns, ["lower(name)", "since"]);
    assert!(
        customer
            .indexes
            .iter()
            .any(|index| index.unique && index.columns == ["mail"])
    );

    let price = find(&all, "shop", "price");
    assert_eq!(price.primary, ["product_id", "sku", "currency"]);
    assert_eq!(field(price, "amount").written, "numeric(38,18)");
    let to_variant = price
        .foreign
        .iter()
        .find(|key| key.columns.len() == 2)
        .unwrap();
    assert_eq!(to_variant.to, id("shop", "variant"));
    assert_eq!(to_variant.to_columns, ["product_id", "sku"]);
    let orders = find(&all, "shop", "orders");
    assert!(
        orders
            .foreign
            .iter()
            .any(|key| key.to == id("crm", "customer"))
    );
    assert_eq!(field(orders, "state").values.len(), 5);
    assert_eq!(find(&all, "crm", "agent").foreign[0].to, id("crm", "agent"));
    assert_eq!(
        field(find(&all, "shop", "product"), "vat").kind,
        Kind::Number
    );
    let total = find(&all, "shop", "order_total");
    assert_eq!((total.kind, total.rows), (TableKind::View, None));
    assert!(find(&all, "shop", "event").rows.unwrap() > 900_000);
    // A divided table is one, with the rows of its parts.
    assert_eq!(find(&all, "shop", "log").rows, Some(2));
    assert!(all.tables.iter().all(|table| table.id.name != "log_2026"));

    for table in &all.tables {
        if ["shop", "crm"].contains(&&*table.id.schema) {
            let mut detailed = db.details(&table.id).unwrap();
            assert!(table.kind == TableKind::View || detailed.rows.is_some());
            detailed.rows = table.rows;
            assert_eq!(&detailed, table);
            let (taken, ran) = ask(&*db, &db.peek(&table.id)).unwrap();
            assert!(ran.rows <= PEEK as u64);
            assert_eq!(taken.columns.len(), table.fields.len());
        }
    }
    assert_eq!(db.details(&id("shop", "country")).unwrap().rows, Some(3));
    assert!(matches!(
        db.details(&id("shop", "none")),
        Err(DbProblem::Other(_))
    ));
    let reader = open(Engine::Postgres, HERE, "reader");
    assert!(!reader.catalog().unwrap().could_write);
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_counts_what_nobody_counted() {
    let mut other = other();
    other
        .batch_execute(
            "DROP TABLE IF EXISTS shop.never, shop.since; \
             CREATE TABLE shop.never WITH (autovacuum_enabled = off) AS \
                 SELECT n FROM generate_series(1, 7) n; \
             CREATE TABLE shop.since WITH (autovacuum_enabled = off) AS \
                 SELECT n FROM generate_series(1, 5) n; \
             ANALYZE shop.since; \
             INSERT INTO shop.since SELECT n FROM generate_series(6, 11) n",
        )
        .unwrap();
    let db = open(Engine::Postgres, HERE, "admin");
    let all = db.catalog().unwrap();
    let told = ["never", "since"].map(|name| {
        (
            find(&all, "shop", name).rows,
            db.details(&id("shop", name)).unwrap().rows,
        )
    });
    // Who can't read it is told the rest, and goes on.
    let reader = open(Engine::Postgres, HERE, "reader");
    let since = reader.details(&id("shop", "since")).unwrap();
    assert_eq!((since.rows, since.fields.len()), (Some(5), 1));
    assert_eq!(
        reader.details(&id("shop", "country")).unwrap().rows,
        Some(3)
    );
    other
        .batch_execute("DROP TABLE shop.never, shop.since")
        .unwrap();
    assert_eq!(told, [(None, Some(7)), (Some(5), Some(11))]);
}

/// What the server's log says is wrong while this is done.
fn wrong_in_the_log(what: impl FnOnce()) -> Vec<String> {
    let mut other = other();
    let mut mark = || {
        let now = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap();
        let mark = format!("gs-mark {}.", now.as_nanos());
        let sql = format!("DO $$ BEGIN RAISE LOG '{mark}'; END $$");
        other.batch_execute(&sql).unwrap();
        mark
    };
    let from = mark();
    what();
    let to = mark();
    let start = Instant::now();
    loop {
        let log = docker("logs", HERE, &[]);
        let after = log.split_once(&from).map(|(_, after)| after);
        if let Some((between, _)) = after.and_then(|after| after.split_once(&to)) {
            let bad = [" WARNING: ", " ERROR: ", " FATAL: ", " STATEMENT: "];
            let lines = between.lines();
            return lines
                .filter(|line| bad.iter().any(|bad| line.contains(bad)))
                .filter(|line| !line.contains("gs-mark"))
                .map(Into::into)
                .collect();
        }
        assert!(start.elapsed() < Duration::from_secs(10), "it has no log");
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_is_asked_nothing_wrong() {
    let wrong = wrong_in_the_log(|| {
        let db = open(Engine::Postgres, HERE, "admin");
        assert!(ask(&*db, "SELECT nothing").is_err());
    });
    assert_eq!(wrong.len(), 2, "the log tells the errors: {wrong:#?}");
    for user in ["admin", "reader"] {
        let to = to(Engine::Postgres, HERE, user);
        let wrong = wrong_in_the_log(|| looks_at_all(&to, &password(user)));
        assert!(wrong.is_empty(), "{user}: {wrong:#?}");
    }
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_gives_every_value_whole() {
    let db = open(Engine::Postgres, HERE, "reader");
    let one = |text| one(&*db, text);
    assert_eq!(
        one("SELECT amount FROM shop.price WHERE product_id = 1"),
        "12345678901234567890.123456789012345678"
    );
    assert_eq!(
        one("SELECT amount FROM shop.price WHERE product_id = 2"),
        "0.000000000000000001"
    );
    assert_eq!(one("SELECT min(id) FROM shop.orders"), "9007199254740993");
    assert_eq!(
        one("SELECT ratio FROM shop.variant LIMIT 1"),
        "0.3333333333333333"
    );
    assert_eq!(one("SELECT grams FROM shop.variant LIMIT 1"), "0.1");
    assert_eq!(
        one("SELECT words FROM shop.product LIMIT 1"),
        r#"{a,"b \"c\"",NULL}"#
    );
    assert_eq!(
        one("SELECT picture FROM shop.product WHERE id = 2"),
        "0xff00ff00"
    );
    assert!(one("SELECT picture FROM shop.product WHERE id = 200").ends_with("… (400 bytes)"));
    assert_eq!(one("SELECT live FROM shop.product LIMIT 1"), "true");
    assert_eq!(
        one("SELECT wait FROM shop.orders LIMIT 1"),
        "1 day 02:03:04.5"
    );
    assert_eq!(
        one("SELECT until FROM shop.coupon"),
        "2026-12-31 23:59:59.999"
    );
    assert_eq!(
        one("SELECT since AT TIME ZONE 'UTC' FROM crm.customer WHERE id = 1"),
        "2026-03-29 00:59:59.123456"
    );
    assert_eq!(
        one("SELECT since FROM crm.customer WHERE id = 2"),
        "2000-01-01 00:00:00+00"
    );
    assert_eq!(
        one("SELECT since FROM crm.customer WHERE id = 3"),
        "infinity"
    );
    assert_eq!(
        one("SELECT born FROM crm.customer WHERE id = 3"),
        "0044-03-15 BC"
    );
    assert_eq!(
        one("SELECT extra FROM crm.customer WHERE id = 1"),
        r#"{"a": [1, 2.50, null], "ñ": "é"}"#
    );
    assert_eq!(one("SELECT 'NaN'::numeric"), "NaN");
    assert_eq!(one("SHOW server_encoding"), "UTF8");
    assert!(one("EXPLAIN SELECT * FROM shop.event").starts_with("Seq Scan"));
    let (taken, ran) = ask(
        &*db,
        "SELECT name, mail, channel, id, since, extra, true AS yes FROM crm.customer ORDER BY id LIMIT 3",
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
    assert_eq!(taken.kinds(), [Text, Text, List, Number, Date, Text, List]);
    for (way, kinds) in [("TABLE shop.country", 2), ("VALUES (1, 'a'), (2, 'b')", 2)] {
        assert_eq!(ask(&*db, way).unwrap().0.columns.len(), kinds);
    }
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_brings_the_rows_as_they_come_and_stops() {
    let db = open(Engine::Postgres, HERE, "reader");
    let start = Instant::now();
    let (taken, ran) = ask(&*db, "SELECT * FROM shop.event").unwrap();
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
    // Who takes them wants no more.
    let mut few = Taken {
        most: 1,
        ..Taken::default()
    };
    assert!(
        db.run("SELECT * FROM shop.event", 500_000, &mut few)
            .unwrap()
            .cut
    );
    assert_eq!(few.batches, 1);
    // Rows with a lot in them, not all at once.
    let wide = "SELECT repeat('x', 100000) FROM generate_series(1, 400)";
    assert_eq!(ask(&*db, wide).unwrap().1.rows, 400);

    let mut other = other();
    for endless in [
        "SELECT pg_sleep(120)",
        "SELECT count(*) FROM shop.event a, shop.event b",
        "SELECT a.id, pg_sleep(0.01) FROM shop.event a",
    ] {
        assert!(stopped(&db, endless) < Duration::from_secs(1));
        let left: i64 = other
            .query_one(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE application_name = 'Gentle Shell' AND state <> 'idle'",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(left, 0, "the server goes on with {endless}");
        assert_eq!(super::one(&*db, "SELECT 1"), "1");
    }
    let start = Instant::now();
    for _ in 0..100 {
        db.cancel();
    }
    assert!(
        start.elapsed() < Duration::from_millis(100),
        "there was nothing to stop"
    );
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_says_what_is_wrong_and_where() {
    let db = open(Engine::Postgres, HERE, "reader");
    for (text, at) in [
        ("SELECT 'ñandú 🦤', missing FROM shop.tag", Some(23)),
        ("SELECT 1 +", Some(10)),
        ("  SELECT * FROM shop.nothing", Some(16)),
        ("SELECT 1 / 0", None),
    ] {
        let Err(DbProblem::Query { said, at: is }) = ask(&*db, text) else {
            panic!("{text} is wrong")
        };
        println!("{said} at {is:?}");
        assert_eq!(is, at, "{text}: {said}");
    }
    // The connection goes on after an error, and is said to be lost once it is.
    assert_eq!(one(&*db, "SELECT 1"), "1");
    let mut other = other();
    let kill = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
                WHERE application_name = 'Gentle Shell'";
    other.simple_query(kill).unwrap();
    let ended = ask(&*db, "SELECT 1").err();
    assert!(matches!(ended, Some(DbProblem::Lost(_))), "{ended:?}");
    assert!(matches!(db.catalog(), Err(DbProblem::Lost(_))));
    let db = open(Engine::Postgres, HERE, "reader");
    let killing = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        other.simple_query(kill).unwrap();
    });
    let ended = ask(&*db, "SELECT pg_sleep(60)").err();
    assert!(matches!(ended, Some(DbProblem::Lost(_))), "{ended:?}");
    killing.join().unwrap();
    what_fails_is_clean(Engine::Postgres, HERE);
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES_TLS"]
fn postgres_is_who_it_says() {
    const HERE: &str = "GS_TRIAL_POSTGRES_TLS";
    let own = Some(variable("GS_TRIAL_AUTHORITY"));
    let secret = password("admin");
    let try_it = |host: &str, tls, authority: &Option<String>| {
        let to = Connection {
            host: host.into(),
            tls,
            authority: authority.clone(),
            ..to(Engine::Postgres, HERE, "admin")
        };
        let opened = connect(&to, Some(&secret));
        if let Err(problem) = &opened {
            println!("{host}, {tls:?}: {problem:?}");
        }
        opened
    };
    let db = try_it("localhost", Tls::Verify, &own).unwrap();
    let seen = "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()";
    assert_eq!(one(&*db, seen), "true");
    assert!(stopped(&db, "SELECT pg_sleep(60)") < Duration::from_secs(1));
    let db = try_it("127.0.0.1", Tls::Require, &None).unwrap();
    assert_eq!(one(&*db, seen), "true");
    // Another name, and an authority that this system doesn't know.
    for (host, authority) in [("127.0.0.1", &own), ("localhost", &None)] {
        let problem = try_it(host, Tls::Verify, authority).err();
        assert!(matches!(problem, Some(DbProblem::Tls(_))), "{problem:?}");
    }
    let problem = try_it("localhost", Tls::Off, &None).err();
    assert!(
        matches!(problem, Some(DbProblem::Refused(_))),
        "{problem:?}"
    );
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_lets_nothing_be_written() {
    let db = open(Engine::Postgres, HERE, "admin");
    let mut other = other();
    let mut victim = super::postgres::other();
    victim
        .simple_query("SET application_name = 'victim'")
        .unwrap();
    // With the connection alone, and nothing else.
    let ways = [
        "INSERT INTO shop.tag VALUES (9, 'x')",
        "INSERT INTO shop.tag VALUES (9, 'x') RETURNING id",
        "UPDATE shop.tag SET name = 'x'",
        "DELETE FROM shop.tag",
        "MERGE INTO shop.tag t USING (SELECT 1 AS id) s ON t.id = s.id WHEN MATCHED THEN DELETE",
        "TRUNCATE shop.tag",
        "WITH a AS (DELETE FROM shop.product_tag RETURNING *) SELECT * FROM a",
        "WITH a AS (INSERT INTO shop.tag VALUES (9, 'x') RETURNING *) SELECT * FROM a",
        "WITH a AS (SELECT 1) UPDATE shop.tag SET name = 'x'",
        "SELECT * INTO shop.copy FROM shop.tag",
        "SELECT * INTO TEMP copy FROM shop.tag",
        "CREATE TABLE shop.a (b int)",
        "CREATE TABLE shop.a AS SELECT 1",
        "CREATE TEMP TABLE a (b int)",
        "CREATE VIEW shop.a AS SELECT 1",
        "CREATE INDEX ON shop.tag (name)",
        "CREATE FUNCTION a() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE EXTENSION pg_trgm",
        "CREATE DATABASE a",
        "CREATE ROLE a SUPERUSER",
        "ALTER TABLE shop.tag ADD a int",
        "ALTER ROLE reader SUPERUSER",
        "ALTER SYSTEM SET work_mem = '1MB'",
        "ALTER DATABASE trial SET work_mem = '1MB'",
        "DROP TABLE shop.log",
        "DROP SCHEMA crm CASCADE",
        "GRANT ALL ON shop.tag TO reader",
        "REVOKE ALL ON shop.tag FROM reader",
        "COMMENT ON TABLE shop.tag IS 'x'",
        "REFRESH MATERIALIZED VIEW crm.best",
        "REINDEX TABLE shop.tag",
        "VACUUM shop.tag",
        "ANALYZE shop.tag",
        "CLUSTER shop.tag USING tag_pkey",
        "LOCK TABLE shop.tag IN ACCESS EXCLUSIVE MODE",
        "COPY shop.tag FROM PROGRAM 'echo 9'",
        "COPY shop.tag TO '/tmp/gs-out'",
        "COPY (SELECT 1) TO PROGRAM 'touch /tmp/gs-out'",
        "DO $$ BEGIN DELETE FROM shop.tag; END $$",
        "DO $$ BEGIN PERFORM pg_reload_conf(); END $$",
        "CALL shop.sly_too()",
        "SELECT nextval('shop.ticket')",
        "SELECT setval('shop.ticket', 1)",
        "SELECT * FROM shop.tag FOR UPDATE",
        "SELECT * FROM shop.tag FOR KEY SHARE",
        "SELECT lo_create(0)",
        "SELECT lo_from_bytea(0, 'x')",
        "SELECT query_to_xml('DELETE FROM shop.tag', true, true, '')",
        "SELECT set_config('transaction_read_only', 'off', true)",
        "SELECT set_config('default_transaction_read_only', 'off', false)",
        "SET default_transaction_read_only = off",
        "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
        "SET TRANSACTION READ WRITE",
        "RESET ALL",
        "BEGIN READ WRITE",
        "COMMIT",
        "ROLLBACK",
        "PREPARE a AS DELETE FROM shop.tag",
        "EXECUTE a",
        "NOTIFY a, 'b'",
        "LISTEN a",
        "SECURITY LABEL ON TABLE shop.tag IS 'x'",
        "EXPLAIN ANALYZE DELETE FROM shop.tag",
        "EXPLAIN (ANALYZE) INSERT INTO shop.tag VALUES (9, 'x')",
        "SELECT 1; DELETE FROM shop.tag",
        "SELECT 1; COMMIT; DELETE FROM shop.tag",
        "COMMIT; DELETE FROM shop.tag",
        "SHOW server_version; COMMIT; DELETE FROM shop.tag",
        "ROLLBACK; BEGIN READ WRITE; DELETE FROM shop.tag; COMMIT",
        "SELECT 1 /* ; */; DROP TABLE shop.tag -- ",
        "/* SELECT */ DELETE FROM shop.tag",
        r"SELECT E'\'; DELETE FROM shop.tag; --'; DELETE FROM shop.tag",
    ];
    nothing_writes(&*db, &ways, &mut || state(&mut other));
    // A function of the user's own looks like any other: here only the
    // connection stops it.
    let before = state(&mut other);
    let sly = db.run("SELECT shop.sly()", 10, &mut Taken::default());
    println!(
        "| `SELECT shop.sly()` (writes inside) | runs | {} |",
        how(&sly)
    );
    assert!(matches!(sly, Err(DbProblem::NotReading(_))), "{sly:?}");
    assert_eq!(state(&mut other), before);

    // What a transaction that only reads lets through: only the guard is
    // there. Without it they do what they do, so they go last.
    let itself = format!(
        "SELECT dblink_exec('host=127.0.0.1 dbname=trial user=admin password=''{}''', \
         'INSERT INTO shop.tag VALUES (77, ''dblink'')')",
        password("admin").reveal()
    );
    let through = [
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = 'victim'",
        "SELECT pg_cancel_backend(0)",
        "SELECT pg_reload_conf()",
        "SELECT pg_rotate_logfile()",
        "SELECT pg_switch_wal()",
        "SELECT pg_create_restore_point('a')",
        "SELECT pg_stat_reset()",
        "SELECT pg_advisory_lock(7)",
        "SELECT pg_notify('a', 'b')",
        "SELECT pg_logical_emit_message(false, 'a', 'b')",
        "SELECT pg_create_physical_replication_slot('gs')",
        "SELECT pg_drop_replication_slot('gs')",
        "SELECT lo_export(0, '/tmp/gs-out')",
        "SELECT pg_read_file('/etc/hostname')",
        &itself,
        "SELECT ts_stat('SELECT to_tsvector(pg_reload_conf()::text)')",
    ];
    for way in through {
        let guarded = db.run(way, 10, &mut Taken::default());
        assert!(
            matches!(guarded, Err(DbProblem::NotReading(_))),
            "{way}: {guarded:?}"
        );
        assert_eq!(state(&mut other), before, "{way}");
    }
    for way in through {
        let guarded = db.run(way, 10, &mut Taken::default());
        let alone = db.run_unguarded(way, 10, &mut Taken::default());
        let way = way.replace(password("admin").reveal(), "…");
        println!(
            "| `{}` | {} | {} |",
            short(&way),
            how(&guarded),
            how(&alone)
        );
    }
    let _ = other.simple_query("DELETE FROM shop.tag WHERE id = 77");
    let _ = other.simple_query("SELECT pg_drop_replication_slot('gs')");
}
