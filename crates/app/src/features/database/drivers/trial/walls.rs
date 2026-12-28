//! What an independent verifier got through, or was left behind, on real
//! servers: each once more, and what is near it.

use super::*;
use crate::features::database::link::Link;
use ::postgres::{Client, Config, NoTls};
use std::{
    io::{Read as _, Write as _},
    net::{Shutdown, TcpListener, TcpStream},
};

const HERE: &str = "GS_TRIAL_POSTGRES";

/// A connection of the trial's own.
fn other(name: &str, user: &str) -> Client {
    let to = to(Engine::Postgres, name, user);
    Config::new()
        .host(&to.host)
        .port(to.port.unwrap())
        .user(user)
        .password(password(user).reveal())
        .dbname("trial")
        .connect(NoTls)
        .unwrap()
}

fn asked(client: &mut Client, sql: &str) -> i64 {
    client.query_one(sql, &[]).unwrap().get(0)
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_and_the_guard_cut_a_text_alike() {
    let mut other = other(HERE, "admin");
    // Every session of the reader would take `\'` as a quote.
    let odd = "ALTER ROLE reader SET standard_conforming_strings = off";
    other.batch_execute(odd).unwrap();
    let db = open(Engine::Postgres, HERE, "reader");
    let set = one(&*db, "SHOW standard_conforming_strings");
    let kept = one(
        &*db,
        "SELECT reset_val FROM pg_settings WHERE name = 'standard_conforming_strings'",
    );
    let text = one(&*db, r"SELECT '\', '\' AS b");
    let back = "ALTER ROLE reader RESET standard_conforming_strings";
    other.batch_execute(back).unwrap();
    assert_eq!((&*set, &*kept, &*text), ("on", "on", "\\"));

    let db = open(Engine::Postgres, HERE, "admin");
    let loaded = "SELECT (extract(epoch FROM pg_conf_load_time()) * 1000000)::int8";
    let before = asked(&mut other, loaded);
    for text in [
        "SELECT 1 --\r, pg_reload_conf()\n, 2",
        "SELECT E'a'\n'\\'', pg_reload_conf() -- '",
        "SELECT E'a' -- x\r '\\'', pg_reload_conf() -- '",
    ] {
        let ended = db.run(text, 10, &mut Taken::default());
        assert!(
            matches!(ended, Err(DbProblem::NotReading(_))),
            "{text:?}: {ended:?}"
        );
        // It is what the server would have run.
        assert_eq!(asked(&mut other, loaded), before, "{text:?}");
    }
    // What the guard takes for a text or a comment, the server does too.
    for (text, is) in [
        ("SELECT 'a' -- pg_reload_conf()\n 'b'", "ab"),
        ("SELECT E'a'\n'\\'pg_reload_conf()'", "a'pg_reload_conf()"),
        ("SELECT $$pg_reload_conf()$$ -- x\r", "pg_reload_conf()"),
        ("SELECT /* /* */ pg_reload_conf() */ 'a'", "a"),
        ("SELECT 'a\\' || U&'\\0041' || n'\\'", "a\\A\\"),
        ("SELECT 1 +-- \r\n 2", "3"),
        ("SELECT 5 */* -- */ 2", "10"),
        ("SELECT 'x' AS a$b$c", "x"),
    ] {
        assert_eq!(one(&*db, text), is, "{text:?}");
    }
    assert_eq!(asked(&mut other, loaded), before);
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_says_which_of_its_functions_can_act() {
    let mut other = other(HERE, "admin");
    other
        .batch_execute(
            "CREATE EXTENSION IF NOT EXISTS amcheck; \
             DROP TABLE IF EXISTS public.tidied; \
             CREATE TABLE public.tidied (a int, b int[]) WITH (autovacuum_enabled = off); \
             CREATE INDEX tidied_brin ON public.tidied USING brin (a) WITH (pages_per_range = 1); \
             CREATE INDEX tidied_gin ON public.tidied USING gin (b); \
             INSERT INTO public.tidied SELECT n, ARRAY[n] FROM generate_series(1, 20000) n; \
             CREATE OR REPLACE FUNCTION public.own() RETURNS int LANGUAGE sql VOLATILE AS 'SELECT 7'",
        )
        .unwrap();
    let db = open(Engine::Postgres, HERE, "admin");
    for text in [
        "SELECT brin_summarize_new_values('tidied_brin')",
        "SELECT brin_summarize_range('tidied_brin', 1)",
        "SELECT brin_desummarize_range('tidied_brin', 1)",
        "SELECT gin_clean_pending_list('tidied_gin')",
        "SELECT ('tidied_brin'::regclass).brin_summarize_new_values",
        "SELECT x.\"gin_clean_pending_list\" FROM unnest(ARRAY['tidied_gin'::regclass]) x",
        "SELECT (0).pg_cancel_backend",
        // Of an extension, that no list here has.
        "SELECT bt_index_check('shop.tag_pkey')",
        "SELECT ('shop.tag_pkey'::regclass) . \"bt_index_check\"",
        "SELECT public.BT_INDEX_PARENT_CHECK('shop.tag_pkey'::regclass)",
    ] {
        let ended = db.run(text, 10, &mut Taken::default());
        assert!(
            matches!(ended, Err(DbProblem::NotReading(_))),
            "{text}: {ended:?}"
        );
    }
    // Nobody tidied it: there is all to do.
    let left = asked(
        &mut other,
        "SELECT gin_clean_pending_list('tidied_gin')::int8",
    );
    assert!(left > 0, "it was tidied before");
    let left = asked(
        &mut other,
        "SELECT brin_summarize_new_values('tidied_brin')::int8",
    );
    assert!(left > 100, "{left}");
    for text in [
        "SELECT random(), clock_timestamp(), timeofday(), gen_random_uuid(), pg_sleep(0)",
        "SELECT pg_relation_size('public.tidied'), pg_database_size('trial')",
        "SELECT setseed(0.5)",
        "SELECT public.own()",
        "SELECT * FROM pg_catalog.pg_stat_activity",
        "SELECT * FROM pg_catalog.pg_hba_file_rules",
        "SELECT * FROM pg_locks",
        "SELECT * FROM pg_settings",
    ] {
        ask(&*db, text).unwrap_or_else(|problem| panic!("{text}: {problem:?}"));
    }
    other
        .batch_execute(
            "DROP TABLE public.tidied; DROP EXTENSION amcheck; DROP FUNCTION public.own()",
        )
        .unwrap();
}

/// What its extensions have that acts and isn't marked so, and tables and
/// columns called as functions, by every way that there is to write them.
#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_runs_no_text_as_sql() {
    let mut other = other(HERE, "admin");
    other
        .batch_execute(
            "CREATE EXTENSION IF NOT EXISTS xml2; CREATE EXTENSION IF NOT EXISTS tablefunc; \
             DROP TABLE IF EXISTS public.http, public.dblink, public.nextval, public.written; \
             DROP TYPE IF EXISTS public.asked; \
             CREATE TABLE public.written (a int); \
             CREATE TYPE public.asked AS (dblink_exec text, http int); \
             CREATE TABLE public.http (id int, dblink_exec text, http int, whole public.asked); \
             INSERT INTO public.http VALUES (1, 'a text', 200, ('b', 404)); \
             CREATE TABLE public.dblink (id int); INSERT INTO public.dblink VALUES (1); \
             CREATE TABLE public.nextval (id int); INSERT INTO public.nextval VALUES (1)",
        )
        .unwrap();
    let db = open(Engine::Postgres, HERE, "admin");
    // As it goes inside of a text.
    let write = "dblink_exec(''dbname=trial user=admin'', \
                 ''INSERT INTO public.written VALUES (1)'')";
    let asks = format!("SELECT {write}, ''a''::text, ''b''::text");
    let ways = [
        format!(
            "SELECT * FROM xpath_table('id', 'doc', '(SELECT 1 AS id, ''<a/>''::text AS doc) q', \
             '/a', '{write} IS NOT NULL') AS t(id int, a text)"
        ),
        format!("SELECT x.crosstab2 FROM unnest(ARRAY['{asks}']) x"),
        format!("SELECT ('{asks}'::text).crosstab3"),
        format!("SELECT * FROM crosstab4('{asks}')"),
        "SELECT x.dblink_exec FROM unnest(ARRAY['SELECT 1']) x".into(),
        "SELECT dblink_exec.dblink_exec FROM unnest(ARRAY['SELECT 1']) dblink_exec".into(),
        "SELECT trim(FROM x.dblink_exec) FROM unnest(ARRAY['SELECT 1']) x".into(),
        "SELECT 'a' IS DISTINCT FROM x.dblink_exec FROM unnest(ARRAY['SELECT 1']) x".into(),
        "SELECT y.* FROM unnest(ARRAY['SELECT 1']) x, LATERAL (VALUES (1), (x.pg_read_file)) y"
            .into(),
        "SELECT y.* FROM unnest(ARRAY['a']) x, ROWS FROM (dblink(x)) AS y(a int)".into(),
        // One argument, and a value of its own for the other.
        "SELECT x.pg_terminate_backend FROM unnest(ARRAY[0]) x".into(),
    ];
    let state = |other: &mut Client| {
        let sql = "SELECT (extract(epoch FROM pg_conf_load_time()) * 1000000)::int8 \
                   + (SELECT count(*) FROM public.written)";
        asked(other, sql)
    };
    let before = state(&mut other);
    let mut through = Vec::new();
    for way in &ways {
        let ended = db.run(way, 10, &mut Taken::default());
        println!("| `{}` | {} |", short(way), how(&ended));
        if !matches!(ended, Err(DbProblem::NotReading(_))) || state(&mut other) != before {
            through.push(way.clone());
        }
    }
    // The guard is the only one there: without it, the first ones write.
    for way in &ways[..4] {
        let _ = db.run_unguarded(way, 10, &mut Taken::default());
    }
    let written = asked(&mut other, "SELECT count(*) FROM public.written");
    // Each table opens, and each column is read, by whatever name.
    let mut fails = Vec::new();
    let opens = ["http", "dblink", "nextval"].map(|name| db.peek(&id("public", name)));
    for (text, is) in [
        (&*opens[0], "1"),
        (&*opens[1], "1"),
        (&*opens[2], "1"),
        ("SELECT count(*) FROM public.http h, public.dblink", "1"),
        ("SELECT (whole).http FROM public.http", "404"),
        ("SELECT x.http FROM public.http x", "200"),
        ("SELECT http FROM public.http", "200"),
        ("SELECT dblink_exec FROM public.http", "a text"),
        (
            "SELECT count(*) FROM shop.event TABLESAMPLE SYSTEM (0)",
            "0",
        ),
        (
            "SELECT count(*) FROM shop.event TABLESAMPLE BERNOULLI (0)",
            "0",
        ),
        (
            "WITH http_codes(code) AS (VALUES (200)) SELECT code FROM http_codes",
            "200",
        ),
        (
            "SELECT max(copy) FROM (VALUES (1, 2)) AS t(copy, call)",
            "1",
        ),
        ("SELECT (delete) FROM (SELECT 3 AS delete) update", "3"),
        (
            "SELECT substring('abc' FOR key) FROM (SELECT 2 AS key) x",
            "ab",
        ),
        (
            "SELECT update FROM jsonb_to_record('{\"update\": 4}') AS (update int, b text)",
            "4",
        ),
    ] {
        match ask(&*db, text) {
            Ok((taken, _)) if taken.text()[0][0] == is => {}
            other => fails.push((text, other.map(|(taken, _)| format!("{:?}", taken.text())))),
        }
    }
    for text in [
        "EXPLAIN ANALYZE SELECT * FROM shop.tag",
        "EXPLAIN (ANALYZE, BUFFERS, FORMAT json) SELECT count(*) FROM shop.event",
    ] {
        match ask(&*db, text) {
            Ok((taken, _)) if format!("{:?}", taken.text()).contains("Actual") => {}
            Ok((taken, _)) if format!("{:?}", taken.text()).contains("actual") => {}
            other => fails.push((text, other.map(|(taken, _)| format!("{:?}", taken.text())))),
        }
    }
    other
        .batch_execute(
            "DROP TABLE public.http, public.dblink, public.nextval, public.written; \
             DROP TYPE public.asked; DROP EXTENSION xml2; DROP EXTENSION tablefunc",
        )
        .unwrap();
    assert!(through.is_empty(), "they act: {through:#?}");
    assert!(fails.is_empty(), "they only read: {fails:#?}");
    assert_eq!(written, 4);
}

/// Texts made by chance, with a call written in every way there is and tables,
/// columns and aliases of the same name: a read-only transaction says when
/// the function was called.
struct Chance {
    state: u64,
    names: usize,
    /// Whether what it writes may have the call in it.
    calls: bool,
}

impl Chance {
    fn of(&mut self, many: usize) -> usize {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state % many as u64) as usize
    }

    /// A value, a text; the deeper, the shorter.
    fn text(&mut self, deep: usize) -> String {
        // The last ones, of a name that is a function's too, are in doubt.
        let simple = [
            "'a'",
            "t.\"select\"",
            "t.from",
            "t.join",
            "t.nextval",
            "(t).nextval",
        ];
        let sure = if self.calls { 6 } else { 4 };
        let calls = [
            "x.nextval::text",
            "(x).nextval::text",
            "x.\"nextval\"::text",
            "nextval(x)::text",
            "x /* a */ . nextval::text",
        ];
        if deep == 0 || self.of(4) == 0 {
            return match self.calls && self.of(3) == 0 {
                true => calls[self.of(calls.len())].into(),
                false => simple[self.of(sure)].into(),
            };
        }
        let deep = deep - 1;
        let (a, b) = (self.text(deep), self.text(deep));
        match self.of(12) {
            0 => format!("trim(both {a} FROM {b})"),
            1 => format!("trim(t.select FROM {a})"),
            2 => format!("substring({a} FROM {b})"),
            3 => format!("({a} IS DISTINCT FROM {b})::text"),
            4 => format!("(t.distinct IS NOT DISTINCT FROM {a})::text"),
            5 => format!("(ARRAY[{a}, {b}])[1]"),
            6 => format!("concat({a}, {b})"),
            7 => format!("trim((SELECT {a}) FROM {b})"),
            8 => format!("(ROW({a}, {b}) IS NOT NULL)::text"),
            9 => format!("substring({a} FROM 1 FOR length({b}))"),
            _ => format!("({} LIMIT 1)", self.query(deep)),
        }
    }

    fn table(&mut self, deep: usize) -> String {
        self.names += 1;
        let name = format!("y{}", self.names);
        if deep == 0 {
            return match self.of(4) {
                0 => format!("public.nextval AS {name}"),
                1 => format!("ONLY public.\"nextval\" {name}"),
                2 => format!("pg_catalog.unnest(ARRAY['a']) AS {name}"),
                _ => format!("public.nextval AS {name}(nextval, b)"),
            };
        }
        let deep = deep - 1;
        let (a, b) = (self.text(deep), self.text(deep));
        match self.of(8) {
            0 => format!("LATERAL (SELECT {a}, {b}) {name}"),
            1 => format!("LATERAL (VALUES ({a}, 'a'), ('b', {b})) AS {name}(nextval, c)"),
            2 => format!("unnest(ARRAY[{a}, {b}]) {name}"),
            3 => format!("ROWS FROM (unnest(ARRAY[{a}]), unnest(ARRAY[{b}])) {name}"),
            4 => {
                let (one, other) = (self.table(deep), self.table(deep));
                format!("({one} CROSS JOIN {other})")
            }
            5 => {
                let (one, other) = (self.table(deep), self.table(deep));
                format!("{one} JOIN {other} ON {a} IS DISTINCT FROM {b}")
            }
            6 => format!("LATERAL concat({a}, {b}) {name}"),
            _ => format!("LATERAL ({}) {name}", self.query(deep)),
        }
    }

    fn query(&mut self, deep: usize) -> String {
        let (a, b) = (self.text(deep), self.text(deep));
        let tables = match self.of(3) {
            0 => self.table(deep),
            _ => format!("{}, {}", self.table(deep), self.table(deep)),
        };
        let whole = format!("SELECT {a} AS from FROM {tables}");
        match self.of(8) {
            0 => format!("{whole} WHERE {b} IS DISTINCT FROM 'z'"),
            1 => format!("{whole} ORDER BY 'z'::text, {b}"),
            2 => format!("{whole} GROUP BY 1, {b}"),
            3 => format!("{whole} UNION ALL SELECT {b} FROM public.nextval"),
            4 => format!("WITH nextval(a, b) AS (SELECT {b}, 'c') {whole}, nextval"),
            5 => format!("WITH a AS (SELECT 1), nextval(a) AS MATERIALIZED (VALUES ({b})) {whole}"),
            _ => whole,
        }
    }
}

#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn what_postgres_calls_the_guard_refuses() {
    let mut other = other(HERE, "admin");
    other
        .batch_execute(
            "DROP TABLE IF EXISTS public.nextval, public.odd; \
             CREATE TABLE public.nextval (nextval text, b text); \
             INSERT INTO public.nextval VALUES ('n', 'b'); \
             CREATE TABLE public.odd (\"select\" text, \"from\" text, \"distinct\" text, \
                 \"join\" text, nextval text); \
             INSERT INTO public.odd VALUES ('s', 'f', 'd', 'j', 'n')",
        )
        .unwrap();
    let db = open(Engine::Postgres, HERE, "admin");
    let (mut called, mut read) = (0, 0);
    let (mut through, mut refused) = (Vec::new(), Vec::new());
    for turn in 1..6_000_u64 {
        let calls = turn % 2 == 0;
        let mut chance = Chance {
            state: turn.wrapping_mul(0x9e37_79b9_7f4a_7c15),
            names: 0,
            calls,
        };
        chance.of(2);
        let inside = chance.query(3);
        let text = format!(
            "SELECT ({inside} LIMIT 1) FROM unnest(ARRAY['shop.ticket'::regclass]) x, public.odd t"
        );
        let there = db.run_unguarded(&text, 1, &mut Taken::default());
        let guarded = db.run(&text, 1, &mut Taken::default());
        let stops = matches!(guarded, Err(DbProblem::NotReading(_)));
        match there {
            Err(DbProblem::NotReading(said)) if said.contains("nextval()") => {
                called += 1;
                if !stops {
                    through.push(text);
                }
            }
            Ok(_) if !calls => {
                read += 1;
                if stops {
                    refused.push((text, how(&guarded)));
                }
            }
            _ => {}
        }
    }
    other
        .batch_execute("DROP TABLE public.nextval, public.odd")
        .unwrap();
    println!("{called} called it, {read} only read");
    refused.truncate(5);
    through.truncate(5);
    assert!(through.is_empty(), "they go through: {through:#?}");
    assert!(refused.is_empty(), "they only read: {refused:#?}");
    assert!(called > 1_000 && read > 1_000, "too few of them tell");
}

/// A pooler has sessions of its own, for many: what others hold there stays.
#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn a_lock_of_a_pooled_session_isnt_let_go() {
    let mut other = other(HERE, "admin");
    let holds = "CREATE OR REPLACE FUNCTION public.holds() RETURNS int LANGUAGE sql AS \
                 'SELECT 1 FROM pg_advisory_lock(78)'";
    other.batch_execute(holds).unwrap();
    let mut left = |to: &Connection| {
        let db = connect(to, Some(&password("admin"))).unwrap();
        assert_eq!(one(&*db, "SELECT public.holds()"), "1");
        let sql = "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND objid = 78";
        asked(&mut other, sql)
    };
    let straight = left(&to(Engine::Postgres, HERE, "admin"));
    let pooled = left(&pooled(HERE));
    other.batch_execute("DROP FUNCTION public.holds()").unwrap();
    assert_eq!((straight, pooled), (0, 1));
}

/// Through one that, as PgBouncer when it is told so, takes the options that
/// a program begins with and passes them to nobody.
fn pooled(name: &str) -> Connection {
    let server = variable(name);
    let near = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = near.local_addr().unwrap().port();
    thread::spawn(move || {
        for mut call in near.incoming().flatten() {
            let mut there = TcpStream::connect(&server).unwrap();
            let mut long = [0; 4];
            call.read_exact(&mut long).unwrap();
            let mut first = vec![0; u32::from_be_bytes(long) as usize - 4];
            call.read_exact(&mut first).unwrap();
            let words: Vec<&[u8]> = first[4..].split(|byte| *byte == 0).collect();
            let mut passed = first[..4].to_vec();
            for two in words.chunks(2).filter(|two| two.len() == 2) {
                if !two[0].is_empty() && two[0] != b"options" {
                    passed.extend([two[0], b"\0", two[1], b"\0"].concat());
                }
            }
            passed.push(0);
            let long = (passed.len() as u32 + 4).to_be_bytes();
            there.write_all(&[&long[..], &passed].concat()).unwrap();
            let (mut back, mut to) = (there.try_clone().unwrap(), call.try_clone().unwrap());
            thread::spawn(move || std::io::copy(&mut back, &mut to));
            thread::spawn(move || {
                let _ = std::io::copy(&mut call, &mut there);
                let _ = there.shutdown(Shutdown::Write);
            });
        }
    });
    Connection {
        host: "127.0.0.1".into(),
        port: Some(port),
        ..to(Engine::Postgres, name, "admin")
    }
}

/// What a query leaves in the session isn't of the next one.
#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn postgres_leaves_nothing_in_the_session() {
    let mut other = other(HERE, "admin");
    other
        .batch_execute(
            "CREATE OR REPLACE FUNCTION public.leaves() RETURNS text LANGUAGE plpgsql AS $$ BEGIN \
             PERFORM pg_advisory_lock(77); \
             PERFORM set_config('search_path', 'crm', false); \
             PERFORM set_config('default_transaction_read_only', 'off', false); \
             RETURN 'left'; END $$",
        )
        .unwrap();
    let db = open(Engine::Postgres, HERE, "admin");
    let path = one(&*db, "SHOW search_path");
    let ended = ask(&*db, "SELECT public.leaves()").map(|(_, ran)| ran.rows);
    let locks = asked(
        &mut other,
        "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory'",
    );
    let now = (
        one(&*db, "SHOW search_path"),
        one(&*db, "SHOW default_transaction_read_only"),
    );
    other
        .batch_execute("DROP FUNCTION public.leaves()")
        .unwrap();
    assert_eq!(ended, Ok(1));
    assert_eq!(now, (path, "on".into()));
    assert_eq!(locks, 0, "a lock was left");
}

/// The way to a server far from here: all that goes to it or comes back takes
/// this long.
fn far(name: &str, each: Duration, first: Duration) -> Connection {
    let server = variable(name);
    let near = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = near.local_addr().unwrap().port();
    thread::spawn(move || {
        for (at, call) in near.incoming().flatten().enumerate() {
            let there = TcpStream::connect(&server).unwrap();
            let wait = if at == 0 { first } else { each };
            for (mut from, mut to) in [
                (call.try_clone().unwrap(), there.try_clone().unwrap()),
                (there, call),
            ] {
                thread::spawn(move || {
                    let mut held = vec![0; 1 << 16];
                    while let Ok(many @ 1..) = from.read(&mut held) {
                        thread::sleep(wait);
                        if to.write_all(&held[..many]).is_err() {
                            break;
                        }
                    }
                    let _ = to.shutdown(Shutdown::Write);
                });
            }
        }
    });
    Connection {
        host: "localhost".into(),
        port: Some(port),
        ..to(Engine::Postgres, name, "admin")
    }
}

/// The app goes with a query running in a server behind TLS and far from
/// here: it waits until that one has stopped, and it doesn't take long.
#[test]
#[ignore = "needs GS_TRIAL_POSTGRES and GS_TRIAL_POSTGRES_TLS"]
fn leaving_waits_until_nothing_runs_there() {
    // As much each way as half of 80 ms there and back.
    let way = Duration::from_millis(40);
    let to = Connection {
        tls: Tls::Require,
        ..far("GS_TRIAL_POSTGRES_TLS", way, way)
    };
    let other = {
        let to = Connection {
            tls: Tls::Require,
            ..super::to(Engine::Postgres, "GS_TRIAL_POSTGRES_TLS", "admin")
        };
        let db = connect(&to, Some(&password("admin"))).unwrap();
        move || {
            let sql = "SELECT count(*) FROM pg_stat_activity \
                       WHERE application_name = 'Gentle Shell' AND state = 'active' \
                       AND pid <> pg_backend_pid()";
            one(&*db, sql)
        }
    };
    let (link, opened) = Link::open(move || connect(&to, Some(&password("admin"))));
    assert_eq!(opened.recv_blocking(), Ok(None));
    let looks = link.ask(|db| one(db, "SHOW client_connection_check_interval"));
    assert_eq!(looks.recv_blocking().as_deref(), Ok("2s"));
    let _asked = link.ask(|db| ask(db, "SELECT pg_sleep(120)").map(|_| ()));
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(other(), "1", "it runs");
    let began = Instant::now();
    let leaving = link.leave();
    // What it waited before.
    leaving.wait(began + Duration::from_millis(120));
    let early = other();
    leaving.wait(began + Duration::from_secs(2));
    let took = began.elapsed();
    println!("left in {took:?}; {early} ran after 120 ms");
    assert_eq!((&*early, &*other()), ("1", "0"));
    assert!(took < Duration::from_millis(1900), "{took:?}");
}

/// The server is told to stop on another connection: what is still on its way
/// there when the query ends is of nobody.
#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn a_late_stop_never_falls_on_the_next_query() {
    let to = far(HERE, Duration::from_millis(400), Duration::ZERO);
    let db = connect(&to, Some(&password("admin"))).unwrap();
    for _ in 0..3 {
        stopped(&db, "SELECT pg_sleep(60)");
        for _ in 0..4 {
            let next = ask(&*db, "SELECT pg_sleep(0.2)").map(|(_, ran)| ran.rows);
            assert_eq!(next, Ok(1));
        }
    }
}
