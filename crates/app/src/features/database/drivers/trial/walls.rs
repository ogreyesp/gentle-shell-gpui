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
