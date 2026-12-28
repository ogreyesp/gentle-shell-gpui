//! What may run on a user's database: one statement that only reads. It is the
//! first of two walls; the other is the connection's own, which holds without
//! this one. Whatever isn't known to read is refused.

use super::{
    lex::{self, Kind, Token},
    model::{DbProblem, Engine},
};
use std::{collections::HashMap, fmt};

mod acts;
mod mongo;
mod shape;
#[cfg(test)]
mod tests;

pub use mongo::{Ask, Asked, ask, is_of_console};
use shape::Is;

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
    /// It isn't JSON there. The same, written as JSON.
    Json(String),
    /// An order of the engine's own console. How something like it is asked
    /// here, as a query.
    Console(String),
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
            Self::Comment => write!(to, "the server runs what is inside of /*! */"),
            Self::Parameter => write!(to, "it has a parameter without a value"),
            Self::Stage(name) => write!(to, "the stage {name} isn't a reading one"),
            Self::Operator(name) => write!(to, "{name} writes, or runs code in the server"),
            Self::Form(said) => write!(to, "{said}"),
            Self::Json(so) => write!(to, "it isn't JSON there: write {so}"),
            Self::Console(_) => write!(to, "it is of the database's console, not a query"),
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
            Refusal::Console(as_query) => Self::Console(as_query),
            Refusal::Json(so) => Self::Json { so, at: refused.at },
            _ => Self::NotReading(said),
        }
    }
}

/// How the driver runs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opens {
    /// SELECT, WITH, VALUES or TABLE.
    Rows,
    /// SHOW, DESCRIBE, EXPLAIN, CHECKSUM or a PRAGMA.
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
        [
            "SHOW", "DESCRIBE", "DESC", "EXPLAIN", "ANALYZE", "CHECKSUM", "PRAGMA",
        ]
        .iter()
        .any(|word| first.is(word))
    });
    if told { Opens::Told } else { Opens::Rows }
}

const READS: [&str; 4] = ["SELECT", "WITH", "VALUES", "TABLE"];
/// What changes something, where a statement can be: in a `WITH`, or after it.
const CHANGES: [&str; 9] = [
    "INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE", "TRUNCATE", "CALL", "COPY", "EXECUTE",
];

/// The pragmas of SQLite that only tell when they are given no value, and the
/// ones that take what they tell of.
const PRAGMAS: [&str; 45] = [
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
    "analysis_limit",
    "automatic_index",
    "busy_timeout",
    "cache_size",
    "cache_spill",
    "cell_size_check",
    "checkpoint_fullfsync",
    "data_version",
    "defer_foreign_keys",
    "fullfsync",
    "hard_heap_limit",
    "ignore_check_constraints",
    "journal_size_limit",
    "legacy_alter_table",
    "locking_mode",
    "max_page_count",
    "mmap_size",
    "query_only",
    "read_uncommitted",
    "recursive_triggers",
    "reverse_unordered_selects",
    "secure_delete",
    "soft_heap_limit",
    "synchronous",
    "temp_store",
    "threads",
    "trusted_schema",
    "wal_autocheckpoint",
    "writable_schema",
];
const PRAGMAS_OF: [&str; 10] = [
    "table_info",
    "table_xinfo",
    "table_list",
    "index_list",
    "index_info",
    "index_xinfo",
    "foreign_key_list",
    "foreign_key_check",
    "integrity_check",
    "quick_check",
];

/// Whether a pragma of SQLite only tells something, with this argument.
pub fn pragma_reads(name: &str, argument: Option<&str>) -> bool {
    let name = name.to_lowercase();
    PRAGMAS_OF.contains(&&*name) || argument.is_none() && PRAGMAS.contains(&&*name)
}

/// The functions of a PostgreSQL's own and of its extensions that it says that
/// are `VOLATILE`, in small letters, and whether each can be called with one
/// argument. None at all is a server that didn't tell.
pub type Volatile = HashMap<String, bool>;

/// The statement of an engine that speaks SQL, if it only reads.
pub fn sql(engine: Engine, text: &str) -> Result<Reading<'_>, Refused> {
    sql_there(engine, text, &Volatile::new())
}

/// The same, for a PostgreSQL that told its functions: only those can act, but
/// for a few, and one that isn't known here to be harmless is refused.
pub fn sql_there<'a>(
    engine: Engine,
    text: &'a str,
    volatile: &Volatile,
) -> Result<Reading<'a>, Refused> {
    let refused = |why, at| Err(Refused { why, at: Some(at) });
    // As the console of each has its own orders: `\dt`, `.tables`.
    if text.trim_start().starts_with(['\\', '.']) {
        let as_query = match engine {
            Engine::MySql => "SHOW TABLES",
            Engine::Sqlite => "SELECT name, sql FROM sqlite_schema",
            _ => "SELECT * FROM pg_catalog.pg_tables",
        };
        return refused(Refusal::Console(as_query.into()), 0);
    }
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
        } else if engine == Engine::MySql
            && token.text == "/*!40001 SQL_NO_CACHE */"
            && words.last().is_some_and(|last| last.is("SELECT"))
        {
            // What the dumps of a table have: for the server it is a word, and
            // so it is here.
            words.push(Token {
                kind: Kind::Word,
                ..token
            });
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
    let places = shape::places(engine, &words);
    for (at, token) in words.iter().enumerate() {
        if let Some(why) = wrong(engine, &words, at, places[at], volatile) {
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
            } else if second.is_some_and(|second| second.is_mark("(")) {
                // `EXPLAIN (values, analyze) DELETE …`: an option called so.
                let goes_on = [
                    "UNION",
                    "INTERSECT",
                    "EXCEPT",
                    "ORDER",
                    "LIMIT",
                    "OFFSET",
                    "FETCH",
                    "FOR",
                ];
                let next = words.get(closing(words, 1) + 1);
                if next.is_some_and(|next| !goes_on.iter().any(|word| next.is(word))) {
                    return Err(begins(next));
                }
            } else {
                while words.get(from).is_some_and(|word| {
                    ["ANALYZE", "ANALYSE", "VERBOSE"]
                        .iter()
                        .any(|is| word.is(is))
                }) {
                    from += 1;
                }
            }
            // With `ANALYZE` it runs it: no more than running it alone.
            reads(from).map(|_| Opens::Told)
        }
        // MariaDB's `EXPLAIN ANALYZE`. Of a table, it writes what it counts.
        Engine::MySql if first.is("ANALYZE") => {
            let format = is("FORMAT") && words.get(2).is_some_and(|mark| mark.is_mark("="));
            let from = if format { 4 } else { 1 };
            match words.get(from) {
                Some(of) if !of.is("TABLE") => reads(from).map(|_| Opens::Told),
                _ => Err(begins(Some(first))),
            }
            .map_err(|_| begins(Some(first)))
        }
        Engine::MySql
            if ["EXPLAIN", "DESCRIBE", "DESC"]
                .iter()
                .any(|word| first.is(word)) =>
        {
            let runs = is("ANALYZE");
            let mut from = if runs { 2 } else { 1 };
            if is("EXTENDED") || is("PARTITIONS") {
                from = 2;
            } else if words.get(from).is_some_and(|word| word.is("FORMAT"))
                && words.get(from + 1).is_some_and(|mark| mark.is_mark("="))
            {
                from += 3;
            }
            // Of a table, or of what another connection runs.
            let one = words.get(from);
            let connection = words.get(from + 1);
            let of_table = one.is_some_and(|one| {
                one.kind == Kind::Name
                    || one.kind == Kind::Word
                        && !READS.iter().any(|word| one.is(word))
                        && !one.is("FOR")
                        // One alone is a table called so: `DESCRIBE copy`.
                        && (connection.is_none() || !CHANGES.iter().any(|word| one.is(word)))
            });
            let of_other = one.is_some_and(|one| one.is("FOR"))
                && connection.is_some_and(|next| next.is("CONNECTION"));
            if !runs && (of_table || of_other) {
                return Ok(Opens::Told);
            }
            reads(from).map(|_| Opens::Told)
        }
        Engine::MySql if first.is("CHECKSUM") => {
            if (is("TABLE") || is("TABLES")) && only_tables(&words[2..]) {
                Ok(Opens::Told)
            } else {
                Err(begins(Some(first)))
            }
        }
        Engine::Sqlite if first.is("EXPLAIN") => {
            let plan = is("QUERY") && words.get(2).is_some_and(|word| word.is("PLAN"));
            reads(if plan { 3 } else { 1 }).map(|_| Opens::Told)
        }
        Engine::Sqlite if first.is("PRAGMA") => {
            // `name`, `name(what)` or `name = what`, of `main` or not. The
            // last two are the same for SQLite.
            let dotted = words.get(2).is_some_and(|mark| mark.is_mark("."));
            let at = if dotted { 3 } else { 1 };
            let name = words.get(at).and_then(Token::name).unwrap_or_default();
            let rest = &words[(at + 1).min(words.len())..];
            let argument = match rest {
                [] => None,
                [open, what, close] if open.is_mark("(") && close.is_mark(")") => Some(what.text),
                [is, what] if is.is_mark("=") && what.kind != Kind::Mark => Some(what.text),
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

/// Where the bracket that opens there closes; without one, the last word.
fn closing(words: &[Token<'_>], from: usize) -> usize {
    let mut deep = 0;
    let end = words[from..].iter().position(|token| {
        match token.text {
            "(" if token.kind == Kind::Mark => deep += 1,
            ")" if token.kind == Kind::Mark => deep -= 1,
            _ => {}
        }
        deep == 0
    });
    end.map_or(words.len() - 1, |end| from + end)
}

/// `a, shop.b`, and how it is looked at, for a `CHECKSUM TABLE`.
fn only_tables(words: &[Token<'_>]) -> bool {
    let named = |at: usize| words.get(at).is_some_and(|name| name.name().is_some());
    let mark = |at: usize, mark: &str| words.get(at).is_some_and(|word| word.is_mark(mark));
    let mut at = 0;
    loop {
        if !named(at) {
            return false;
        }
        at += 1;
        if mark(at, ".") && named(at + 1) {
            at += 2;
        }
        if !mark(at, ",") {
            break;
        }
        at += 1;
    }
    match &words[at..] {
        [] => true,
        [how] => how.is("QUICK") || how.is("EXTENDED"),
        _ => false,
    }
}

/// What is wrong with the word at that place, if anything is.
fn wrong(
    engine: Engine,
    words: &[Token<'_>],
    at: usize,
    place: Is,
    volatile: &Volatile,
) -> Option<Refusal> {
    let token = &words[at];
    let next = |by: usize| words.get(at + by);
    let called = next(1).is_some_and(|next| next.is_mark("("));
    if token.kind == Kind::Mark {
        let parameter = match engine {
            // `?` is an operator of its JSON; `$1`, a value to come.
            Engine::Postgres => {
                token.text == "$" && next(1).is_some_and(|next| next.kind == Kind::Number)
            }
            Engine::MySql => token.text == "?",
            _ => matches!(token.text, "?" | ":" | "@" | "$" | "#"),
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
    // Any word is a name then.
    let dotted = lex::after_dot(engine, words, at);
    if token.kind == Kind::Word && !dotted {
        if token.is("INTO") || place == Is::Statement {
            return Some(Refusal::Word(token.text.to_uppercase()));
        }
        let locks = |word: &str| next(1).is_some_and(|next| next.is(word));
        let rows = token.is("FOR") && place != Is::Length;
        if rows && ["UPDATE", "SHARE", "NO", "KEY"].into_iter().any(locks)
            || engine == Engine::MySql
                && token.is("LOCK")
                && locks("IN")
                && next(2).is_some_and(|word| word.is("SHARE"))
        {
            return Some(Refusal::Locks);
        }
        if token.is("NEXT") && locks("VALUE") && next(2).is_some_and(|word| word.is("FOR")) {
            return Some(Refusal::Function("NEXT VALUE FOR".into()));
        }
    }
    if matches!(place, Is::Table | Is::Given) {
        return None;
    }
    let owner = at.checked_sub(2).filter(|_| dotted).map(|at| &words[at]);
    // PostgreSQL calls one of a single argument as a column of it too:
    // `(5).f`, `a[1].f`, and `x.f` where `x` is of a `FROM`.
    let column = engine == Engine::Postgres && owner.is_some() && !called;
    if (called || column)
        && let Some(name) = token.name()
    {
        let owner = owner.and_then(Token::name);
        let how = match called {
            true => acts::How::Called(owner.as_deref()),
            false => acts::How::Column {
                of_a_name: owner.is_some(),
            },
        };
        if acts::acts(engine, how, &name, volatile) {
            return Some(Refusal::Function(name.chars().take(60).collect()));
        }
    }
    None
}
