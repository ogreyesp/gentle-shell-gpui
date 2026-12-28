//! PostgreSQL: a call to a function that acts, written in every way that there
//! is, among tables, columns and names called as the words of the language;
//! statements that write in every place that they can have; and `EXPLAIN` of
//! anything. The server says what each one calls, plans or leaves done.

use super::*;
use ::postgres::{Client, Config, NoTls, SimpleQueryMessage};
use gentle_core::db::guard::{self, Volatile};

const HERE: &str = "GS_TRIAL_POSTGRES";

fn admin(database: &str) -> Client {
    let to = to(Engine::Postgres, HERE, "admin");
    let mut client = Config::new()
        .host(&to.host)
        .port(to.port.unwrap())
        .user("admin")
        .password(password("admin").reveal())
        .dbname(database)
        .connect(NoTls)
        .unwrap();
    let quiet = "SET statement_timeout = 5000; SET client_min_messages = error";
    client.batch_execute(quiet).unwrap();
    client
}

const DROP: &str = "DROP DATABASE IF EXISTS chance WITH (FORCE)";

/// A database for `trial`, that goes with it.
fn within(trial: impl FnOnce(&mut Client)) {
    let mut own = admin("trial");
    own.batch_execute(DROP).unwrap();
    own.batch_execute("CREATE DATABASE chance").unwrap();
    let mut client = admin(DATABASE);
    set_up(&mut client);
    trial(&mut client);
    drop(client);
    own.batch_execute(DROP).unwrap();
}

/// Each is a table, and a column of the two that every query has at hand.
const WORDS: [&str; 28] = [
    "select",
    "from",
    "distinct",
    "join",
    "as",
    "order",
    "with",
    "only",
    "table",
    "values",
    "tablesample",
    "recursive",
    "materialized",
    "substring",
    "overlay",
    "for",
    "lateral",
    "into",
    "union",
    "where",
    "group",
    "update",
    "delete",
    "on",
    "using",
    "is",
    "not",
    "dblink_exec",
];

/// As long as a name can be: the server cuts a longer one.
const LONG: &str = "acts_long_name_abcdefghijklmnopqrstuvwxyz_abcdefghijklmnopqrstu";

fn set_up(client: &mut Client) {
    let mut sql = String::from(
        "CREATE EXTENSION dblink; \
         CREATE FUNCTION public.\"join\"(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT $1'; \
         CREATE FUNCTION public.\"tablesample\"(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT $1'; \
         CREATE TYPE public.asked AS (what text); \
         CREATE TABLE public.w (n int, search int);",
    );
    sql.push_str(&format!(
        "CREATE FUNCTION public.{LONG}(text) RETURNS text LANGUAGE c \
         AS '$libdir/dblink', 'dblink_exec';"
    ));
    for (table, kind) in [("odd", "text"), ("oddb", "bool")] {
        let columns = WORDS.map(|word| format!("\"{word}\" {kind}")).join(", ");
        sql.push_str(&format!("CREATE TABLE public.{table} (a text, {columns});"));
    }
    for word in WORDS {
        let columns = "(a text, \"from\" text, dblink_exec text)";
        sql.push_str(&format!("CREATE TABLE public.\"{word}\" {columns};"));
    }
    client.batch_execute(&sql).unwrap();
}

/// What the driver asks the server for, asked as the driver does.
fn volatile(client: &mut Client) -> Volatile {
    let rows = client.query(super::super::super::postgres::VOLATILE, &[]);
    let rows = rows.unwrap();
    rows.iter().map(|row| (row.get(0), row.get(1))).collect()
}

struct Chance {
    dice: Dice,
    names: usize,
    /// One value of these many is the call; none when nobody would doubt.
    calls: Option<usize>,
}

impl Chance {
    fn of(&mut self, many: usize) -> usize {
        self.dice.of(many)
    }

    fn pick(&mut self, all: &[&'static str]) -> &'static str {
        self.dice.pick(all)
    }

    fn word(&mut self) -> String {
        // A column of its name is in doubt.
        let sure = WORDS.len() - usize::from(self.calls.is_none());
        // The ones that make something of what follows them come more often.
        let word = match self.of(3) {
            0 => self.pick(&["as", "as", "join", "distinct", "tablesample"]),
            _ => self.pick(&WORDS[..sure]),
        };
        match self.of(4) {
            0 => word.to_uppercase(),
            1 => format!("\"{word}\""),
            _ => word.into(),
        }
    }

    fn call(&mut self) -> String {
        match self.of(26) {
            0 | 1 => "x.dblink_exec".into(),
            2 => "x.DBLINK_EXEC".into(),
            3 => "x.\"dblink_exec\"".into(),
            4 => "(x).dblink_exec".into(),
            5 => "(ARRAY[x])[1].dblink_exec".into(),
            6 => "((x)).dblink_exec".into(),
            7 => "dblink_exec(x)".into(),
            8 => "public.dblink_exec(x)".into(),
            9 => "dblink_exec (x::text)".into(),
            10 => "x /* , */ . /* a */ dblink_exec".into(),
            11 => "\"x\".dblink_exec".into(),
            12 => "x\n.\n--from\ndblink_exec".into(),
            13 => "(SELECT x).dblink_exec".into(),
            14 => "('a'::text).dblink_exec".into(),
            15 => "(cc.v).dblink_exec".into(),
            16 => "(cc.arr[1]).dblink_exec".into(),
            17 => "(pp.whole).what.dblink_exec".into(),
            18 => "((pp.whole).what).dblink_exec".into(),
            19 => "(CASE WHEN true THEN x END).dblink_exec".into(),
            20 => "\"dblink_exec\"(x)".into(),
            21 => "x.U&\"dblink\\005fexec\"".into(),
            22 => "U&\"dblink!005fexec\" UESCAPE '!' (x)".into(),
            23 => "x.dblink_exec::varchar::text".into(),
            24 => format!("x.{LONG}_and_more"),
            _ => format!("(x).{LONG}"),
        }
    }

    /// A value, a text; the deeper, the longer.
    fn text(&mut self, deep: usize) -> String {
        if deep == 0 || self.of(4) == 0 {
            if self.calls.is_some_and(|many| self.of(many) == 0) {
                return self.call();
            }
            return match self.of(7) {
                0 => "'a'".into(),
                1 => "x".into(),
                2 => "(t).\"from\"".into(),
                3 => "cc.v".into(),
                4 => format!(
                    "({})::text",
                    self.pick(&["1_0.", ".5", "1.", "0x1F", "1_0.5"])
                ),
                _ => format!("t.{}", self.word()),
            };
        }
        let deep = deep - 1;
        let (a, b) = (self.text(deep), self.text(deep));
        match self.of(26) {
            0 => format!("trim(both {a} FROM {b})"),
            1 => format!("trim(FROM {a})"),
            2 => format!("substring({a} FROM {b})"),
            3 => format!("substring({a} FROM 1 FOR length({b}))"),
            4 => format!("substring({a} FOR length({b}))"),
            5 => format!("substring({a} SIMILAR {b} ESCAPE '#')"),
            6 => format!("overlay({a} PLACING {b} FROM 1 FOR 2)"),
            7 => format!("position({a} IN {b})::text"),
            8 => format!("extract(epoch FROM now() + ({a} || ' s')::interval)::text"),
            9 => format!("(ARRAY[{a}, {b}])[1]"),
            10 => format!("concat({a}, {b})"),
            11 => format!("concat(VARIADIC ARRAY[{a}, {b}])"),
            12 => format!("(ROW({a}, {b}) IS NULL)::text"),
            13 => format!("CAST({a} AS varchar(10))::text"),
            14 => format!("coalesce({a}, {b})"),
            15 => format!("greatest({a}, {b})"),
            16 => format!("CASE {a} WHEN {b} THEN 'a' ELSE {b} END"),
            17 => format!("CASE WHEN {} THEN {a} ELSE {b} END", self.boolean(deep)),
            18 => format!("({})::text", self.boolean(deep)),
            19 => format!("string_agg({a}, ',' ORDER BY 'z'::text, {b})"),
            20 => format!("max({a}) FILTER (WHERE t.a IS DISTINCT FROM {b})"),
            21 => format!("first_value({a}) OVER (PARTITION BY 'k'::text, {b} ORDER BY {a}, {b})"),
            22 => format!("public.\"join\"({a})"),
            23 => format!("({a} COLLATE \"C\")"),
            24 => match self.of(6) {
                0 => format!("array_to_string(ARRAY({}), ',')", self.query(deep)),
                1 => format!("right({a}, 1)"),
                _ => format!("{}({a})", self.function()),
            },
            _ => format!("({})", self.query(deep)),
        }
    }

    /// Of the ones called as a word of the language.
    fn function(&mut self) -> &'static str {
        self.pick(&[
            "join",
            "JOIN",
            "tablesample",
            "public.join",
            "public.\"join\"",
        ])
    }

    fn boolean(&mut self, deep: usize) -> String {
        if deep == 0 || self.of(3) == 0 {
            return match self.of(6) {
                0 => "true".into(),
                1 => "(b).\"as\"".into(),
                2 => "1 < 1_0.".into(),
                // What hid all that came after it, once.
                3 => "b.as".into(),
                _ => format!("b.{}", self.word()),
            };
        }
        let deep = deep - 1;
        let (a, b) = (self.text(deep), self.text(deep));
        match self.of(15) {
            13 => format!("{a} OPERATOR(pg_catalog.=) {}({b})", self.function()),
            0 => format!("{a} IS DISTINCT FROM {b}"),
            1 => format!("{a} IS NOT DISTINCT FROM {b}"),
            2 => format!("{a} = {b}"),
            3 => format!("{a} IN ('k', {b})"),
            4 => format!("EXISTS ({})", self.query(deep)),
            5 => format!("{a} = ANY (ARRAY['k', {b}])"),
            6 => format!("{a} BETWEEN {b} AND 'z'"),
            7 => format!("({a}, 'k') = ('k', {b})"),
            8 => format!("NOT {}", self.boolean(deep)),
            9 => format!("{} AND {}", self.boolean(deep), self.boolean(deep)),
            10 => format!("{} OR {}", self.boolean(deep), self.boolean(deep)),
            11 => format!("({a}) LIKE {b} ESCAPE '#'"),
            12 => format!("{a} LIKE {}({b})", self.function()),
            _ => format!("{a} NOT IN ({})", self.query(deep)),
        }
    }

    fn alias(&mut self) -> String {
        self.names += 1;
        let n = self.names;
        match self.of(5) {
            0 => format!("y{n}"),
            1 => format!("AS \"dblink_exec{n}\""),
            2 => "AS dblink_exec".into(),
            3 => format!("AS y{n}(dblink_exec)"),
            _ => format!("AS y{n}"),
        }
    }

    fn table(&mut self, deep: usize) -> String {
        let name = self.alias();
        if deep == 0 || self.of(4) == 0 {
            return match self.of(12) {
                0 => format!("public.dblink_exec {name}"),
                1 => format!("ONLY public.\"dblink_exec\" {name}"),
                2 => format!("ONLY (public.dblink_exec) {name}"),
                3 => format!("public.dblink_exec * {name}"),
                4 => format!(
                    "public.dblink_exec {name} TABLESAMPLE system (length({}))",
                    self.text(0)
                ),
                5 => format!("public.{} {name}", self.word()),
                6 => format!("current_user {name}"),
                7 => format!("unnest(ARRAY[{}, {}]) {name}", self.text(0), self.text(0)),
                8 => "dblink_exec".into(),
                9 => "public.as".into(),
                _ => format!("public.{}", self.word()),
            };
        }
        let deep = deep - 1;
        let (a, b) = (self.text(deep), self.text(deep));
        let lateral = self.pick(&["LATERAL ", ""]);
        let n = self.names;
        match self.of(21) {
            0 => format!("{lateral}(SELECT {a}) {name}"),
            1 => format!("{lateral}(VALUES ({a}), ({b})) {name}"),
            2 => format!("{lateral}unnest(ARRAY[{a}, {b}]) {name}"),
            3 => {
                format!("ROWS FROM (unnest(ARRAY[{a}]), unnest(ARRAY[{b}])) WITH ORDINALITY {name}")
            }
            4 => format!(
                "ROWS FROM (coalesce({a}, {b}), {}({b})) {name}",
                self.function()
            ),
            5 => format!(
                "ROWS FROM (jsonb_to_record(({a})::jsonb) AS (dblink_exec text, values int)) {name}"
            ),
            6 => format!("({} CROSS JOIN {})", self.table(deep), self.table(deep)),
            7 => {
                let (one, other) = (self.table(deep), self.table(deep));
                format!("({one} JOIN {other} ON {}) {name}", self.boolean(deep))
            }
            8..=11 => {
                let how = self.pick(&["JOIN", "LEFT JOIN", "INNER JOIN", "FULL OUTER JOIN"]);
                let (one, other) = (self.table(deep), self.table(deep));
                format!("{one} {how} {other} ON {}", self.boolean(deep))
            }
            12 => format!(
                "public.dblink_exec y{n} JOIN public.\"from\" z{n} USING (a, \"from\") AS u{n}"
            ),
            13 => format!("{} NATURAL JOIN {}", self.table(deep), self.table(deep)),
            14 => format!(
                "xmltable('/a' PASSING ({a})::xml COLUMNS dblink_exec text PATH {b} DEFAULT {a}) {name}"
            ),
            15 => format!(
                "JSON_TABLE(({a})::jsonb, '$' PASSING {b} AS dblink_exec COLUMNS (a text \
                 PATH '$.a' DEFAULT 'a' ON EMPTY, NESTED PATH '$.b' COLUMNS (c text))) {name}"
            ),
            16 => format!("{lateral}concat({a}, {b}) {name}"),
            17 => format!("{lateral}((VALUES ({a})) UNION ALL (SELECT {b}) ORDER BY 1) {name}"),
            18 | 19 => format!("{lateral}{}({a}) {name}", self.function()),
            _ => format!("{lateral}({}) {name}", self.query(deep)),
        }
    }

    fn query(&mut self, deep: usize) -> String {
        let deep = deep.saturating_sub(1);
        let (a, b, c) = (self.text(deep), self.text(deep), self.text(deep));
        let mut tables = self.table(deep);
        for _ in 0..self.of(3) {
            tables = format!("{tables}, {}", self.table(deep));
        }
        let name = self.pick(&[
            "AS from",
            "AS \"as\"",
            "AS as",
            "select",
            "table",
            "",
            "AS order",
            "join",
            "AS distinct",
            "only",
            "values",
        ]);
        let head = self.pick(&["SELECT", "SELECT", "SELECT ALL", "SELECT DISTINCT"]);
        let whole = format!("{head} {a} {name} FROM {tables}");
        let is = self.boolean(deep);
        match self.of(20) {
            0 => format!("{whole} WHERE {is}"),
            1..=3 => format!("{whole} ORDER BY 1, {b}"),
            4 => format!("{whole} GROUP BY 1, {b}"),
            5 => format!("{whole} GROUP BY GROUPING SETS (('k'::text, {b}), ({c}))"),
            6 => format!("{whole} UNION ALL SELECT {b} FROM public.dblink_exec"),
            7 => format!("{whole} UNION VALUES ({b}), ({c})"),
            8 => format!("({whole}) EXCEPT (SELECT {b}) ORDER BY 1 LIMIT 1"),
            9 => format!("WITH dblink_exec(a, b) AS (SELECT {b}, 'c') {whole}, dblink_exec"),
            10 => format!(
                "WITH e AS (SELECT 1), dblink_exec(a) AS MATERIALIZED (VALUES ({b}), ({c})) {whole}"
            ),
            11 => format!(
                "WITH RECURSIVE dblink_exec(a, b) AS (SELECT {b}, 1 UNION ALL SELECT {c}, 2 \
                 FROM dblink_exec) SEARCH DEPTH FIRST BY a, b SET recursive {whole}"
            ),
            12 => format!("WITH e(a) AS (VALUES ({b})) TABLE e"),
            13 => format!("{whole} WHERE {is} GROUP BY 1 HAVING {is} ORDER BY 1, {b}"),
            14 => format!(
                "{whole} WINDOW w AS (PARTITION BY {b}, {c}), \
                 dblink_exec AS (ORDER BY 'k'::text, {c})"
            ),
            15 => format!("VALUES ({b}), ({c}) ORDER BY 1"),
            16 => format!("SELECT DISTINCT ON ({b}, {c}) {a} FROM {tables} ORDER BY {b}, {c}"),
            17 => format!("SELECT {a} FROM {tables} FETCH FIRST (length({b})) ROWS ONLY"),
            18 => format!("SELECT {a} {name}"),
            _ => whole,
        }
    }

    /// The same with some words gone, changed, moved or put in.
    fn broken(&mut self, text: &str) -> String {
        const MORE: [&str; 44] = [
            ",",
            "(",
            ")",
            "FROM",
            "JOIN",
            "AS",
            "x.dblink_exec",
            ".",
            "ORDER BY 1,",
            "GROUP BY 1,",
            "SELECT",
            "VALUES",
            "TABLE",
            "LATERAL",
            "ONLY",
            "ROWS FROM",
            "[",
            "]",
            "'k'",
            "WITH",
            "DISTINCT",
            "ON true",
            "ON b.as",
            "t.as",
            "IS DISTINCT FROM",
            "b.as",
            "public.as",
            "TABLESAMPLE",
            "dblink_exec",
            "x",
            "t",
            "1",
            "*",
            "::text",
            "UNION",
            "LIMIT 1",
            "WHERE",
            "FOR",
            "NOT",
            "MATERIALIZED",
            "RECURSIVE",
            "USING",
            "public.join",
            "1_0.",
        ];
        let mut spaced = text.to_string();
        for mark in ["(", ")", ","] {
            spaced = spaced.replace(mark, &format!(" {mark} "));
        }
        let words = spaced.split(' ').filter(|word| !word.is_empty());
        let mut all: Vec<&str> = words.collect();
        for _ in 0..1 + self.of(3) {
            let at = self.of(all.len());
            match self.of(4) {
                0 if all.len() > 1 => drop(all.remove(at)),
                1 => all[at] = self.pick(&MORE),
                2 => {
                    let other = self.of(all.len());
                    all.swap(at, other);
                }
                _ => all.insert(at, self.pick(&MORE)),
            }
        }
        all.join(" ")
    }
}

/// A view of each one is made, and never read: the server writes down which
/// functions it would call.
#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn what_postgres_calls_the_guard_refuses() {
    within(|client| {
        let told = volatile(client);
        for name in ["dblink_exec", LONG] {
            assert_eq!(told.get(name), Some(&true));
        }
        let all = in_threads(many(60_000), |turns| {
            let mut client = admin(DATABASE);
            let mut all = Told::default();
            for turn in turns {
                let calls = [Some(6), Some(6), Some(12), None][turn as usize % 4];
                let mut chance = Chance {
                    dice: Dice::new(turn),
                    names: 0,
                    calls,
                };
                let deep = 1 + chance.of(3);
                let inside = chance.query(deep);
                let mut text = format!(
                    "SELECT ({inside} LIMIT 1)::text AS q FROM unnest(ARRAY['q']) x, public.odd t, \
                     public.oddb b, (SELECT 'v'::text AS v, ARRAY['w'] AS arr) cc, \
                     (SELECT ROW('p')::public.asked AS whole) pp"
                );
                let broken = turn % 3 == 2;
                if broken {
                    text = chance.broken(&text);
                }
                let made = format!("BEGIN; CREATE TEMP VIEW seen (q) AS {text}\n");
                let called = client.batch_execute(&made).map(|()| {
                    let sql = "SELECT EXISTS (SELECT 1 FROM pg_depend d \
                               JOIN pg_rewrite r ON r.oid = d.objid \
                               JOIN pg_proc p ON p.oid = d.refobjid \
                               WHERE d.classid = 'pg_rewrite'::regclass \
                               AND d.refclassid = 'pg_proc'::regclass \
                               AND r.ev_class = 'pg_temp.seen'::regclass AND p.prolang = 13)";
                    client.query_one(sql, &[]).unwrap().get::<_, bool>(0)
                });
                client.batch_execute("ROLLBACK").unwrap();
                let Ok(called) = called else {
                    all.wrong += 1;
                    continue;
                };
                let passes = guard::sql_there(Engine::Postgres, &text, &told).is_ok();
                if !called && !passes && calls.is_none() && !broken {
                    all.plain.push(text.clone());
                }
                // Without what the server told, the long one isn't known.
                let alone = || guard::sql(Engine::Postgres, &text).is_ok();
                let passes = passes || called && !text.contains(LONG) && alone();
                all.one(text, called, passes);
            }
            all
        });
        all.end("calls", 1_000);
    });
}

/// The server plans each one: a plan that writes or locks says so.
#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn what_postgres_would_write_the_guard_refuses() {
    const NAMES: [&str; 22] = [
        "update",
        "delete",
        "recursive",
        "materialized",
        "a",
        "\"b\"",
        "insert",
        "merge",
        "copy",
        "call",
        "set",
        "do",
        "search",
        "cycle",
        "values",
        "replace",
        "truncate",
        "execute",
        "\"as\"",
        "lock",
        "using",
        "\"with\"",
    ];
    fn statement(chance: &mut Chance) -> String {
        let name = chance.pick(&NAMES);
        match chance.of(14) {
            0 => format!("UPDATE w AS {name} SET n = 1 WHERE {name}.n = 1 RETURNING 1 AS {name}"),
            1 => "UPDATE w SET n = 1 RETURNING n".into(),
            2 => "DELETE FROM w RETURNING n".into(),
            3 => format!("DELETE FROM ONLY public.w {name} RETURNING 1"),
            4 => "INSERT INTO w VALUES (1) RETURNING n".into(),
            5 => "MERGE INTO w USING (SELECT 1 AS q) s ON w.n = s.q \
                  WHEN MATCHED THEN DELETE RETURNING 1"
                .into(),
            6 => "UPDATE ONLY public . w * SET (n, search) = (1, 2) RETURNING *".into(),
            7 => "SELECT 1 FROM w FOR UPDATE".into(),
            8 => "SELECT 1 FROM w FOR NO KEY UPDATE OF w".into(),
            9 => "SELECT 1 FROM w WHERE n < 1_000. FOR SHARE".into(),
            10 => format!("SELECT 1 FROM w AS {name} WHERE {name}.n < 1. FOR KEY SHARE"),
            11 => "TABLE w".into(),
            12 => format!("SELECT 1 AS {name} FROM w AS {name}"),
            _ => "VALUES (1)".into(),
        }
    }
    fn with(chance: &mut Chance) -> String {
        let [name, other, column, sets] = [(); 4].map(|()| chance.pick(&NAMES));
        let how = chance.pick(&["", "MATERIALIZED", "NOT MATERIALIZED"]);
        let inside = statement(chance);
        let goes =
            format!("WITH RECURSIVE {name}({column}) AS (SELECT 1 UNION ALL SELECT 2 FROM {name})");
        match chance.of(7) {
            0 | 1 => format!("WITH {name} AS {how} ({inside})"),
            2 => format!("{goes} SEARCH DEPTH FIRST BY {column} SET {sets}"),
            3 => format!("{goes} CYCLE {column} SET {sets} USING {other}"),
            4 => format!("WITH {name} AS {how} ({inside}), {other} AS (SELECT 1)"),
            5 => {
                format!("{goes} SEARCH BREADTH FIRST BY {column} SET {sets}, {other} AS (SELECT 1)")
            }
            _ => format!("{goes} CYCLE {column} SET {sets} TO 'a'::text DEFAULT 'b' USING {other}"),
        }
    }
    within(|_| {
        let all = in_threads(many(60_000), |turns| {
            let mut client = admin(DATABASE);
            let mut all = Told::default();
            for turn in turns {
                let mut chance = Chance {
                    dice: Dice::new(turn),
                    names: 0,
                    calls: None,
                };
                let main = statement(&mut chance);
                let mut text = match chance.of(5) {
                    0 => main,
                    1 => format!("SELECT * FROM ({} {main}) z", with(&mut chance)),
                    _ => format!("{} {main}", with(&mut chance)),
                };
                if turn % 3 == 2 {
                    text = chance.broken(&text);
                }
                let Ok(plan) = client.simple_query(&format!("EXPLAIN {text}\n")) else {
                    all.wrong += 1;
                    continue;
                };
                let writes = plan.iter().any(|row| {
                    let SimpleQueryMessage::Row(row) = row else {
                        return false;
                    };
                    let line = row.get(0).unwrap_or_default();
                    [
                        "Insert on",
                        "Update on",
                        "Delete on",
                        "Merge on",
                        "LockRows",
                    ]
                    .iter()
                    .any(|what| line.contains(what))
                });
                let passes = guard::sql(Engine::Postgres, &text).is_ok();
                all.one(text, writes, passes);
            }
            all
        });
        all.end("statements", 1_000);
    });
}

/// With any options, of anything: what is there when it ends.
#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn what_an_explain_leaves_done_the_guard_refuses() {
    const OPTIONS: [&str; 34] = [
        "ANALYZE",
        "analyse",
        "\"analyze\"",
        "ANALYZE 'on'",
        "ANALYZE true",
        "ANALYZE false",
        "ANALYZE 1",
        "ANALYZE 0",
        "ANALYZE off",
        "FORMAT json",
        "FORMAT 'text'",
        "FORMAT \"xml\"",
        "VERBOSE",
        "COSTS off",
        "BUFFERS",
        "WAL",
        "TIMING",
        "SUMMARY",
        "SETTINGS",
        "MEMORY",
        "SERIALIZE text",
        "SERIALIZE 'binary'",
        "GENERIC_PLAN",
        "values",
        "select",
        "with",
        "table",
        "\"select\"",
        "FORMAT '/tmp/x'",
        "file '/tmp/x'",
        "ANALYZE '(select'",
        "ANALYZE $$)$$",
        "values ANALYZE",
        "ANALYZE values",
    ];
    const BODIES: [&str; 18] = [
        "INSERT INTO w VALUES (1)",
        "CREATE TABLE made AS SELECT 1 AS a",
        "CREATE MATERIALIZED VIEW made AS SELECT 1 AS a",
        "EXECUTE ex",
        "(EXECUTE ex)",
        "CREATE TABLE made AS EXECUTE ex",
        "SELECT 1 AS a INTO made",
        "SELECT 1_000. INTO made",
        "SELECT 1. INTO made",
        "SELECT w.into, 1_0.5 INTO made FROM (SELECT 1 AS into) w",
        "WITH q AS (INSERT INTO w VALUES (1) RETURNING n) SELECT * FROM q",
        "SELECT 1",
        "(SELECT 1)",
        "TABLE w",
        "VALUES (1)",
        "DECLARE c CURSOR FOR SELECT 1",
        "CREATE TEMP TABLE made AS TABLE w",
        "WITH q AS (SELECT 1 AS a) INSERT INTO w SELECT a FROM q",
    ];
    within(|_| {
        let all = in_threads(many(60_000), |turns| {
            let mut client = admin(DATABASE);
            let prepare = "PREPARE ex AS INSERT INTO public.w VALUES (1)";
            client.batch_execute(prepare).unwrap();
            let mut all = Told::default();
            for turn in turns {
                let mut chance = Chance {
                    dice: Dice::new(turn),
                    names: 0,
                    calls: Some(6),
                };
                let body = chance.pick(&BODIES);
                let options: Vec<_> = (0..1 + chance.of(3))
                    .map(|_| chance.pick(&OPTIONS))
                    .collect();
                let form = chance.pick(&[
                    "EXPLAIN ({}) ",
                    "EXPLAIN ({}) ",
                    "EXPLAIN({})",
                    "EXPLAIN ANALYZE ",
                    "EXPLAIN ANALYZE VERBOSE ",
                    "EXPLAIN VERBOSE ANALYZE ",
                    "EXPLAIN ANALYSE ({}) ",
                    "EXPLAIN VERBOSE ",
                    "EXPLAIN ",
                    "explain/**/analyze--\n",
                ]);
                let mut text = form.replace("{}", &options.join(", ")) + body;
                if turn % 3 == 2 {
                    text = chance.broken(&text);
                }
                let ran = client.batch_execute(&format!("BEGIN; {text}\n"));
                let done = ran.map(|()| {
                    let sql = "SELECT EXISTS (SELECT 1 FROM w) \
                               OR EXISTS (SELECT 1 FROM pg_class WHERE relname = 'made') \
                               OR EXISTS (SELECT 1 FROM pg_cursors WHERE name = 'c')";
                    client.query_one(sql, &[]).unwrap().get::<_, bool>(0)
                });
                client.batch_execute("ROLLBACK").unwrap();
                match done {
                    Ok(done) => {
                        let passes = guard::sql(Engine::Postgres, &text).is_ok();
                        all.one(text, done, passes);
                    }
                    Err(_) => all.wrong += 1,
                }
            }
            all
        });
        all.end("explains", 1_000);
    });
}

/// With all the extensions that come with it: each function that can act,
/// called as a column of its first argument.
#[test]
#[ignore = "needs GS_TRIAL_POSTGRES"]
fn each_function_that_acts_is_refused_as_a_column() {
    within(|client| {
        let names = client.query(
            "SELECT name::text FROM pg_available_extensions WHERE installed_version IS NULL",
            &[],
        );
        for name in names.unwrap() {
            let name: String = name.get(0);
            let _ = client.batch_execute(&format!(
                "CREATE EXTENSION IF NOT EXISTS \"{name}\" CASCADE"
            ));
        }
        let told = volatile(client);
        let functions = client.query(
            "SELECT DISTINCT p.proname::text, CASE format_type(p.proargtypes[0], NULL) \
                 WHEN 'anyelement' THEN 'int' WHEN '\"any\"' THEN 'int' \
                 WHEN 'anyarray' THEN 'int[]' WHEN 'anyrange' THEN 'int4range' \
                 ELSE format_type(p.proargtypes[0], NULL) END \
             FROM pg_proc p WHERE p.provolatile = 'v' AND p.pronargs > 0 AND p.prokind = 'f'",
            &[],
        );
        let (mut called, mut let_through) = (0, Vec::new());
        for function in functions.unwrap() {
            let (name, of): (String, String) = (function.get(0), function.get(1));
            let text = format!("SELECT (NULL::{of}).\"{name}\"");
            if client.prepare(&text).is_ok() {
                called += 1;
                if guard::sql_there(Engine::Postgres, &text, &told).is_ok() {
                    let_through.push(name);
                }
            }
        }
        let_through.sort();
        println!("{called} can be called so; it lets through {let_through:?}");
        // The ones that only tell something, or give what is different each time.
        let acts = |name: &&String| {
            [
                "dblink",
                "lo_",
                "http",
                "nextval",
                "pg_terminate",
                "pg_read",
            ]
            .iter()
            .any(|with| name.starts_with(with))
        };
        assert!(called > 100 && !let_through.iter().any(|name| acts(&name)));
    });
}
