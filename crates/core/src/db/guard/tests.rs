use super::*;
use Engine::{MySql, Postgres, Sqlite};

fn why(engine: Engine, text: &str) -> Refusal {
    match sql(engine, text) {
        Err(refused) => refused.why,
        Ok(_) => panic!("{engine:?} lets it through: {text}"),
    }
}

fn passes(engine: Engine, text: &str) -> Reading<'_> {
    sql(engine, text).unwrap_or_else(|refused| panic!("{engine:?}, {text}: {refused:?}"))
}

#[test]
fn what_reads_goes_through_in_every_engine() {
    for engine in [Postgres, MySql, Sqlite] {
        for text in [
            "SELECT 1",
            "  select * from t where a = 'delete; drop' ;  ",
            "WITH a AS (SELECT 1), b AS (SELECT 2) SELECT * FROM a, b",
            "VALUES (1, 2)",
            "(SELECT 1) UNION ALL (SELECT 2)",
            "-- the first\nSELECT 1 -- the last ;\n;;",
            "/* ; */ SELECT /* DELETE */ 1",
            "SELECT replace(a, 'x', 'y'), updated, deleted_at FROM t",
            "SELECT t.update FROM t ORDER BY t.delete",
            "SELECT 'it''s; fine'",
            "SELECT count(*) FROM (SELECT 1) AS x",
        ] {
            let reading = passes(engine, text);
            assert_eq!(reading.opens, Opens::Rows, "{text}");
            assert!(text.starts_with(reading.sql), "{text}");
            assert!(!reading.sql.ends_with(';'), "{text}");
        }
    }
    for (engine, text) in [
        (Postgres, "TABLE t"),
        (Postgres, "SELECT $$ ; DELETE FROM t $$, $a$ $$ ; $a$"),
        (
            Postgres,
            r"SELECT '\', E'\'; DELETE', a ? 'b', a::text FROM t",
        ),
        (Postgres, "/* a /* DELETE ; */ */ SELECT 1"),
        (Postgres, "SELECT pg_size_pretty(pg_relation_size('t'))"),
        (Postgres, "SELECT substring('abc' FOR 2)"),
        (MySql, "TABLE t"),
        (MySql, r#"SELECT '\'; DELETE', "a;b", `a;b` FROM t"#),
        (MySql, "SELECT 1--1 # ;"),
        (
            MySql,
            "SELECT @n := @n + 1, INSERT('abc', 1, 1, 'x') FROM t",
        ),
        (MySql, "SELECT /*+ MAX_EXECUTION_TIME(1000) */ 1"),
        (Sqlite, "SELECT [a;b], `c;`, a -> '$.b' FROM t"),
    ] {
        passes(engine, text);
    }
}

#[test]
fn what_is_told_is_known_apart() {
    for (engine, text) in [
        (Postgres, "SHOW server_version"),
        (Postgres, "EXPLAIN SELECT 1"),
        (Postgres, "EXPLAIN VERBOSE SELECT 1"),
        (
            Postgres,
            "EXPLAIN (FORMAT json, COSTS off) WITH a AS (SELECT 1) TABLE a",
        ),
        (Postgres, "EXPLAIN (SELECT 1)"),
        (MySql, "SHOW TABLES"),
        (MySql, "SHOW CREATE TABLE `t`"),
        (MySql, "DESCRIBE t"),
        (MySql, "DESC shop.t"),
        (MySql, "EXPLAIN FORMAT=JSON SELECT 1"),
        (MySql, "EXPLAIN `update`"),
        (MySql, "EXPLAIN FOR CONNECTION 5"),
        (Sqlite, "EXPLAIN QUERY PLAN SELECT 1"),
        (Sqlite, "EXPLAIN SELECT 1"),
        (Sqlite, "PRAGMA table_info('t')"),
        (Sqlite, "PRAGMA main.foreign_key_list(t);"),
        (Sqlite, "PRAGMA user_version"),
    ] {
        assert_eq!(passes(engine, text).opens, Opens::Told, "{text}");
        assert_eq!(opens(engine, text), Opens::Told, "{text}");
    }
    assert_eq!(opens(Postgres, "/* SHOW */ SELECT 1"), Opens::Rows);
}

#[test]
fn only_one_statement_runs() {
    for engine in [Postgres, MySql, Sqlite] {
        for text in [
            "SELECT 1; SELECT 2",
            "SELECT 1; DELETE FROM t",
            "SELECT 1;/* */;SELECT 2",
            "SELECT 'a'; -- b\n DROP TABLE t",
        ] {
            assert_eq!(why(engine, text), Refusal::Several, "{text}");
        }
        for text in ["", "  ", ";", "-- nothing", "/* a */ ; ;"] {
            assert_eq!(why(engine, text), Refusal::Empty, "{text:?}");
        }
        for text in ["SELECT 'a", "SELECT 1 /* a", "SELECT \"a", "SELECT 1\0; x"] {
            assert_eq!(why(engine, text), Refusal::Unclosed, "{text:?}");
        }
    }
    // What is a text for one is two statements for another.
    let text = r"SELECT '\'; DELETE FROM t; --'";
    assert_eq!(why(Postgres, text), Refusal::Several);
    assert_eq!(why(Sqlite, text), Refusal::Several);
    passes(MySql, text);
    assert_eq!(
        why(Postgres, "SELECT /* /* */ 1; DELETE FROM t"),
        Refusal::Unclosed
    );
    assert_eq!(
        why(MySql, "SELECT /* /* */ 1; DELETE FROM t"),
        Refusal::Several
    );
    let refused = sql(Postgres, "SELECT 1 ; SELECT 2").unwrap_err();
    assert_eq!(refused.at, Some(9));
}

#[test]
fn what_begins_with_anything_else_is_refused() {
    for engine in [Postgres, MySql, Sqlite] {
        for word in [
            "INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE", "TRUNCATE", "CREATE", "ALTER",
            "DROP", "GRANT", "REVOKE", "CALL", "DO", "COPY", "LOAD", "SET", "RESET", "BEGIN",
            "COMMIT", "ROLLBACK", "LOCK", "UNLOCK", "VACUUM", "ANALYZE", "REINDEX", "CLUSTER",
            "ATTACH", "DETACH", "KILL", "FLUSH", "EXECUTE", "PREPARE", "DECLARE", "FETCH",
            "LISTEN", "NOTIFY", "HANDLER", "USE", "PURGE", "INSTALL", "whatever",
        ] {
            let text = format!("/* x */ {word} something");
            assert_eq!(why(engine, &text), Refusal::Begins(word.to_uppercase()));
        }
    }
    assert_eq!(
        why(Postgres, "DESCRIBE t"),
        Refusal::Begins("DESCRIBE".into())
    );
    assert_eq!(why(Sqlite, "SHOW TABLES"), Refusal::Begins("SHOW".into()));
    assert_eq!(why(Sqlite, "TABLE t"), Refusal::Begins("TABLE".into()));
    assert_eq!(
        why(Postgres, "(DELETE FROM t)"),
        Refusal::Begins("DELETE".into())
    );
    assert_eq!(
        why(Postgres, "'SELECT 1'"),
        Refusal::Begins("'SELECT 1'".into())
    );
    for text in [
        "PRAGMA journal_mode = DELETE",
        "PRAGMA journal_mode(wal)",
        "PRAGMA x",
        "PRAGMA user_version = 5",
        "PRAGMA writable_schema=ON",
        "PRAGMA wal_checkpoint",
        "PRAGMA",
    ] {
        assert_eq!(
            why(Sqlite, text),
            Refusal::Begins("PRAGMA".into()),
            "{text}"
        );
    }
}

#[test]
fn a_with_that_writes_is_refused() {
    for engine in [Postgres, MySql, Sqlite] {
        for text in [
            "WITH a AS (DELETE FROM t RETURNING *) SELECT * FROM a",
            "WITH a AS (SELECT 1) DELETE FROM t",
            "WITH a AS (SELECT 1) UPDATE t SET b = 1",
            "with a as (select 1), b as (update t set c = 1 returning c) table b",
            "WITH a AS (/* x */ DELETE FROM t) SELECT 1",
        ] {
            assert!(matches!(why(engine, text), Refusal::Word(_)), "{text}");
        }
        assert_eq!(
            why(engine, "WITH a AS (SELECT 1) INSERT INTO t SELECT * FROM a"),
            Refusal::Word("INSERT".into())
        );
        assert_eq!(
            why(engine, "WITH a AS (SELECT 1) REPLACE t SELECT * FROM a"),
            Refusal::Word("REPLACE".into())
        );
    }
    assert_eq!(
        why(
            Postgres,
            "WITH a AS NOT MATERIALIZED (MERGE INTO t USING s ON true WHEN MATCHED THEN DELETE) SELECT 1"
        ),
        Refusal::Word("MERGE".into())
    );
}

#[test]
fn what_goes_to_a_file_or_a_table_is_refused() {
    for (engine, text) in [
        (Postgres, "SELECT * INTO copy FROM t"),
        (Postgres, "SELECT 1INTO x"),
        (MySql, "SELECT * FROM t INTO OUTFILE '/tmp/a'"),
        (MySql, "SELECT 1 into dumpfile '/tmp/a'"),
        (MySql, "SELECT 1 INTO @a"),
        (MySql, "TABLE t INTO OUTFILE '/tmp/a'"),
        (MySql, "EXPLAIN FORMAT=JSON INTO @a SELECT 1"),
    ] {
        assert_eq!(why(engine, text), Refusal::Word("INTO".into()), "{text}");
    }
    assert_eq!(
        why(MySql, "SELECT 1 /*! INTO OUTFILE '/tmp/a' */"),
        Refusal::Comment
    );
    assert_eq!(why(MySql, "SELECT 1 /*!50000 , 2 */"), Refusal::Comment);
    assert_eq!(why(MySql, "SELECT 1 /*M! , 2 */"), Refusal::Comment);
    assert_eq!(
        why(MySql, "SELECT /*+ SET_VAR(sort_buffer_size = 1) */ 1"),
        Refusal::Comment
    );
    // For the others it is only a comment.
    passes(Postgres, "SELECT 1 /*! INTO x */");
}

#[test]
fn what_locks_is_refused() {
    for text in [
        "SELECT * FROM t FOR UPDATE",
        "SELECT * FROM t for /* x */ share",
        "SELECT * FROM t FOR NO KEY UPDATE SKIP LOCKED",
        "SELECT * FROM t FOR KEY SHARE",
        "SELECT * FROM (SELECT * FROM t FOR UPDATE) x",
    ] {
        assert_eq!(why(Postgres, text), Refusal::Locks, "{text}");
    }
    assert_eq!(
        why(MySql, "SELECT * FROM t LOCK IN SHARE MODE"),
        Refusal::Locks
    );
    assert_eq!(
        why(MySql, "SELECT * FROM t FOR UPDATE NOWAIT"),
        Refusal::Locks
    );
}

#[test]
fn an_explain_of_what_writes_is_refused() {
    for (engine, text, word) in [
        (Postgres, "EXPLAIN DELETE FROM t", "DELETE"),
        (Postgres, "EXPLAIN CREATE TABLE a AS SELECT 1", "CREATE"),
        (Postgres, "EXPLAIN (COSTS off) EXECUTE a", "EXECUTE"),
        (MySql, "EXPLAIN UPDATE t SET a = 1", "UPDATE"),
        (MySql, "EXPLAIN FORMAT=JSON DELETE FROM t", "DELETE"),
        (Sqlite, "EXPLAIN QUERY PLAN DELETE FROM t", "DELETE"),
    ] {
        assert_eq!(why(engine, text), Refusal::Begins(word.into()), "{text}");
    }
}

#[test]
fn functions_that_act_are_refused() {
    for name in [
        "pg_terminate_backend",
        "pg_cancel_backend",
        "pg_reload_conf",
        "pg_rotate_logfile",
        "pg_advisory_lock",
        "pg_try_advisory_lock",
        "pg_notify",
        "pg_switch_wal",
        "pg_promote",
        "pg_create_restore_point",
        "pg_backup_start",
        "pg_stat_reset",
        "pg_read_file",
        "pg_ls_dir",
        "pg_file_write",
        "pg_drop_replication_slot",
        "pg_logical_emit_message",
        "pg_stat_statements_reset",
        "pg_whatever_comes_next",
        "set_config",
        "setval",
        "nextval",
        "lo_export",
        "lo_import",
        "lo_unlink",
        "lo_create",
        "lowrite",
        "dblink",
        "dblink_exec",
        "query_to_xml",
        "query_to_xml_and_xmlschema",
        "ts_stat",
        "crosstab",
    ] {
        for text in [
            format!("SELECT {name}(1)"),
            format!("SELECT pg_catalog . \"{name}\" /* x */ (1)"),
            format!("SELECT * FROM {}('a')", name.to_uppercase()),
        ] {
            assert_eq!(
                why(Postgres, &text),
                Refusal::Function(name.into()),
                "{text}"
            );
        }
    }
    assert_eq!(
        why(
            Postgres,
            "SELECT aws_s3.query_export_to_s3('SELECT 1', 'x')"
        ),
        Refusal::Function("query_export_to_s3".into())
    );
    assert_eq!(
        why(Postgres, r#"SELECT U&"\0070g_reload_conf"()"#),
        Refusal::Word("U&\"\"".into())
    );
    for name in [
        "get_lock",
        "release_lock",
        "load_file",
        "sys_exec",
        "sys_eval",
        "nextval",
        "master_pos_wait",
        "group_replication_set_as_primary",
        "keyring_key_remove",
    ] {
        let text = format!("SELECT `{name}`(1)");
        assert_eq!(why(MySql, &text), Refusal::Function(name.into()));
    }
    assert_eq!(
        why(MySql, "SELECT NEXT VALUE FOR s"),
        Refusal::Function("NEXT VALUE FOR".into())
    );
    for name in ["load_extension", "writefile", "edit"] {
        let text = format!("SELECT {name}('a')");
        assert_eq!(why(Sqlite, &text), Refusal::Function(name.into()));
    }
    // A column with such a name isn't a call.
    passes(Postgres, "SELECT nextval, pg_notify FROM t");
    passes(Postgres, "SELECT 'pg_terminate_backend(1)'");
}

#[test]
fn a_return_ends_a_comment_of_postgres() {
    let acts = Refusal::Function("pg_reload_conf".into());
    for text in [
        "SELECT 1 --\r, pg_reload_conf()\n, 2",
        "SELECT 1 -- a\r\n, pg_reload_conf()",
        "SELECT 1 +-- a\rpg_reload_conf()\n",
        "-- a\rSELECT /* -- */ pg_reload_conf()",
    ] {
        assert_eq!(why(Postgres, text), acts, "{text:?}");
    }
    assert_eq!(
        why(Postgres, "SELECT 1 --\r; DELETE FROM t"),
        Refusal::Several
    );
    // For the others it goes on to the end of the line.
    for engine in [MySql, Sqlite] {
        passes(
            engine,
            "SELECT 1 -- a\r, load_file('x'), load_extension('x')\n, 2",
        );
    }
}

#[test]
fn an_escaped_text_goes_on_escaped_in_the_next_line() {
    for text in [
        "SELECT E'a'\n'\\'', pg_reload_conf() -- '",
        "SELECT e'a' -- x\n '\\'', pg_reload_conf() -- '",
        "SELECT E'a'\r'\\'', pg_reload_conf() -- '",
        "SELECT E'a'\t-- x 'y\r\n\n -- z\n\x0c'b'\n'\\'', pg_reload_conf() -- '",
    ] {
        assert_eq!(
            why(Postgres, text),
            Refusal::Function("pg_reload_conf".into()),
            "{text:?}"
        );
    }
    passes(Postgres, "SELECT E'a'\n'\\'; DELETE', 'b\\'");
    // What isn't one text for the server either.
    for text in [
        "SELECT E'a' '\\'', pg_reload_conf() -- '",
        "SELECT E'a' /* x\n */ '\\'', pg_reload_conf() -- '",
    ] {
        assert!(sql(Postgres, text).is_err(), "{text:?}");
    }
    // The other kinds keep their backslashes as letters.
    for kind in ["", "N", "U&", "B", "X"] {
        let text = format!("SELECT {kind}'a'\n'\\', pg_reload_conf(), '\\'");
        assert_eq!(
            why(Postgres, &text),
            Refusal::Function("pg_reload_conf".into()),
            "{text:?}"
        );
    }
}

/// One of a single argument is called as a column of it, without parentheses.
#[test]
fn a_function_after_a_dot_is_a_call_too() {
    for (text, name) in [
        ("SELECT (1234).pg_cancel_backend", "pg_cancel_backend"),
        (
            "SELECT (1234) . /* x */ \"PG_Terminate_Backend\"",
            "pg_terminate_backend",
        ),
        (
            "SELECT x.pg_read_file FROM unnest(ARRAY['/etc/passwd']) x",
            "pg_read_file",
        ),
        (
            "SELECT a[1].pg_log_backend_memory_contexts FROM t",
            "pg_log_backend_memory_contexts",
        ),
        (
            "SELECT ('i'::regclass).brin_summarize_new_values",
            "brin_summarize_new_values",
        ),
        ("SELECT ('DELETE FROM t'::text).dblink_exec", "dblink_exec"),
        (
            "SELECT (t.a).pg_whatever_comes_next FROM t",
            "pg_whatever_comes_next",
        ),
        ("SELECT (5).lo_unlink", "lo_unlink"),
    ] {
        assert_eq!(
            why(Postgres, text),
            Refusal::Function(name.into()),
            "{text}"
        );
    }
    for text in [
        "SELECT * FROM pg_catalog.pg_stat_activity",
        "SELECT a.pg_id, l.http_status, l.exec, l.random FROM pg_catalog.pg_class a, logs l",
        "SELECT (0.1).pg_sleep, (t).name FROM t",
        "SELECT * FROM public.pg_stat_statements s ORDER BY s.calls",
    ] {
        passes(Postgres, text);
    }
}

#[test]
fn what_tidies_an_index_or_leaves_the_server_is_refused() {
    for name in [
        "brin_summarize_new_values",
        "brin_summarize_range",
        "brin_desummarize_range",
        "gin_clean_pending_list",
        "lambda_sync",
        "lambda_async",
        "query_export_to_s3",
        "table_import_from_s3",
        "blob_put",
    ] {
        let text = format!("SELECT {name}('i')");
        assert_eq!(why(Postgres, &text), Refusal::Function(name.into()));
    }
    for call in [
        "azure_storage.blob_get('a')",
        "azure_openai.create_embeddings('a')",
        "aws_lambda.invoke('a')",
        "aws_comprehend.detect_sentiment('a')",
        "\"UTL_FILE\" . put_line('a')",
        "utl_http.request('a')",
        "dbms_pipe.send_message('a')",
        "dbms_scheduler.run_job('a')",
    ] {
        let why = why(Postgres, &format!("SELECT {call}"));
        assert!(matches!(why, Refusal::Function(_)), "{call}: {why:?}");
    }
}

/// What the server says of itself counts, but for what is known not to act.
#[test]
fn a_volatile_function_of_the_server_is_refused() {
    let long = "a_function_whose_name_is_as_long_as_a_name_can_be_for_the_server";
    let volatile: Volatile = [
        "tidy_all",
        "random",
        "pg_sleep",
        "currval",
        "clock_timestamp",
        "gen_random_uuid",
        "pg_relation_size",
        "pg_stat_get_xact_numscans",
        &long[..63],
    ]
    .map(|name| (name.to_string(), true))
    .into();
    let why = |text: &str| match sql_there(Postgres, text, &volatile) {
        Err(refused) => refused.why,
        Ok(_) => panic!("it goes through: {text}"),
    };
    let tidy = Refusal::Function("tidy_all".into());
    for text in [
        "SELECT tidy_all('t')",
        "SELECT TIDY_all /* x */ -- y\r ('t')",
        "SELECT \"tidy_all\"('t')",
        "SELECT pg_catalog.tidy_all('t')",
        "SELECT \"any\" . \"Tidy_All\"('t')",
        "SELECT * FROM t WHERE a = tidy_all(b)",
        "SELECT ('t'::regclass).tidy_all",
        "SELECT x.tidy_all FROM t x",
        "EXPLAIN SELECT tidy_all('t')",
    ] {
        assert_eq!(why(text), tidy, "{text:?}");
    }
    for text in [
        r#"SELECT U&"t\0069dy_all"('t')"#,
        r#"SELECT u&"!0074idy_all" UESCAPE '!' ('t')"#,
    ] {
        assert_eq!(why(text), Refusal::Word("U&\"\"".into()), "{text}");
    }
    assert!(matches!(
        why(&format!("SELECT {long}()")),
        Refusal::Function(_)
    ));
    for text in [
        "SELECT random(), pg_sleep(0), currval('s'), clock_timestamp(), gen_random_uuid()",
        "SELECT pg_relation_size('t'), pg_stat_get_xact_numscans(1), lower('A'), own('a')",
        "SELECT tidy_all, 'tidy_all()' FROM tidy_all",
    ] {
        assert!(sql_there(Postgres, text, &volatile).is_ok(), "{text}");
        // Without its answer, what is written here goes on.
        passes(Postgres, text);
    }
    passes(
        Postgres,
        "SELECT tidy_all('t'), setseed(0.1), timeofday(), lastval()",
    );
}

/// They aren't `VOLATILE`, and run a text as SQL all the same.
#[test]
fn what_runs_a_text_as_sql_is_refused() {
    let told: Volatile = [("nextval".into(), true)].into();
    for (text, name) in [
        (
            "SELECT * FROM xpath_table('a','b','c','d','e') AS t(a int)",
            "xpath_table",
        ),
        ("SELECT xpath_table('a','b','c','d','e')", "xpath_table"),
        ("SELECT * FROM crosstab4('q')", "crosstab4"),
        ("SELECT * FROM connectby('a','b','c','d',0)", "connectby"),
        ("SELECT x.crosstab2 FROM unnest(ARRAY['q']) x", "crosstab2"),
        ("SELECT ('q'::text).crosstab", "crosstab"),
        ("SELECT x . \"CROSSTAB3\" FROM t x", "crosstab3"),
        ("SELECT x.crosstab4 FROM t x", "crosstab4"),
    ] {
        for told in [&told, &Volatile::new()] {
            let why = sql_there(Postgres, text, told).unwrap_err().why;
            assert_eq!(why, Refusal::Function(name.into()), "{text}");
        }
    }
    let why = why(Postgres, "SELECT x.ts_stat FROM unnest(ARRAY['q']) x");
    assert_eq!(why, Refusal::Function("ts_stat".into()));
}

/// What a server with `http`, `dblink` and `pg_cron` tells.
fn told() -> Volatile {
    [
        ("http", true),
        ("dblink", true),
        ("dblink_exec", true),
        ("nextval", true),
        ("pg_reload_conf", false),
        ("schedule", false),
        ("tidy", false),
    ]
    .map(|(name, alone)| (name.to_string(), alone))
    .into()
}

#[test]
fn a_table_or_a_column_called_as_a_function_is_read() {
    // The server told that they need more than one argument, or that they
    // aren't there: a column of anything can't be them.
    for text in [
        "SELECT e.schedule, e.tidy, e.http_get, e.pg_prewarm FROM events e",
        "SELECT (e.a).schedule, (e).tidy, (e.a).http_status FROM events e",
        "SELECT * FROM events e WHERE e.schedule > 1 ORDER BY e.schedule",
    ] {
        sql_there(Postgres, text, &told()).unwrap_or_else(|why| panic!("{text}: {why:?}"));
    }
    for told in [&told(), &Volatile::new()] {
        for text in [
            "SELECT * FROM public.http",
            "SELECT * FROM \"public\".\"http\" LIMIT 1000;",
            "SELECT http, nextval FROM public.nextval WHERE http IS NOT NULL",
            "SELECT * FROM ONLY public.dblink AS d",
            "SELECT * FROM a, public.dblink d, shop.public.nextval",
            "SELECT * FROM a JOIN public.http USING (id) LEFT JOIN public.dblink b ON a.id = b.id, public.nextval",
            "SELECT * FROM (public.http h CROSS JOIN public.dblink)",
            "TABLE public.http",
            "WITH a AS (SELECT * FROM public.http) TABLE public.dblink",
            "SELECT (SELECT count(*) FROM public.http) FROM public.dblink UNION SELECT 1 FROM public.http",
            "SELECT 1 FROM a WHERE EXISTS (SELECT FROM public.http)",
            // Names that are given there, with their columns.
            "WITH http_codes(code) AS (VALUES (1)) SELECT * FROM http_codes",
            "WITH a AS (SELECT 1), dblink(b, \"c\") AS NOT MATERIALIZED (SELECT 1, 2) TABLE dblink",
            "WITH RECURSIVE http (n) AS ((SELECT 1) UNION SELECT n + 1 FROM http) SELECT * FROM http",
            "SELECT * FROM a AS dblink(b, c)",
            "SELECT * FROM (SELECT 1) AS http(b) JOIN x AS nextval(c) ON true",
        ] {
            sql_there(Postgres, text, told).unwrap_or_else(|why| panic!("{text}: {why:?}"));
        }
    }
}

/// Where a `FROM`, a comma or an `AS` isn't of a table.
#[test]
fn what_only_looks_like_a_table_is_still_a_call() {
    for text in [
        "SELECT x.dblink_exec FROM a x",
        "SELECT x.\"DBLINK_EXEC\" FROM a x",
        "SELECT (x).dblink_exec, x.* FROM a x",
        "SELECT ((x.a)).dblink_exec FROM a x",
        "SELECT x.a[1].dblink_exec FROM a x",
        "SELECT dblink_exec.dblink_exec FROM unnest(ARRAY['q']) dblink_exec",
        "SELECT trim(FROM x.dblink_exec) FROM a x",
        "SELECT trim(both 'a' FROM x.dblink_exec) FROM a x",
        "SELECT substring('a' FROM x.dblink_exec) FROM a x",
        "SELECT extract(epoch FROM x.dblink_exec) FROM a x",
        "SELECT trim(t.select FROM x.dblink_exec) FROM a x",
        "SELECT trim((SELECT 'a') FROM x.dblink_exec) FROM a x",
        "SELECT trim((SELECT 'a' FROM a) FROM x.dblink_exec) FROM a x",
        "SELECT 'a' IS DISTINCT FROM x.dblink_exec FROM a x",
        "SELECT 'a' IS NOT DISTINCT /* */ FROM x.dblink_exec FROM a x",
        "SELECT 1 FROM a x JOIN b ON x.a IS DISTINCT FROM x.dblink_exec",
        "SELECT 1 FROM a x JOIN b ON x.dblink_exec = 'x'",
        "SELECT 1 FROM a x JOIN b ON (x.a, x.dblink_exec) = (1, 2)",
        "SELECT 1 FROM a x JOIN b ON x.a = ANY (ARRAY[x.a, x.dblink_exec])",
        "SELECT 1 FROM a x, unnest(ARRAY[x.a, x.dblink_exec])",
        "SELECT 1 FROM a x, f(x.a, x.dblink_exec)",
        "SELECT 1 FROM a x, LATERAL (SELECT x.dblink_exec) y",
        "SELECT 1 FROM a x, LATERAL (VALUES (x.a, x.dblink_exec)) y",
        "SELECT 1 FROM a x, LATERAL (VALUES (x.a), (x.dblink_exec)) y",
        "SELECT 1 FROM a x, (VALUES (1), (x.dblink_exec)) y",
        "SELECT 1 FROM a x, ROWS FROM (unnest(x.a), unnest(x.dblink_exec)) y",
        "SELECT 1 FROM a x ORDER BY x.a, x.dblink_exec",
        "SELECT 1 FROM a x GROUP BY x.a, x.dblink_exec",
        "SELECT 1 FROM a x WHERE x.a IN (1, x.dblink_exec)",
        "SELECT 1 FROM a x WINDOW w AS (ORDER BY 1), v AS (ORDER BY x.dblink_exec)",
        "SELECT 1 FROM a x HAVING x.dblink_exec = '' ORDER BY 1, x.dblink_exec",
        "SELECT 1 FROM a UNION SELECT x.a, x.dblink_exec FROM a x",
        "SELECT x.a, x.dblink_exec FROM a x",
        "SELECT * FROM dblink('q') AS (a int)",
        "SELECT * FROM a, dblink('q') AS (a int)",
        "SELECT * FROM a, dblink(q) AS (values int)",
        "SELECT * FROM a, public.dblink(q) AS dblink(b int)",
        "SELECT * FROM a, LATERAL dblink(a.b) AS (c int)",
        "SELECT * FROM a JOIN dblink('q') AS t(a int) ON true",
        "SELECT * FROM ROWS FROM (dblink('q') AS (a int))",
        "WITH a(b) AS (SELECT dblink('q')) SELECT * FROM a",
        "WITH a AS (SELECT 1) SELECT 1, dblink(a) FROM a",
        "SELECT DISTINCT ON (a) dblink_exec(a) FROM a",
        "SELECT CAST(dblink_exec('q') AS text)",
    ] {
        let why = sql_there(Postgres, text, &told()).map(drop);
        let why = why.expect_err(text).why;
        assert!(matches!(why, Refusal::Function(_)), "{text}: {why:?}");
    }
}

#[test]
fn a_sample_of_a_table_is_read() {
    for told in [&told(), &Volatile::new()] {
        for text in [
            "SELECT * FROM a TABLESAMPLE SYSTEM (10)",
            "SELECT * FROM a b TABLESAMPLE system(0.1) REPEATABLE (3) WHERE b.c = 1",
            "SELECT * FROM a TABLESAMPLE BERNOULLI (10)",
        ] {
            sql_there(Postgres, text, told).unwrap_or_else(|why| panic!("{text}: {why:?}"));
        }
    }
    assert_eq!(
        why(Postgres, "SELECT system(10)"),
        Refusal::Function("system".into())
    );
    assert_eq!(
        why(Postgres, "SELECT 1 FROM a TABLESAMPLE SYSTEM (dblink('q'))"),
        Refusal::Function("dblink".into())
    );
}

/// A word that begins a statement is a name anywhere else.
#[test]
fn a_column_called_as_a_statement_is_read() {
    for word in [
        "copy", "call", "do", "set", "lock", "execute", "truncate", "merge", "insert", "update",
        "delete", "replace",
    ] {
        for text in [
            "SELECT max({}) FROM t",
            "SELECT ({}) FROM t",
            "SELECT {}, t.{}, ({} IS NULL), ({} + 1), (1 + {}) {} FROM t",
            "SELECT count(*) AS {}, ({}) AS b FROM t WHERE ({} = 1 OR {} IN (1, 2))",
            "SELECT string_agg({}, ',' ORDER BY {}) FROM t GROUP BY ({}, a) ORDER BY ({})",
            "SELECT count(*) {} FROM t",
            "SELECT * FROM (SELECT 1) {} WHERE {} IN (1, 2)",
            "WITH {} AS (SELECT 1), a AS (SELECT ({}) FROM t) SELECT ({}) FROM {}",
            "WITH a ({}) AS (SELECT 1) SELECT {} FROM a",
            "SELECT a FROM t AS x({}, b)",
        ] {
            for engine in [Postgres, MySql, Sqlite] {
                passes(engine, &text.replace("{}", word));
            }
        }
        let text = format!("SELECT * FROM json_to_record(a) AS ({word} int, b text)");
        passes(Postgres, &text);
    }
    for text in [
        "SELECT substring(a FOR key), substring(a FROM 1 FOR no) FROM t",
        "SELECT overlay(a PLACING b FROM 1 FOR share) FROM t",
        "SELECT t.into, t.for FROM t",
    ] {
        passes(Postgres, text);
    }
    passes(MySql, "DESCRIBE copy");
    passes(
        MySql,
        "SELECT * FROM t WHERE `lock` IN (1) AND t.lock IN (2)",
    );
}

#[test]
fn a_statement_that_writes_is_found_wherever_it_may_be() {
    for engine in [Postgres, MySql, Sqlite] {
        for text in [
            "WITH a AS (UPDATE t SET b = 1) SELECT 1",
            "WITH a AS (UPDATE t SET b = 1, c = 2 RETURNING *) SELECT 1",
            "WITH a AS MATERIALIZED (UPDATE ONLY t SET b = 1) SELECT 1",
            "WITH a AS (UPDATE x.t SET b = 1) SELECT 1",
            "WITH a (b) AS (SELECT 1) DELETE FROM t",
            "WITH a AS (SELECT 1), b AS (SELECT 2) UPDATE t SET c = 1",
            "WITH RECURSIVE a AS (SELECT 1) SEARCH DEPTH FIRST BY b SET c DELETE FROM t",
            "WITH RECURSIVE a AS (SELECT 1) CYCLE b SET c USING d DELETE FROM t",
            "SELECT * FROM (WITH a AS (SELECT 1) DELETE FROM t) x",
            "SELECT * FROM (WITH a AS (DELETE FROM t) SELECT 1) x",
            "SELECT * FROM (DELETE FROM t RETURNING *) x",
            "SELECT * FROM (UPDATE t SET b = 1 RETURNING *) x",
            "WITH a AS (SELECT 1) CALL b()",
            "EXPLAIN WITH a AS (DELETE FROM t RETURNING *) SELECT 1",
        ] {
            let why = why(engine, text);
            assert!(
                matches!(why, Refusal::Word(_)),
                "{engine:?} {text}: {why:?}"
            );
        }
    }
    assert_eq!(
        why(Postgres, "WITH a AS (UPDATE \"t\" AS x SET b = 1) SELECT 1"),
        Refusal::Word("UPDATE".into())
    );
    assert_eq!(
        why(Postgres, "(SELECT * FROM t) FOR UPDATE"),
        Refusal::Locks
    );
    assert_eq!(why(Postgres, "TABLE t FOR SHARE"), Refusal::Locks);
}

/// It does no more than running it: what it explains is judged as itself.
#[test]
fn an_explain_that_runs_is_as_good_as_what_it_runs() {
    for (engine, text) in [
        (Postgres, "EXPLAIN ANALYZE SELECT 1"),
        (
            Postgres,
            "EXPLAIN ANALYZE VERBOSE WITH a AS (SELECT 1) TABLE a",
        ),
        (Postgres, "EXPLAIN (ANALYZE, BUFFERS, FORMAT json) SELECT 1"),
        (Postgres, "EXPLAIN (COSTS off, \"analyze\" true) (SELECT 1)"),
        (MySql, "EXPLAIN ANALYZE SELECT 1"),
        (MySql, "EXPLAIN ANALYZE FORMAT=TREE SELECT 1"),
        (MySql, "DESCRIBE ANALYZE WITH a AS (SELECT 1) SELECT 1"),
        (MySql, "ANALYZE SELECT 1"),
        (MySql, "ANALYZE FORMAT=JSON SELECT 1"),
    ] {
        assert_eq!(passes(engine, text).opens, Opens::Told, "{text}");
        assert_eq!(opens(engine, text), Opens::Told, "{text}");
    }
    for (engine, text, why_not) in [
        (
            Postgres,
            "EXPLAIN ANALYZE DELETE FROM t",
            Refusal::Begins("DELETE".into()),
        ),
        (
            Postgres,
            "EXPLAIN VERBOSE ANALYSE DELETE FROM t",
            Refusal::Begins("DELETE".into()),
        ),
        (
            Postgres,
            "EXPLAIN (ANALYZE) CREATE TABLE a AS SELECT 1",
            Refusal::Begins("CREATE".into()),
        ),
        (
            Postgres,
            "EXPLAIN (ANALYZE) EXECUTE a",
            Refusal::Begins("EXECUTE".into()),
        ),
        (
            Postgres,
            "EXPLAIN ANALYZE SELECT pg_reload_conf()",
            Refusal::Function("pg_reload_conf".into()),
        ),
        (
            Postgres,
            "EXPLAIN ANALYZE WITH a AS (DELETE FROM t RETURNING *) SELECT 1",
            Refusal::Word("DELETE".into()),
        ),
        (
            Postgres,
            "EXPLAIN ANALYZE SELECT 1 INTO a",
            Refusal::Word("INTO".into()),
        ),
        (
            Postgres,
            "ANALYZE SELECT 1",
            Refusal::Begins("ANALYZE".into()),
        ),
        (
            MySql,
            "EXPLAIN ANALYZE UPDATE t SET a = 1",
            Refusal::Begins("UPDATE".into()),
        ),
        (
            MySql,
            "EXPLAIN ANALYZE SELECT load_file('a')",
            Refusal::Function("load_file".into()),
        ),
        (MySql, "EXPLAIN ANALYZE t", Refusal::Begins("T".into())),
        (
            MySql,
            "ANALYZE DELETE FROM t",
            Refusal::Begins("ANALYZE".into()),
        ),
        (
            MySql,
            "ANALYZE FORMAT=JSON UPDATE t SET a = 1",
            Refusal::Begins("ANALYZE".into()),
        ),
        // It writes what it counts.
        (MySql, "ANALYZE TABLE t", Refusal::Begins("ANALYZE".into())),
        (
            MySql,
            "ANALYZE LOCAL TABLE t",
            Refusal::Begins("ANALYZE".into()),
        ),
        (MySql, "ANALYZE", Refusal::Begins("ANALYZE".into())),
        (
            Sqlite,
            "EXPLAIN ANALYZE SELECT 1",
            Refusal::Begins("ANALYZE".into()),
        ),
    ] {
        assert_eq!(why(engine, text), why_not, "{text}");
    }
}

#[test]
fn a_function_of_the_users_own_in_mysql_runs() {
    for name in [
        "test_total",
        "service_level",
        "http_status_text",
        "sys_date",
        "audit_total",
        "lambda_calculus",
    ] {
        passes(MySql, &format!("SELECT {name}(1), shop.{name}(2)"));
    }
    for name in [
        "http_get",
        "http_post",
        "http_put",
        "http_delete",
        "service_get_read_locks",
        "service_get_write_locks",
        "service_release_locks",
        "sys_exec",
        "sys_eval",
        "sys_set",
        "audit_log_filter_set_user",
        "audit_api_message_emit_udf",
        "lambda_async",
        "lambda_sync",
    ] {
        assert_eq!(
            why(MySql, &format!("SELECT {name}('a')")),
            Refusal::Function(name.into())
        );
    }
}

#[test]
fn the_pragmas_that_only_tell_do_it_without_a_value() {
    for name in [
        "journal_mode",
        "cache_size",
        "synchronous",
        "busy_timeout",
        "locking_mode",
        "query_only",
        "main.wal_autocheckpoint",
        "foreign_key_check",
    ] {
        passes(Sqlite, &format!("PRAGMA {name}"));
    }
    passes(Sqlite, "PRAGMA foreign_key_check(t)");
    for text in [
        "PRAGMA cache_size = 5",
        "PRAGMA cache_size(5)",
        "PRAGMA synchronous = OFF",
        "PRAGMA locking_mode(exclusive)",
        "PRAGMA optimize",
        "PRAGMA wal_checkpoint",
        "PRAGMA incremental_vacuum",
        "PRAGMA shrink_memory",
        "PRAGMA case_sensitive_like",
    ] {
        assert_eq!(why(Sqlite, text), Refusal::Begins("PRAGMA".into()));
    }
}

/// For both servers `\N` ends there, whatever comes against it.
#[test]
fn a_null_of_mysql_lets_go_of_the_word_after_it() {
    assert_eq!(why(MySql, r"SELECT \NLOCK IN SHARE MODE"), Refusal::Locks);
    for text in [r"SELECT \NINTO OUTFILE '/tmp/a'", r"SELECT 1, \NINTO @a"] {
        assert_eq!(why(MySql, text), Refusal::Word("INTO".into()), "{text}");
    }
    passes(MySql, r"SELECT \N, \N AS a, coalesce(\N, 1)");
}

/// What is of another program's console is refused, saying how it is asked
/// here.
#[test]
fn an_order_of_a_console_says_how_it_is_asked_here() {
    for (engine, text) in [
        (Postgres, "\\dt"),
        (Postgres, "  \\d+ \"a b"),
        (Postgres, "\\copy t to 'a.csv'"),
        (MySql, "\\s"),
        (Sqlite, ".tables"),
        (Sqlite, "\n.schema 'x"),
        (Engine::Mongo, "db.user.find({})"),
        (Engine::Mongo, " db[\"user\"].find()"),
        (Engine::Mongo, "db.getCollection('a \"b').deleteMany({})"),
        (Engine::Mongo, "show collections"),
        (Engine::Mongo, "use shop"),
    ] {
        let refused = check(engine, text).expect_err(text);
        let Refusal::Console(as_query) = &refused.why else {
            panic!("{text}: {refused:?}")
        };
        assert_eq!(check(engine, as_query), Ok(()), "{as_query}");
        let as_query = as_query.clone();
        assert_eq!(DbProblem::from(refused), DbProblem::Console(as_query));
    }
    for (text, collection) in [
        ("db.user.find({a: 1})", "user"),
        ("db.a.b.aggregate([])", "a.b"),
        ("db['it is'].find()", "it is"),
        ("db.getCollection('a \"b').find()", "a \"b"),
        ("db.stats()", "collection"),
        ("show dbs", "collection"),
    ] {
        let Refusal::Console(as_query) = ask(text).unwrap_err().why else {
            panic!("{text}")
        };
        assert_eq!(ask(&as_query).unwrap().collection, collection, "{text}");
    }
}

#[test]
fn a_value_that_is_missing_has_its_place() {
    for (engine, text, at) in [
        (Postgres, "SELECT $1", 7),
        (MySql, "SELECT ?", 7),
        (Sqlite, "SELECT :a", 7),
        (Sqlite, "SELECT 1, @a", 10),
        // It would be a name up to its parenthesis, with the quote inside.
        (Sqlite, "SELECT #a('), '1', '", 7),
    ] {
        let refused = sql(engine, text).unwrap_err();
        assert_eq!(refused.why, Refusal::Parameter, "{text}");
        assert_eq!(
            DbProblem::from(refused),
            DbProblem::Query {
                said: "it has a parameter without a value".into(),
                at: Some(at)
            }
        );
    }
    assert!(matches!(
        DbProblem::from(sql(Postgres, "DROP TABLE t").unwrap_err()),
        DbProblem::NotReading(said) if said.starts_with("DROP")
    ));
}

#[test]
fn no_text_makes_it_panic() {
    let pieces = [
        "SELECT",
        "(",
        ")",
        ";",
        "'",
        "\"",
        "$$",
        "$a$",
        "/*",
        "*/",
        "--",
        "\n",
        "ñ",
        "\\",
        "E'",
        "EXPLAIN",
        "PRAGMA",
        ".",
        "1",
        "U&",
        "`",
        "[",
        "]",
        "#",
        "FORMAT",
        "=",
        "FOR",
        "",
        "CHECKSUM TABLE",
        "JOIN",
        "/",
        "ISODate(",
        ":",
        "new ",
    ];
    for engine in [Postgres, MySql, Sqlite, Engine::Mongo] {
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    let _ = check(engine, &format!("{a}{b}{c}"));
                    let _ = check(engine, &format!("{a} {b} {c}"));
                }
            }
        }
    }
}

/// A word after a dot is a name: it opens nothing for what follows it.
#[test]
fn a_column_called_as_hides_no_call() {
    for text in [
        "SELECT 1 FROM a x JOIN b t ON t.as ORDER BY 1, x.dblink_exec",
        "SELECT 1 FROM a x JOIN b t ON t.as GROUP BY 1, x.dblink_exec",
        "SELECT 1 FROM a x, public.as ORDER BY 1, x.dblink_exec",
        "SELECT 1 FROM a x JOIN b ON join(x.dblink_exec) = 'a'",
    ] {
        assert!(sql_there(Postgres, text, &told()).is_err(), "{text}");
    }
}

/// `JOIN` is a name for a function too, wherever a value or a table goes.
#[test]
fn a_function_called_join_hides_no_call() {
    for text in [
        "SELECT 1 FROM a x, join(x.dblink_exec) y",
        "SELECT 1 FROM a x, LATERAL join(x.dblink_exec) y",
        "SELECT 1 FROM a x JOIN join(x.dblink_exec) y ON true",
        "SELECT 1 FROM a x, ROWS FROM (join(x.dblink_exec)) y",
        "SELECT 1 FROM a x, ROWS FROM (f(1), join(x.dblink_exec)) y",
        "SELECT 1 FROM a x JOIN b ON x.a = 'b' AND NOT join(x.dblink_exec)",
        "SELECT 1 FROM a x JOIN b ON x.a IS DISTINCT FROM join(x.dblink_exec)",
        "SELECT 1 FROM a x JOIN b ON x.a LIKE join(x.dblink_exec)",
        "SELECT 1 FROM a x JOIN b ON CASE WHEN join(x.dblink_exec) THEN true END",
        "SELECT 1 FROM a x JOIN b ON x.a BETWEEN join(x.dblink_exec) AND 'z'",
        "SELECT 1 FROM a x JOIN b ON 2 * join(x.dblink_exec) = 2",
        "SELECT 1 FROM a x JOIN b ON x.a OPERATOR(pg_catalog.=) join(x.dblink_exec)",
        "SELECT 1 FROM a x TABLESAMPLE join (x.dblink_exec)",
    ] {
        assert!(sql_there(Postgres, text, &told()).is_err(), "{text}");
    }
    // The ones that join.
    for text in [
        "SELECT 1 FROM a x JOIN (public.http h CROSS JOIN public.dblink) ON true",
        "SELECT 1 FROM a JOIN b ON a.c = b.c LEFT JOIN (public.http h CROSS JOIN a) ON true",
        "SELECT 1 FROM a JOIN b ON (a.c = b.c) JOIN (public.http h CROSS JOIN a) ON true",
        "SELECT 1 FROM a JOIN b USING (c) JOIN (public.http h CROSS JOIN a) ON true",
        "SELECT t.distinct FROM public.http, public.dblink",
        "SELECT 1 FROM a JOIN b ON true JOIN (public.http h CROSS JOIN a) ON true",
        "SELECT 1 FROM a JOIN b ON a.c IS NULL JOIN (public.http h CROSS JOIN a) ON true",
        "SELECT 1 FROM (unnest(ARRAY[1]) WITH ORDINALITY y CROSS JOIN public.http h) z",
    ] {
        sql_there(Postgres, text, &told()).unwrap_or_else(|why| panic!("{text}: {why:?}"));
    }
}

#[test]
fn a_variable_that_ends_in_a_dot_hides_no_word() {
    for text in [
        "ANALYZE SELECT @a. INTO OUTFILE '/tmp/a'",
        "SELECT @a./**/INTO @b",
        "SELECT a FROM t WHERE a > @a. LOCK IN SHARE MODE",
        "SELECT a FROM t WHERE a > @a. FOR UPDATE",
        "SELECT @a. , NEXT VALUE FOR s",
        "SELECT 1 + @a.\nINTO @b",
    ] {
        assert!(sql(MySql, text).is_err(), "{text}");
    }
    // One that touches its dot is a name.
    for text in ["SELECT t.into, t .lock, `t`.for FROM t", "SELECT @a.into"] {
        passes(MySql, text);
    }
}

#[test]
fn a_column_called_recursive_hides_no_statement() {
    for text in [
        "WITH RECURSIVE t(n) AS (SELECT 1) SEARCH DEPTH FIRST BY n SET recursive DELETE FROM w",
        "WITH RECURSIVE t(n) AS (SELECT 1) CYCLE n SET c USING recursive UPDATE w SET n = 1",
        "WITH RECURSIVE t(n) AS (SELECT 1) CYCLE n SET recursive USING c DELETE FROM w",
    ] {
        assert!(sql(Postgres, text).is_err(), "{text}");
    }
    passes(
        Postgres,
        "WITH RECURSIVE delete AS (SELECT 1) SEARCH DEPTH FIRST BY n SET recursive SELECT 1",
    );
    // One of its queries may be called so.
    for text in [
        "WITH ordinality AS (SELECT 1) DELETE FROM w",
        "SELECT 1 FROM a, (WITH ordinality AS (SELECT 1) DELETE FROM w) x",
    ] {
        assert!(sql(Postgres, text).is_err(), "{text}");
    }
}

/// `1_000.` is a number whole since PostgreSQL 16, and what follows a word.
#[test]
fn a_number_with_its_digits_in_groups_hides_no_word() {
    for text in [
        "SELECT 1_000. INTO a",
        "SELECT a FROM t WHERE a > 1_000. FOR UPDATE",
        "SELECT 1 FROM a x JOIN b ON x.b > 1_0. ORDER BY 1, x.dblink_exec",
    ] {
        assert!(sql_there(Postgres, text, &told()).is_err(), "{text}");
    }
    passes(Postgres, "SELECT 1_000, 1_0.5_0e1_0, a_1.into FROM a_1");
}

/// `values` there is an option's name, and what comes after it what it runs.
#[test]
fn an_option_of_explain_called_as_a_statement_hides_none() {
    for text in [
        "EXPLAIN (values, analyze) DELETE FROM w",
        "EXPLAIN (select, analyze) CREATE TABLE a AS SELECT 1",
        "EXPLAIN (table) EXECUTE a",
    ] {
        assert!(sql(Postgres, text).is_err(), "{text}");
    }
    for text in [
        "EXPLAIN (VALUES (1)) UNION (SELECT 2)",
        "EXPLAIN ((SELECT 1) ORDER BY 1) LIMIT 1",
        "EXPLAIN (TABLE a)",
    ] {
        passes(Postgres, text);
    }
}

/// What people write and is as good as what already ran.
#[test]
fn what_can_be_read_with_no_risk_is_read() {
    for text in [
        "PRAGMA table_info = t",
        "PRAGMA main.index_list = 'i'",
        "PRAGMA foreign_key_list=\"t\";",
    ] {
        assert_eq!(passes(Sqlite, text).opens, Opens::Told, "{text}");
    }
    for text in [
        "PRAGMA table_info =",
        "PRAGMA table_info = t u",
        "PRAGMA cache_size = 5",
        "PRAGMA journal_mode = wal",
        "PRAGMA optimize = 1",
    ] {
        assert_eq!(why(Sqlite, text), Refusal::Begins("PRAGMA".into()));
    }
    for text in [
        "CHECKSUM TABLE t",
        "checksum table `a b`, shop.t, `shop`.`t` EXTENDED",
        "CHECKSUM TABLE t QUICK;",
    ] {
        assert_eq!(passes(MySql, text).opens, Opens::Told, "{text}");
        assert_eq!(opens(MySql, text), Opens::Told, "{text}");
    }
    for text in [
        "CHECKSUM TABLE",
        "CHECKSUM TABLE t,",
        "CHECKSUM TABLE t DELETE FROM t",
        "CHECKSUM TABLE t (SELECT 1)",
        "CHECKSUM t",
    ] {
        assert_eq!(why(MySql, text), Refusal::Begins("CHECKSUM".into()));
    }
    assert_eq!(
        why(Postgres, "CHECKSUM TABLE t"),
        Refusal::Begins("CHECKSUM".into())
    );
    // What a dump writes, there and only so.
    passes(MySql, "SELECT /*!40001 SQL_NO_CACHE */ * FROM `t`");
    for text in [
        "SELECT 1 /*!40001 SQL_NO_CACHE */",
        "SELECT 1 AS /*!40001 SQL_NO_CACHE */ get_lock('a', 1)",
        "SELECT /*!40001 SQL_NO_CACHE, get_lock('a', 1), */ 1",
        "SELECT /*!40101 SQL_NO_CACHE */ 1",
        "SELECT /*!99999 SQL_NO_CACHE */ 1",
    ] {
        assert_eq!(why(MySql, text), Refusal::Comment, "{text}");
    }
}

mod of_mongo {
    use super::*;

    fn why(text: &str) -> Refusal {
        match ask(text) {
            Err(refused) => refused.why,
            Ok(_) => panic!("it goes through: {text}"),
        }
    }

    #[test]
    fn a_find_is_read_whole() {
        let asked = ask(
            r#"{"collection": "orders", "filter": {"at": {"$gt": {"$date": "2026-01-01T00:00:00Z"}}},
                "projection": {"_id": 0}, "sort": {"b": 1, "a": -1}, "skip": 5, "limit": 20}"#,
        )
        .unwrap();
        assert_eq!(asked.collection, "orders");
        let Asked::Find {
            filter,
            projection,
            sort,
            skip,
            limit,
        } = asked.what
        else {
            panic!("a find")
        };
        assert!(filter.contains_key("at") && projection.contains_key("_id"));
        // In the order they are written.
        assert_eq!(sort.keys().collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!((skip, limit), (5, Some(20)));
        let bare = ask(r#"{"collection": "a", "limit": 0}"#).unwrap();
        assert!(matches!(
            bare.what,
            Asked::Find {
                skip: 0,
                limit: None,
                ..
            }
        ));
    }

    #[test]
    fn a_pipeline_that_reads_goes_through() {
        let asked = ask(r#"{"collection": "orders", "pipeline": [
                {"$match": {"a": 1}},
                {"$lookup": {"from": "b", "as": "b", "pipeline": [{"$match": {}}]}},
                {"$facet": {"x": [{"$count": "n"}]}},
                {"$unionWith": "c"}, {"$sample": {"size": 3}}]}"#);
        assert!(matches!(asked.unwrap().what, Asked::Pipeline(stages) if stages.len() == 5));
    }

    /// They tell of the collection itself, and only before anything else.
    #[test]
    fn the_figures_of_a_collection_are_read_first() {
        for first in [
            r#"{"$collStats": {"storageStats": {}}}"#,
            r#"{"$indexStats": {}}"#,
        ] {
            let with = |stages: &str| format!(r#"{{"collection": "a", "pipeline": [{stages}]}}"#);
            ask(&with(first)).unwrap();
            ask(&with(&format!(r#"{first}, {{"$limit": 1}}"#))).unwrap();
            let name = &first[2..first.find("\":").unwrap()];
            for text in [
                format!(r#"{{"$limit": 1}}, {first}"#),
                format!(r#"{{"$facet": {{"a": [{first}]}}}}"#),
            ] {
                assert_eq!(why(&with(&text)), Refusal::Stage(name.into()));
            }
            let writes = with(&format!(r#"{first}, {{"$out": "b"}}"#));
            assert_eq!(why(&writes), Refusal::Operator("$out".into()));
        }
    }

    #[test]
    fn what_writes_or_runs_code_is_refused_at_any_depth() {
        for (inside, name) in [
            (r#"[{"$out": "x"}]"#, "$out"),
            (r#"[{"$merge": {"into": "x"}}]"#, "$merge"),
            (
                r#"[{"$lookup": {"from": "b", "as": "b", "pipeline": [{"$out": "x"}]}}]"#,
                "$out",
            ),
            (r#"[{"$facet": {"a": [{"$merge": "x"}]}}]"#, "$merge"),
            (r#"[{"$match": {"$where": "sleep(1)"}}]"#, "$where"),
            (
                r#"[{"$project": {"a": {"$function": {"body": "f", "args": [], "lang": "js"}}}}]"#,
                "$function",
            ),
            (
                r#"[{"$group": {"_id": 1, "a": {"$accumulator": {}}}}]"#,
                "$accumulator",
            ),
            (r#"[{"$match": {"a": {"$in": [{"$code": "x"}]}}}]"#, "$code"),
        ] {
            let text = format!(r#"{{"collection": "a", "pipeline": {inside}}}"#);
            assert_eq!(why(&text), Refusal::Operator(name.into()), "{text}");
        }
        assert_eq!(
            why(r#"{"collection": "a", "filter": {"$or": [{"$where": "1"}]}}"#),
            Refusal::Operator("$where".into())
        );
        // One that isn't in the list, at the first level and inside.
        for text in [
            r#"{"collection": "a", "pipeline": [{"$whatever": 1}]}"#,
            r#"{"collection": "a", "pipeline": [{"$unionWith": {"coll": "b", "pipeline": [{"$whatever": 1}]}}]}"#,
            r#"{"collection": "a", "pipeline": [{"$facet": {"x": [{"$facet": {"y": [{"$whatever": 1}]}}]}}]}"#,
        ] {
            assert_eq!(why(text), Refusal::Stage("$whatever".into()), "{text}");
        }
    }

    /// What is written so in `mongosh`: it says how it goes here.
    #[test]
    fn what_isnt_json_says_what_to_write() {
        for (text, so) in [
            (r#"{§collection: "a"}"#, r#""collection":"#),
            (r#"{"collection": §'it is'}"#, r#""it is""#),
            (r#"{§'collection': "a"}"#, r#""collection""#),
            (r#"{"filter": {§$gt : 1}}"#, r#""$gt":"#),
            (r#"{"filter": {§a.ñ: 1}}"#, r#""a.ñ":"#),
            (
                r#"{"filter": {"a": §/^an"a/i}}"#,
                r#"{"$regex": "^an\"a", "$options": "i"}"#,
            ),
            (r#"{"filter": {"a": §/ana/}}"#, r#"{"$regex": "ana"}"#),
            (
                r#"{"at": §ISODate("2026-01-01")}"#,
                r#"{"$date": "2026-01-01T00:00:00Z"}"#,
            ),
            (
                r#"{"at": §new Date('2026-01-01T10:00:00Z')}"#,
                r#"{"$date": "2026-01-01T10:00:00Z"}"#,
            ),
            (
                r#"{"at": §ISODate()}"#,
                r#"{"$date": "2026-01-31T00:00:00Z"}"#,
            ),
            (
                r#"[1, §ObjectId("65b2f0c0a1b2c3d4e5f60718")]"#,
                r#"{"$oid": "65b2f0c0a1b2c3d4e5f60718"}"#,
            ),
            (r#"[§NumberLong(5)]"#, r#"{"$numberLong": "5"}"#),
            (r#"[§NumberDecimal("1.5")]"#, r#"{"$numberDecimal": "1.5"}"#),
        ] {
            let at = text.find('§').unwrap();
            let refused = ask(&text.replace('§', "")).unwrap_err();
            assert_eq!(refused.why, Refusal::Json(so.into()), "{text}");
            assert_eq!(refused.at, Some(at), "{text}");
            let whole = match so.strip_suffix(':') {
                Some(key) => format!("{{{key}: 1}}"),
                None => so.to_string(),
            };
            serde_json::from_str::<serde_json::Value>(&whole).unwrap();
            let so = so.to_string();
            assert_eq!(
                DbProblem::from(refused),
                DbProblem::Json { so, at: Some(at) }
            );
        }
        // What it can't tell is said as before.
        for text in [
            "{\"a\": what(1)}",
            "{\"a\": 1,}",
            "{\"a\": 'b",
            "{\"a\": /b",
            "{\"a\" 1}",
            "nul",
        ] {
            assert!(matches!(why(text), Refusal::Form(_)), "{text}");
        }
    }

    #[test]
    fn what_isnt_the_form_is_said() {
        for text in [
            "[]",
            "{}",
            r#"{"collection": ""}"#,
            r#"{"collection": "a", "drop": true}"#,
            r#"{"collection": "a", "filter": []}"#,
            r#"{"collection": "a", "limit": -1}"#,
            r#"{"collection": "a", "pipeline": {}}"#,
            r#"{"collection": "a", "pipeline": [{"$match": {}, "$out": "x"}]}"#,
            r#"{"collection": "a", "pipeline": [], "filter": {}}"#,
            r#"{"collection": "a", "pipeline": [{"$facet": []}]}"#,
            r#"{"collection": "a", "pipeline": [{"$lookup": {"pipeline": 1}}]}"#,
        ] {
            assert!(
                matches!(why(text), Refusal::Form(_) | Refusal::Operator(_)),
                "{text}"
            );
        }
        assert_eq!(why(" \n"), Refusal::Empty);
        let refused = ask("{\"collection\": \"ñ\",\n  oops}").unwrap_err();
        assert_eq!(refused.at, Some(23));
        assert!(matches!(&refused.why, Refusal::Form(said) if !said.contains("line")));
    }
}
