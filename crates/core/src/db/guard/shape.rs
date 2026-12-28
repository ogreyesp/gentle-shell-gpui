//! What a word is by its place, where the word alone doesn't say: the name of
//! a table and not a call, a column and not the statement called like it.
//! What isn't sure is [`Is::Unsure`], and judged by the word. A word that
//! would make something of what follows it (`AS`, `FROM`, `JOIN`…) counts only
//! when it can't be itself a name.

use super::{CHANGES, Engine, Kind, Token, lex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Is {
    Unsure,
    /// Of the name of a table, after a `FROM` or a `JOIN`.
    Table,
    /// A name that is given there, with its columns after it: no call.
    Given,
    /// It begins a statement that changes something.
    Statement,
    /// The `FOR` of `substring(a FOR b)`, which locks nothing.
    Length,
}

/// What there is between two brackets, or outside of them all.
#[derive(Default)]
struct Level {
    /// Its `WITH` came, and the statement that it is of didn't.
    with: bool,
    /// Its `SELECT` came: a `FROM` here is its own.
    selects: bool,
    /// In its list of tables.
    tables: bool,
    /// In it, after the `ON` of a `JOIN`: a value goes there.
    on: bool,
    /// After `AS`, as what a `WITH` gives a name to.
    body: bool,
    /// Of a function that takes a `FOR`.
    cuts: bool,
    /// Of an `OPERATOR(a.=)`: a value goes after it.
    operator: bool,
}

/// What each word is. A `FROM` is also of `trim(FROM a)` and of `IS DISTINCT
/// FROM a`, and a comma of any list: those tell nothing of what follows.
pub(super) fn places(engine: Engine, words: &[Token<'_>]) -> Vec<Is> {
    let mut all = vec![Is::Unsure; words.len()];
    let mut levels = vec![Level::default()];
    // A name of a table would begin here.
    let mut begins = false;
    // The word before is the name that an `AS` gave.
    let mut given = false;
    // The last bracket that was closed is of an `OPERATOR(a.=)`.
    let mut operator = false;
    // Whether it may be a name: `t.as`, or `@as` for MySQL.
    let may_be_a_name = |at: usize| {
        let before = at.checked_sub(1).map(|at| &words[at]);
        before.is_some_and(|before| {
            before.is_mark(".") || engine == Engine::MySql && before.is_mark("@")
        })
    };
    for (at, token) in words.iter().enumerate() {
        let before = at.checked_sub(1).map(|at| &words[at]);
        let opens = !given && at > 0 && !may_be_a_name(at - 1);
        let after = |word: &str| opens && before.is_some_and(|before| before.is(word));
        let behind = |mark: &str| before.is_some_and(|before| before.is_mark(mark));
        let next = |by: usize| words.get(at + by);
        given = after("AS");
        let last = levels.len() - 1;
        let level = &mut levels[last];
        if token.kind == Kind::Mark {
            match token.text {
                "(" | "[" => {
                    let inside = Level {
                        // `FROM (a JOIN b …)`
                        tables: begins,
                        // By the word alone: with it, more is refused.
                        body: before.is_some_and(|word| word.is("AS") || word.is("MATERIALIZED")),
                        cuts: after("SUBSTRING") || after("OVERLAY"),
                        operator: before.is_some_and(|word| word.is("OPERATOR")),
                        ..Level::default()
                    };
                    levels.push(inside);
                    continue;
                }
                ")" | "]" if last > 0 => {
                    operator = levels.pop().is_some_and(|closed| closed.operator);
                }
                "," if level.tables => {
                    (begins, level.on) = (true, false);
                    continue;
                }
                _ => {}
            }
            begins = false;
            continue;
        }
        let called = next(1).is_some_and(|next| next.is_mark("("));
        let sample = engine == Engine::Postgres && after("TABLESAMPLE");
        if called && (after("AS") || sample || gives_a_name(words, at)) {
            all[at] = Is::Given;
        }
        // After a dot, or after `AS`, any word is a name.
        if token.kind != Kind::Word || lex::after_dot(engine, words, at) || after("AS") {
            if begins {
                table(words, at, &mut all);
            }
            begins = false;
            continue;
        }
        let is = |all: &[&str]| all.iter().any(|word| token.is(word));
        // `join(a)` is a call too: where a table or a value goes, or where
        // it can't be told.
        let joins = || {
            let ends = before.is_some_and(|before| match before.kind {
                Kind::Word => {
                    // Of the `JOIN` itself, or a whole value.
                    let ends = [
                        "LEFT", "RIGHT", "FULL", "INNER", "OUTER", "CROSS", "NATURAL", "TRUE",
                        "FALSE", "NULL", "END",
                    ];
                    may_be_a_name(at - 1)
                        || ends.iter().any(|word| before.is(word))
                        || !level.on && !before.is("LATERAL") && !before.is("TABLESAMPLE")
                }
                Kind::Mark => behind(")") && !operator || behind("]"),
                _ => true,
            });
            level.tables && !begins && (!called || ends)
        };
        if is(&["SELECT"]) && !may_be_a_name(at) {
            (level.selects, level.with, level.tables) = (true, false, false);
        } else if !may_be_a_name(at)
            && (is(&["TABLE"]) || is(&["VALUES"]) && (begins || behind(")")))
        {
            (level.with, level.tables) = (false, false);
            begins = is(&["TABLE"]);
            continue;
        } else if level.tables
            && !behind("(")
            && is(&["WITH"])
            && next(1).is_some_and(|next| next.is("ORDINALITY"))
        {
            // `(f(a) WITH ORDINALITY x JOIN b …)`: it has no queries.
        } else if is(&["WITH"]) && !level.selects {
            (level.with, level.tables) = (true, false);
        } else if is(&["FROM"]) && level.selects && !after("DISTINCT") || is(&["JOIN"]) && joins() {
            (level.tables, level.on, begins) = (true, false, true);
            continue;
        } else if is(&["ON"]) {
            level.on = true;
        } else if begins && is(&["ONLY"]) {
            continue;
        } else if is(&[
            "WHERE",
            "GROUP",
            "HAVING",
            "WINDOW",
            "ORDER",
            "LIMIT",
            "OFFSET",
            "FETCH",
            "FOR",
            "UNION",
            "INTERSECT",
            "EXCEPT",
        ]) {
            level.tables = false;
            if token.is("FOR") && level.cuts {
                all[at] = Is::Length;
            }
        } else {
            // The name of one of its queries follows a `WITH` or a comma.
            let named = begins_a_with(words, at) || behind(",");
            let first = behind("(") || behind("[");
            let writes = level.with && !named || first && changes(words, at, level.body);
            if is(&CHANGES) && writes {
                all[at] = Is::Statement;
            } else if begins {
                table(words, at, &mut all);
            }
        }
        begins = false;
    }
    all
}

/// Marks the name of a table that begins there. One with a bracket after it is
/// a function.
fn table(words: &[Token<'_>], from: usize, all: &mut [Is]) {
    let mut end = from + 1;
    while words.get(end).is_some_and(|mark| mark.is_mark("."))
        && words.get(end + 1).is_some_and(|name| name.name().is_some())
    {
        end += 2;
    }
    if !words.get(end).is_some_and(|mark| mark.is_mark("(")) {
        all[from..end].fill(Is::Table);
    }
}

/// Whether the first word after a bracket begins a statement there, and isn't
/// a column of that name. The ones that aren't here can't be in a query.
fn changes(words: &[Token<'_>], at: usize, body: bool) -> bool {
    let next = |by: usize| words.get(at + by);
    let follows = |word: &str| next(1).is_some_and(|next| next.is(word));
    if words[at].is("UPDATE") {
        // In `AS (…)`, `update int, …` is a column and its type.
        let goes_on = next(1).is_some_and(|next| next.name().is_some());
        let ends = next(2).is_none_or(|next| next.is_mark(",") || next.is_mark(")"));
        let sets = (2..7).any(|by| next(by).is_some_and(|next| next.is("SET")));
        return goes_on && (sets || body && !ends);
    }
    follows("INTO") || words[at].is("DELETE") && follows("FROM")
}

/// After `WITH` or `WITH RECURSIVE`. That word alone is a name as any other:
/// `SEARCH … SET recursive DELETE …`.
fn begins_a_with(words: &[Token<'_>], at: usize) -> bool {
    let before = |by: usize, word: &str| at >= by && words[at - by].is(word);
    before(1, "WITH") || before(1, "RECURSIVE") && before(2, "WITH")
}

/// `a (b, c) AS (SELECT …`, in a `WITH`: `, f(a) AS (b int)`, in a `FROM`, is
/// a call.
fn gives_a_name(words: &[Token<'_>], at: usize) -> bool {
    let is = |at: usize, all: &[&str]| {
        let word = words.get(at);
        word.is_some_and(|word| all.iter().any(|one| word.is(one)))
    };
    let mark = |at: usize, mark: &str| words.get(at).is_some_and(|word| word.is_mark(mark));
    if !begins_a_with(words, at) && !(at > 0 && mark(at - 1, ",")) {
        return false;
    }
    // Only names, one after another.
    let mut end = at + 2;
    while words.get(end).is_some_and(|name| name.name().is_some()) && mark(end + 1, ",") {
        end += 2;
    }
    let named = words.get(end).is_some_and(|name| name.name().is_some());
    if !named || !mark(end + 1, ")") || !is(end + 2, &["AS"]) {
        return false;
    }
    let mut open = end + 3;
    open += usize::from(is(open, &["NOT"]));
    open += usize::from(is(open, &["MATERIALIZED"]));
    mark(open, "(")
        && (is(open + 1, &["SELECT", "WITH", "TABLE"])
            || mark(open + 1, "(")
            // `AS (values int)` is a column of that name.
            || is(open + 1, &["VALUES"]) && mark(open + 2, "("))
}
