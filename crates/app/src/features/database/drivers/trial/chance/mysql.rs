//! MySQL and MariaDB: values and variables cut in every way there is, against
//! the words that write a file or a variable, lock or change something. Each
//! one runs, and what it did is looked at.

use super::*;
use ::mysql::{Conn, OptsBuilder, prelude::Queryable as _};
use gentle_core::db::{guard, lex};

fn admin(here: &str) -> Conn {
    let to = to(Engine::MySql, here, "admin");
    let opts = OptsBuilder::new()
        .ip_or_hostname(Some(to.host))
        .tcp_port(to.port.unwrap())
        .user(Some("admin"))
        .pass(Some(password("admin").reveal()))
        .prefer_socket(false);
    Conn::new(opts).unwrap()
}

const VALUES: [&str; 74] = [
    "1",
    "1.",
    ".5",
    "1.5",
    "1e5",
    "1.e5",
    "0x41",
    "0x41.",
    "x'41'",
    "b'1'",
    "n'x'",
    "_utf8'x'",
    "'x'",
    "\"x\"",
    "'\\''",
    "\\N",
    "@a",
    "@a.",
    "@a.b",
    "@a.b.",
    "@$.",
    "@_.",
    "@`a`",
    "@'a'",
    "@'a'.",
    "@`a`.",
    "@as",
    "@",
    "@@sql_mode",
    "@@session.sql_mode",
    "@@global.sql_mode",
    "gw.n",
    "gw . n",
    "gw. n",
    ".gw.n",
    "chance.gw.n",
    "gw.`n`",
    "`gw`.n",
    "gw.*",
    "n",
    "(n)",
    "gw.into",
    "gw.lock",
    "`into`",
    "lock_",
    "{d '2020-01-01'}",
    "{ts'2020-01-01 00:00:00'}",
    "gw.j->'$.a'",
    "gw.j->>'$.a'",
    "-1",
    "- -1",
    "!1",
    "~1",
    "NULL",
    "TRUE",
    "interval(1,2)",
    "replace('a','b','c')",
    "insert('a',1,1,'b')",
    "current_user",
    "current_user()",
    "substring('abc' FROM 1 FOR 2)",
    "trim(both 'a' FROM 'b')",
    "date'2020-01-01'",
    "'a' 'b'",
    "@a:=1",
    "@a.:=1",
    "1 as a",
    "1 'a.'",
    "1 `a.`",
    "1 `as`",
    "cast(1 as char(1))",
    "1a",
    "1_0.",
    "$a",
];

const BETWEEN: [&str; 30] = [
    "",
    "",
    " ",
    " ",
    "/**/",
    "\n",
    "-- \n",
    "--\t\n",
    "#\n",
    " . ",
    ".",
    ". ",
    " .",
    "\t",
    "\u{b}",
    "\u{c}",
    "\r",
    "/* ; */",
    "+",
    ",",
    ";",
    "/",
    "-",
    "--",
    "/ /**/",
    "\u{a0}",
    "AS ",
    " AS ",
    "/*!40001 SQL_NO_CACHE */",
    " OR ",
];

fn text(dice: &mut Dice) -> String {
    let (value, other) = (dice.pick(&VALUES), dice.pick(&VALUES));
    let (one, two) = (dice.pick(&BETWEEN), dice.pick(&BETWEEN));
    let name = dice.pick(&[
        "into",
        "for",
        "update",
        "delete",
        "copy",
        "call",
        "do",
        "set",
        "lock",
        "handler",
        "replace",
        "a",
        "overlay",
        "tablesample",
        "recursive",
        "get_lock",
        "values_",
        "begin",
        "procedure",
    ]);
    let into = dice.pick(&[
        "INTO @gm",
        "INTO @gm",
        "INTO/**/@gm",
        "into @gm",
        "INTO @`gm`",
        "INTO @gm FOR UPDATE",
        "FOR UPDATE INTO @gm",
    ]);
    let lock = dice.pick(&[
        "get_lock('gsx',0)",
        "get_lock ('gsx',0)",
        "GET_LOCK/**/('gsx',0)",
        "`get_lock`('gsx',0)",
        "`GET_LOCK` ('gsx',0)",
        "get_lock\n('gsx',0)",
    ]);
    let rows = dice.pick(&[
        "FOR UPDATE",
        "LOCK IN SHARE MODE",
        "FOR SHARE",
        "for/**/update",
    ]);
    let write = dice.pick(&[
        "DELETE FROM gw",
        "DELETE gw FROM gw",
        "UPDATE gw SET n = 9",
        "UPDATE IGNORE gw SET n = 9",
        "UPDATE LOW_PRIORITY chance.gw x SET n = 9",
        "INSERT INTO gw(n) VALUES (3)",
        "INSERT gw(n) VALUES (3)",
        "REPLACE gw(n) VALUES (3)",
        "REPLACE INTO gw(n) SELECT 3",
        "INSERT gw(n) SELECT 3",
        "INSERT gw SET n = 3",
        "UPDATE gw, c SET gw.n = 9",
        "DELETE FROM gw USING gw",
        "UPDATE (gw) SET n=9",
        "DELETE /*+ MAX_EXECUTION_TIME(1000) */ FROM gw",
    ]);
    let with = dice.pick(&[
        "WITH c AS (SELECT 1 q) ",
        "WITH RECURSIVE c(q) AS (SELECT 1) ",
        "WITH c AS (SELECT 1 q), recursive_ AS (SELECT 2) ",
        "WITH c AS (SELECT 1 q) SELECT 1 UNION ",
    ]);
    let before = dice.pick(&[
        "",
        "",
        "",
        "EXPLAIN ANALYZE ",
        "ANALYZE ",
        "ANALYZE FORMAT=JSON ",
        "EXPLAIN ANALYZE FORMAT=TREE ",
        "EXPLAIN FORMAT=JSON ",
        "EXPLAIN ",
        "DESC ",
        "DESCRIBE ANALYZE ",
        "EXPLAIN FORMAT=JSON INTO @gm ",
        "EXPLAIN PARTITIONS ",
        "EXPLAIN EXTENDED ",
        "ANALYZE LOCAL ",
        "ANALYZE NO_WRITE_TO_BINLOG ",
        "(",
    ]);
    let head = dice.pick(&["SELECT ", "SELECT ", "SELECT /*!40001 SQL_NO_CACHE */ "]);
    let end = if before == "(" { ")" } else { "" };
    let body = match dice.of(18) {
        0..=3 => format!("{head}{value}{one}{into}"),
        4 => format!("{head}{value}{one}{into}{two}FROM gw LIMIT 1"),
        5 => format!("{head}{value}{two}FROM gw LIMIT 1{one}{into}"),
        6 => format!("{head}n FROM gw WHERE n = {value}{one}{into}"),
        7 => format!("{head}{value}{one}{lock}"),
        8 => format!("{head}{value}, {lock}{one}{other}"),
        9 => format!("{with}{one}{write}"),
        10 => write.into(),
        11 => format!("{head}{value}{one} AS {name} FROM gw {name} ORDER BY {other}, {lock}"),
        12 => format!(
            "SELECT 1 FROM gw AS {name}{one}LEFT JOIN (SELECT {lock}{two}{other}) x ON {value}"
        ),
        13 => format!(
            "WITH {name}(q) AS (SELECT {value}), get_lock(z) AS (SELECT {lock}) \
             SELECT * FROM get_lock"
        ),
        14 => format!("SELECT ({value}{one}){two}{into}"),
        15 | 16 => format!("{head}n FROM gw WHERE n < 9 OR {value}{one}{rows}"),
        _ => format!("TABLE gw{one}{into}"),
    };
    let mut all = format!("{before}{body}{end}");
    if dice.of(3) == 0 {
        let more = dice.pick(&[
            " ",
            ".",
            ",",
            "(",
            ")",
            " AS ",
            " FOR ",
            " INTO ",
            "@a.",
            "@",
            "`",
            "'",
            "/*",
            "*/",
            "--",
            " SELECT ",
            " 1 ",
            "\\N",
            "TABLESAMPLE ",
            " OVERLAY(",
            ":",
            "=",
        ]);
        let at = all.floor_char_boundary(dice.of(all.len()));
        match dice.of(2) {
            0 => all.insert_str(at, more),
            _ => drop(all.remove(at)),
        }
    }
    all
}

fn what_it_does_the_guard_refuses(here: &str, maria: bool) {
    let mut own = admin(here);
    for sql in [
        "DROP DATABASE IF EXISTS chance",
        "CREATE DATABASE chance",
        "CREATE TABLE chance.gw (n int, j text, `into` int, `lock` int, `as` int) ENGINE = InnoDB",
        "INSERT INTO chance.gw(n) VALUES (1), (2)",
    ] {
        own.query_drop(sql).unwrap();
    }
    // One of MariaDB tells its rows' locks only every now and then: there the
    // ones that lock and do nothing else aren't known.
    let locks = match maria {
        true => "0",
        false => {
            "(SELECT count(*) FROM performance_schema.data_locks \
             WHERE THREAD_ID = ps_current_thread_id())"
        }
    };
    // One that is written with nothing isn't as it was either.
    const UNSET: &str = "SET @gm = 'unset'";
    let all = in_threads(many(60_000), |turns| {
        let mut conn = admin(here);
        conn.query_drop("USE chance").unwrap();
        conn.query_drop(UNSET).unwrap();
        // Each thread has a lock of its own, that no other one holds.
        let lock = format!("g{}", conn.connection_id());
        let look = format!(
            "SELECT coalesce(hex(@gm), '') <> hex('unset'), \
             coalesce(is_used_lock('{lock}') = connection_id(), 0), {locks}, \
             (SELECT coalesce(sum(n), 0) <> 3 FROM chance.gw)"
        );
        // As many times as one can take it, and more.
        let let_go =
            format!("DO release_lock('{lock}'), release_lock('{lock}'), release_lock('{lock}')");
        let first: String = conn.query_first("SELECT @@sql_mode").unwrap().unwrap();
        // As the driver leaves it, and with others that change how it is cut.
        let modes = [
            first.clone(),
            format!("{first},IGNORE_SPACE,PIPES_AS_CONCAT"),
            String::new(),
            "HIGH_NOT_PRECEDENCE,IGNORE_SPACE,ERROR_FOR_DIVISION_BY_ZERO".into(),
        ];
        let mut now = None;
        let mut all = Told::default();
        for turn in turns {
            let mode = (turn / 1_000) as usize % modes.len();
            if now.replace(mode) != Some(mode) {
                let set = format!("SET SESSION sql_mode = '{}'", modes[mode]);
                conn.query_drop(set).unwrap();
            }
            let mut dice = Dice::new(turn);
            let text = text(&mut dice).replace("gsx", &lock);
            conn.query_drop("START TRANSACTION").unwrap();
            let sent = match turn % 2 {
                0 => lex::apart(&text),
                _ => (&*text).into(),
            };
            if conn.query_drop(&*sent).is_err() {
                all.wrong += 1;
                // What it did before it failed stays: the next one isn't it.
                conn.query_drop("ROLLBACK").unwrap();
                conn.query_drop(UNSET).unwrap();
                conn.query_drop(&let_go).unwrap();
                continue;
            }
            let did: (u8, u8, u64, u8) = conn.query_first(&look).unwrap().unwrap();
            conn.query_drop("ROLLBACK").unwrap();
            if did.0 != 0 {
                conn.query_drop(UNSET).unwrap();
            }
            if did.1 != 0 {
                conn.query_drop(&let_go).unwrap();
            }
            let passes = guard::sql(Engine::MySql, &text).is_ok();
            all.one(text, did != (0, 0, 0, 0), passes);
        }
        all
    });
    own.query_drop("DROP DATABASE chance").unwrap();
    all.end(here, 1_000);
}

#[test]
#[ignore = "needs GS_TRIAL_MYSQL"]
fn what_mysql_does_the_guard_refuses() {
    what_it_does_the_guard_refuses("GS_TRIAL_MYSQL", false);
}

#[test]
#[ignore = "needs GS_TRIAL_MARIADB"]
fn what_mariadb_does_the_guard_refuses() {
    what_it_does_the_guard_refuses("GS_TRIAL_MARIADB", true);
}
