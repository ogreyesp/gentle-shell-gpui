//! What may run on a user's database: one statement that only reads. It is the
//! first of two walls; the other is the connection's own, which holds without
//! this one. Whatever isn't known to read is refused.

use super::{
    lex::{self, Kind, Token},
    model::{DbProblem, Engine},
};
use std::fmt;

mod mongo;
#[cfg(test)]
mod tests;

pub use mongo::{Ask, Asked, ask};

/// Why a text isn't run. Its words, in English, are the ones of
/// [`DbProblem::NotReading`]; the screen may say each in its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    /// A text, a name or a comment has no end.
    Unclosed,
    /// More than one statement.
    Several,
    /// It begins with this, which isn't of a reading.
    Begins(String),
    /// This word, there, changes something.
    Word(String),
    /// This function does something besides reading.
    Function(String),
    /// It locks the rows it reads.
    Locks,
    /// `EXPLAIN ANALYZE` runs what it explains.
    Analyze,
    /// MySQL runs what is inside of `/*! … */`.
    Comment,
    /// It has a place for a value, and nobody gives it.
    Parameter,
    /// A stage of a pipeline that isn't of a reading, or isn't known.
    Stage(String),
    /// A stage or an operator that writes or runs code.
    Operator(String),
    /// What isn't the form of a query, said in full.
    Form(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(to, "there is nothing to run"),
            Self::Unclosed => write!(to, "a text, a name or a comment has no end"),
            Self::Several => write!(to, "only one statement runs each time"),
            Self::Begins(word) => write!(to, "{word} isn't a reading statement"),
            Self::Word(word) => write!(to, "{word} changes something there"),
            Self::Function(name) => write!(to, "{name}() does more than reading"),
            Self::Locks => write!(to, "it would lock the rows it reads"),
            Self::Analyze => write!(to, "EXPLAIN ANALYZE runs what it explains"),
            Self::Comment => write!(to, "the server runs what is inside of /*! */"),
            Self::Parameter => write!(to, "it has a parameter without a value"),
            Self::Stage(name) => write!(to, "the stage {name} isn't a reading one"),
            Self::Operator(name) => write!(to, "{name} writes, or runs code in the server"),
            Self::Form(said) => write!(to, "{said}"),
        }
    }
}

/// Why, and where in the text, in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub why: Refusal,
    pub at: Option<usize>,
}

impl From<Refused> for DbProblem {
    fn from(refused: Refused) -> Self {
        let said = refused.why.to_string();
        match refused.why {
            // Nothing dangerous in them: they are only written wrong.
            Refusal::Empty | Refusal::Parameter | Refusal::Form(_) => Self::Query {
                said,
                at: refused.at,
            },
            _ => Self::NotReading(said),
        }
    }
}

/// How the driver runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opens {
    /// SELECT, WITH, VALUES or TABLE.
    Rows,
    /// SHOW, DESCRIBE, EXPLAIN or a PRAGMA.
    Told,
}

/// A statement that may run: the user's text from its beginning, without the
/// `;` at the end nor what comes after, so that a place in it is one of his.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading<'a> {
    pub sql: &'a str,
    pub opens: Opens,
}

/// Whether this text may run, in the words of its engine.
pub fn check(engine: Engine, text: &str) -> Result<(), Refused> {
    match engine {
        Engine::Mongo => ask(text).map(drop),
        _ => sql(engine, text).map(drop),
    }
}

/// How a statement opens, without judging it: for a driver whose connection
/// is a wall by itself.
pub fn opens(engine: Engine, text: &str) -> Opens {
    let all = lex::tokens(engine, text).unwrap_or_default();
    let mut words = all.iter().filter(|token| token.kind != Kind::Comment);
    let told = words.next().is_some_and(|first| {
        ["SHOW", "DESCRIBE", "DESC", "EXPLAIN", "PRAGMA"]
            .iter()
            .any(|word| first.is(word))
    });
    if told { Opens::Told } else { Opens::Rows }
}

const READS: [&str; 4] = ["SELECT", "WITH", "VALUES", "TABLE"];
/// What changes something, after a parenthesis: in a `WITH`, or after it.
const CHANGES: [&str; 9] = [
    "INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE", "TRUNCATE", "CALL", "COPY", "EXECUTE",
];

/// The pragmas of SQLite that only tell, and the ones of them that take what
/// they tell of.
const PRAGMAS: [&str; 16] = [
    "user_version",
    "schema_version",
    "application_id",
    "page_count",
    "page_size",
    "freelist_count",
    "encoding",
    "journal_mode",
    "foreign_keys",
    "auto_vacuum",
    "compile_options",
    "collation_list",
    "database_list",
    "function_list",
    "module_list",
    "pragma_list",
];
const PRAGMAS_OF: [&str; 9] = [
    "table_info",
    "table_xinfo",
    "table_list",
    "index_list",
    "index_info",
    "index_xinfo",
    "foreign_key_list",
    "integrity_check",
    "quick_check",
];

/// Whether a pragma of SQLite only tells something, with this argument.
pub fn pragma_reads(name: &str, argument: Option<&str>) -> bool {
    let name = name.to_lowercase();
    PRAGMAS_OF.contains(&&*name) || argument.is_none() && PRAGMAS.contains(&&*name)
}

/// The statement of an engine that speaks SQL, if it only reads.
pub fn sql(engine: Engine, text: &str) -> Result<Reading<'_>, Refused> {
    let refused = |why, at| Err(Refused { why, at: Some(at) });
    if let Some(at) = text.find('\0') {
        return refused(Refusal::Unclosed, at);
    }
    let all = match lex::tokens(engine, text) {
        Ok(all) => all,
        Err(lex::Unclosed(at)) => return refused(Refusal::Unclosed, at),
    };
    let mut words: Vec<Token<'_>> = Vec::with_capacity(all.len());
    for token in all {
        if token.kind != Kind::Comment {
            words.push(token);
        } else if engine == Engine::MySql && is_run(token.text) {
            return refused(Refusal::Comment, token.at);
        }
    }
    while words.last().is_some_and(|last| last.is_mark(";")) {
        words.pop();
    }
    let Some(last) = words.last() else {
        return Err(Refused {
            why: Refusal::Empty,
            at: None,
        });
    };
    let end = last.end();
    if let Some(cut) = words.iter().find(|token| token.is_mark(";")) {
        return refused(Refusal::Several, cut.at);
    }
    let opens = opening(engine, &words)?;
    for (at, token) in words.iter().enumerate() {
        if let Some(why) = wrong(engine, &words, at) {
            return refused(why, token.at);
        }
    }
    Ok(Reading {
        sql: &text[..end],
        opens,
    })
}

/// A comment that MySQL or MariaDB runs, or a hint that sets something.
fn is_run(comment: &str) -> bool {
    let small = comment.to_lowercase();
    small.starts_with("/*!")
        || small.starts_with("/*m!")
        || small.starts_with("/*+")
            && (small.contains("set_var") || small.contains("resource_group"))
}

/// What it begins with, past what may be before.
fn opening(engine: Engine, words: &[Token<'_>]) -> Result<Opens, Refused> {
    let begins = |token: Option<&Token<'_>>| {
        let (word, at) = match token {
            Some(token) => (token.text.to_uppercase(), Some(token.at)),
            None => (words[words.len() - 1].text.to_uppercase(), None),
        };
        // Nothing long: it is only a word of the user's.
        let word: String = word.chars().take(30).collect();
        Refused {
            why: Refusal::Begins(word),
            at,
        }
    };
    let reads = |from: usize| -> Result<Opens, Refused> {
        let first = words[from.min(words.len())..]
            .iter()
            .find(|token| !token.is_mark("("));
        let good = first.is_some_and(|first| {
            let table = engine != Engine::Sqlite;
            READS
                .iter()
                .any(|word| first.is(word) && (table || *word != "TABLE"))
        });
        if good {
            Ok(Opens::Rows)
        } else {
            Err(begins(first))
        }
    };
    let first = &words[0];
    let second = words.get(1);
    let is = |word: &str| second.is_some_and(|second| second.is(word));
    match engine {
        Engine::Postgres if first.is("SHOW") => Ok(Opens::Told),
        Engine::MySql if first.is("SHOW") => Ok(Opens::Told),
        Engine::Postgres if first.is("EXPLAIN") => {
            let mut from = 1;
            let options = second.is_some_and(|second| second.is_mark("("))
                && !words.get(2).is_some_and(|word| {
                    word.is_mark("(") || READS.iter().any(|read| word.is(read))
                });
            if options {
                let end = words.iter().position(|token| token.is_mark(")"));
                from = end.map_or(words.len(), |end| end + 1);
            } else {
                while words.get(from).is_some_and(|word| {
                    ["ANALYZE", "ANALYSE", "VERBOSE"]
                        .iter()
                        .any(|is| word.is(is))
                }) {
                    from += 1;
                }
            }
            let runs = words[..from.min(words.len())]
                .iter()
                .find(|token| matches!(token.name().as_deref(), Some("analyze" | "analyse")));
            if let Some(runs) = runs {
                return Err(Refused {
                    why: Refusal::Analyze,
                    at: Some(runs.at),
                });
            }
            reads(from).map(|_| Opens::Told)
        }
        Engine::MySql
            if ["EXPLAIN", "DESCRIBE", "DESC"]
                .iter()
                .any(|word| first.is(word)) =>
        {
            if let Some(runs) = second.filter(|second| second.is("ANALYZE")) {
                return Err(Refused {
                    why: Refusal::Analyze,
                    at: Some(runs.at),
                });
            }
            let mut from = 1;
            if is("EXTENDED") || is("PARTITIONS") {
                from = 2;
            } else if is("FORMAT") && words.get(2).is_some_and(|mark| mark.is_mark("=")) {
                from = 4;
            }
            // Of a table, or of what another connection runs.
            let one = words.get(from);
            let connection = words.get(from + 1);
            let of_table = one.is_some_and(|one| {
                one.kind == Kind::Name
                    || one.kind == Kind::Word
                        && !READS.iter().chain(&CHANGES).any(|word| one.is(word))
                        && !one.is("FOR")
            });
            let of_other = one.is_some_and(|one| one.is("FOR"))
                && connection.is_some_and(|next| next.is("CONNECTION"));
            if of_table || of_other {
                return Ok(Opens::Told);
            }
            reads(from).map(|_| Opens::Told)
        }
        Engine::Sqlite if first.is("EXPLAIN") => {
            let plan = is("QUERY") && words.get(2).is_some_and(|word| word.is("PLAN"));
            reads(if plan { 3 } else { 1 }).map(|_| Opens::Told)
        }
        Engine::Sqlite if first.is("PRAGMA") => {
            // `name`, or `name(what)`, of `main` or not.
            let dotted = words.get(2).is_some_and(|mark| mark.is_mark("."));
            let at = if dotted { 3 } else { 1 };
            let name = words.get(at).and_then(Token::name).unwrap_or_default();
            let rest = &words[(at + 1).min(words.len())..];
            let argument = match rest {
                [] => None,
                [open, what, close] if open.is_mark("(") && close.is_mark(")") => Some(what.text),
                _ => return Err(begins(Some(first))),
            };
            if pragma_reads(&name, argument) {
                Ok(Opens::Told)
            } else {
                Err(begins(Some(first)))
            }
        }
        _ => reads(0),
    }
}

/// What is wrong with the word at that place, if anything is.
fn wrong(engine: Engine, words: &[Token<'_>], at: usize) -> Option<Refusal> {
    let token = &words[at];
    let next = |by: usize| words.get(at + by);
    let before = at.checked_sub(1).map(|at| &words[at]);
    let called = next(1).is_some_and(|next| next.is_mark("("));
    if token.kind == Kind::Mark {
        let parameter = match engine {
            // `?` is an operator of its JSON; `$1`, a value to come.
            Engine::Postgres => {
                token.text == "$" && next(1).is_some_and(|next| next.kind == Kind::Number)
            }
            Engine::MySql => token.text == "?",
            _ => matches!(token.text, "?" | ":" | "@" | "$"),
        };
        return parameter.then_some(Refusal::Parameter);
    }
    if engine == Engine::Postgres
        && token.is("U")
        && next(1).is_some_and(|mark| mark.is_mark("&") && mark.at == token.end())
        && next(2).is_some_and(|name| name.kind == Kind::Name && name.at == token.end() + 1)
    {
        // `U&"\0070g_…"` hides the name it gives.
        return Some(Refusal::Word("U&\"\"".into()));
    }
    if token.kind == Kind::Word {
        if token.is("INTO") {
            return Some(Refusal::Word("INTO".into()));
        }
        // `REPLACE(…)` and `INSERT(…)` are functions of texts too.
        let function = called && (token.is("REPLACE") || token.is("INSERT"));
        let opened = before.is_some_and(|before| before.is_mark("(") || before.is_mark(")"));
        if opened && !function {
            let change = CHANGES.iter().find(|word| token.is(word));
            if let Some(change) = change {
                return Some(Refusal::Word((*change).into()));
            }
        }
        let locks = |word: &str| next(1).is_some_and(|next| next.is(word));
        if token.is("FOR") && ["UPDATE", "SHARE", "NO", "KEY"].into_iter().any(locks)
            || token.is("LOCK") && locks("IN")
        {
            return Some(Refusal::Locks);
        }
        if token.is("NEXT") && locks("VALUE") && next(2).is_some_and(|word| word.is("FOR")) {
            return Some(Refusal::Function("NEXT VALUE FOR".into()));
        }
    }
    if called && let Some(name) = token.name() {
        let schema = before
            .filter(|before| before.is_mark("."))
            .and_then(|_| words[..at - 1].last())
            .and_then(Token::name);
        if acts(engine, schema.as_deref(), &name) {
            return Some(Refusal::Function(name.chars().take(60).collect()));
        }
    }
    None
}

/// Whether a function does something that a read-only transaction lets
/// through: it acts on the server, on other sessions, on files or on other
/// machines, runs SQL it is given as a text, or moves a sequence.
fn acts(engine: Engine, schema: Option<&str>, name: &str) -> bool {
    let begins = |all: &[&str]| all.iter().any(|with| name.starts_with(with));
    match engine {
        Engine::Postgres => {
            let schemas = [
                "aws_s3",
                "aws_lambda",
                "aws_commons",
                "net",
                "cron",
                "dblink",
            ];
            schema.is_some_and(|schema| schemas.contains(&schema))
                || name.starts_with("pg_") && !postgres_tells(name)
                || begins(&[
                    "dblink",
                    "lo_",
                    "http",
                    "query_to_xml",
                    "cursor_to_xml",
                    "crosstab",
                    "connectby",
                    "ts_stat",
                    "ts_rewrite",
                    "run_command_on_",
                    "postgres_fdw_disconnect",
                    "binary_upgrade_",
                ])
                || [
                    "loread",
                    "lowrite",
                    "set_config",
                    "setval",
                    "nextval",
                    "setseed",
                    "txid_current",
                    "nextval_internal",
                    "system",
                    "exec",
                ]
                .contains(&name)
        }
        Engine::MySql => {
            begins(&[
                "sys_",
                "group_replication_",
                "asynchronous_connection_failover_",
                "audit_",
                "keyring_",
                "mysql_firewall_",
                "firewall_",
                "version_tokens_",
                "service_",
                "gen_dictionary_",
                "masking_dictionary",
                "mysql_query_attribute_set",
                "http_",
                "telemetry_",
                "test_",
                "wsrep_",
                "spider_",
            ]) || [
                "get_lock",
                "release_lock",
                "release_all_locks",
                "load_file",
                "master_pos_wait",
                "master_gtid_wait",
                "source_pos_wait",
                "wait_for_executed_gtid_set",
                "wait_until_sql_thread_after_gtids",
                "set_user_id",
                "nextval",
                "setval",
                "flush_rewrite_rules",
                "load_rewrite_rules",
            ]
            .contains(&name)
        }
        Engine::Sqlite => {
            begins(&[
                "fts3_tokenizer",
                "writefile",
                "edit",
                "readfile",
                "fsdir",
                "shell",
            ]) || name == "load_extension"
        }
        Engine::Mongo => true,
    }
}

/// The functions of PostgreSQL's administration that only tell something: any
/// other `pg_…` is refused, for the servers add some that act.
fn postgres_tells(name: &str) -> bool {
    [
        "pg_get_",
        "pg_size_",
        "pg_stat_get_",
        "pg_describe_",
        "pg_identify_",
        "pg_last_",
        "pg_partition_",
        "pg_tablespace_",
        "pg_timezone_",
        "pg_collation_",
        "pg_input_",
    ]
    .iter()
    .any(|with| name.starts_with(with))
        || name.ends_with("_is_visible")
        || [
            "pg_typeof",
            "pg_sleep",
            "pg_sleep_for",
            "pg_sleep_until",
            "pg_backend_pid",
            "pg_blocking_pids",
            "pg_safe_snapshot_blocking_pids",
            "pg_column_size",
            "pg_column_compression",
            "pg_column_toast_chunk_id",
            "pg_database_size",
            "pg_indexes_size",
            "pg_relation_size",
            "pg_relation_filenode",
            "pg_relation_filepath",
            "pg_table_size",
            "pg_total_relation_size",
            "pg_has_role",
            "pg_is_in_recovery",
            "pg_is_wal_replay_paused",
            "pg_is_other_temp_schema",
            "pg_my_temp_schema",
            "pg_postmaster_start_time",
            "pg_conf_load_time",
            "pg_current_wal_lsn",
            "pg_current_wal_insert_lsn",
            "pg_current_wal_flush_lsn",
            "pg_current_snapshot",
            "pg_wal_lsn_diff",
            "pg_walfile_name",
            "pg_char_to_encoding",
            "pg_encoding_to_char",
            "pg_client_encoding",
            "pg_index_column_has_property",
            "pg_index_has_property",
            "pg_indexam_has_property",
            "pg_options_to_table",
            "pg_basetype",
            "pg_lock_status",
            "pg_trigger_depth",
        ]
        .contains(&name)
}
