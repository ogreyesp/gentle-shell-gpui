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
fn an_explain_that_runs_is_refused() {
    for (engine, text) in [
        (Postgres, "EXPLAIN ANALYZE SELECT 1"),
        (Postgres, "EXPLAIN VERBOSE ANALYSE DELETE FROM t"),
        (Postgres, "EXPLAIN (ANALYZE) SELECT 1"),
        (
            Postgres,
            "EXPLAIN (COSTS off, \"analyze\" true) DELETE FROM t",
        ),
        (MySql, "EXPLAIN ANALYZE SELECT 1"),
        (MySql, "DESCRIBE ANALYZE SELECT 1"),
    ] {
        assert_eq!(why(engine, text), Refusal::Analyze, "{text}");
    }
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
    let volatile: HashSet<String> = [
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
    .map(String::from)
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
        "SELECT", "(", ")", ";", "'", "\"", "$$", "$a$", "/*", "*/", "--", "\n", "ñ", "\\", "E'",
        "EXPLAIN", "PRAGMA", ".", "1", "U&", "`", "[", "]", "#", "FORMAT", "=", "FOR", "",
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
            "db.a.drop()",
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
