//! What may come next in SQL: tables where a table goes, the columns of the
//! tables in use, and the words of the dialect.

use super::cut::{Kind, Piece};
use super::{Completion, Suggestion, What, quoted, statements};
use crate::db::model::{Catalog, Engine, TableInfo};

/// Of every dialect, to read.
const WORDS: &[&str] = &[
    "SELECT",
    "DISTINCT",
    "FROM",
    "WHERE",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "JOIN",
    "INNER JOIN",
    "LEFT JOIN",
    "CROSS JOIN",
    "ON",
    "USING",
    "AS",
    "AND",
    "OR",
    "NOT",
    "IN",
    "IS",
    "NULL",
    "IS NULL",
    "IS NOT NULL",
    "LIKE",
    "BETWEEN",
    "EXISTS",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "ASC",
    "DESC",
    "UNION",
    "UNION ALL",
    "INTERSECT",
    "EXCEPT",
    "WITH",
    "WITH RECURSIVE",
    "OVER",
    "PARTITION BY",
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
    "COALESCE",
    "NULLIF",
    "CAST",
    "ROUND",
    "ABS",
    "LOWER",
    "UPPER",
    "LENGTH",
    "TRIM",
    "REPLACE",
    "ROW_NUMBER",
    "EXPLAIN",
    "CURRENT_DATE",
    "CURRENT_TIMESTAMP",
];
const POSTGRES: &[&str] = &[
    "ILIKE",
    "RIGHT JOIN",
    "FULL JOIN",
    "LATERAL",
    "NULLS FIRST",
    "NULLS LAST",
    "FILTER",
    "DATE_TRUNC",
    "EXTRACT",
    "TO_CHAR",
    "STRING_AGG",
    "ARRAY_AGG",
    "JSONB_AGG",
    "NOW",
    "INTERVAL",
    "SIMILAR TO",
    "SHOW",
    "VALUES",
    "TABLE",
    "TRUE",
    "FALSE",
];
const MYSQL: &[&str] = &[
    "RIGHT JOIN",
    "REGEXP",
    "IFNULL",
    "GROUP_CONCAT",
    "DATE_FORMAT",
    "NOW",
    "INTERVAL",
    "CONCAT",
    "SHOW",
    "DESCRIBE",
    "TRUE",
    "FALSE",
];
const SQLITE: &[&str] = &[
    "RIGHT JOIN",
    "FULL JOIN",
    "GLOB",
    "IFNULL",
    "GROUP_CONCAT",
    "STRFTIME",
    "DATE",
    "DATETIME",
    "JULIANDAY",
    "TYPEOF",
    "PRAGMA",
    "VALUES",
];
/// Names that need their quotes, and are no alias, in any dialect.
const RESERVED: &[&str] = &[
    "all",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "between",
    "by",
    "case",
    "cast",
    "check",
    "collate",
    "column",
    "constraint",
    "create",
    "cross",
    "current_date",
    "current_timestamp",
    "current_user",
    "default",
    "delete",
    "desc",
    "distinct",
    "do",
    "drop",
    "else",
    "end",
    "except",
    "exists",
    "explain",
    "false",
    "fetch",
    "for",
    "foreign",
    "from",
    "full",
    "grant",
    "group",
    "having",
    "in",
    "index",
    "inner",
    "insert",
    "intersect",
    "interval",
    "into",
    "is",
    "join",
    "key",
    "keys",
    "lateral",
    "left",
    "like",
    "limit",
    "natural",
    "not",
    "null",
    "offset",
    "on",
    "or",
    "order",
    "outer",
    "primary",
    "range",
    "references",
    "returning",
    "right",
    "row",
    "rows",
    "select",
    "set",
    "some",
    "table",
    "then",
    "to",
    "trigger",
    "true",
    "union",
    "unique",
    "update",
    "user",
    "using",
    "values",
    "when",
    "where",
    "window",
    "with",
];

pub fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&&*name.to_lowercase())
}

/// A table of the statement, by the name it goes by there.
struct InUse<'a> {
    table: &'a TableInfo,
    alias: String,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

fn by_name<'a>(catalog: &'a Catalog, schema: Option<&str>, name: &str) -> Option<&'a TableInfo> {
    let schema_is = |table: &&TableInfo| schema.is_none_or(|own| same(&table.id.schema, own));
    let mut named = catalog
        .tables
        .iter()
        .filter(|table| same(&table.id.name, name))
        .filter(schema_is);
    let first = named.next()?;
    // Without its schema, the usual one goes first.
    let usual = |table: &&TableInfo| table.id.schema == "public";
    Some(
        std::iter::once(first)
            .chain(named)
            .find(usual)
            .unwrap_or(first),
    )
}

/// The tables after FROM and JOIN, with their aliases.
fn in_use<'a>(catalog: &'a Catalog, pieces: &[Piece<'_>]) -> Vec<InUse<'a>> {
    let mut found = Vec::new();
    let name = |at: usize| {
        let piece = pieces.get(at)?;
        let named = piece.name()?;
        (piece.kind == Kind::Name || !is_reserved(&named)).then_some(named)
    };
    let mark = |at: usize, mark: &str| pieces.get(at).is_some_and(|piece| piece.is(mark));
    let mut at = 0;
    while at < pieces.len() {
        let opens = pieces[at].is("from") || pieces[at].is("join");
        at += 1;
        if !opens {
            continue;
        }
        // Several, with commas between them.
        while let Some(first) = name(at) {
            at += 1;
            let (mut schema, mut table) = (None, first);
            while mark(at, ".") {
                at += 1;
                let Some(next) = name(at) else { break };
                (schema, table) = (Some(table), next);
                at += 1;
            }
            at += usize::from(mark(at, "as"));
            let alias = name(at);
            at += usize::from(alias.is_some());
            if let Some(info) = by_name(catalog, schema.as_deref(), &table) {
                found.push(InUse {
                    table: info,
                    alias: alias.unwrap_or(table),
                });
            }
            if !mark(at, ",") {
                break;
            }
            at += 1;
        }
    }
    found
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Where a table goes.
    Table,
    /// Where columns and words go.
    Column,
    /// Only words.
    Word,
}

/// What goes after `before`.
fn place(before: &[Piece<'_>]) -> Place {
    let mut around = Vec::new();
    let mut now = Place::Word;
    for piece in before {
        if piece.is("(") {
            around.push(now);
        } else if piece.is(")") {
            now = around.pop().unwrap_or(Place::Word);
        } else if ["from", "join"].iter().any(|word| piece.is(word)) {
            now = Place::Table;
        } else if [
            "select", "where", "on", "and", "or", "by", "having", "using", "when", "then",
        ]
        .iter()
        .any(|word| piece.is(word))
        {
            now = Place::Column;
        }
    }
    let after = |words: &[&str]| {
        let last = before.last();
        last.is_some_and(|last| words.iter().any(|word| last.is(word)))
    };
    match now {
        // After its name come an alias and the next word.
        Place::Table if !after(&["from", "join", ","]) => Place::Word,
        now => now,
    }
}

/// How well `name` answers to what is written: less is better.
fn fits(name: &str, typed: &str) -> Option<u8> {
    let (name, typed) = (name.to_lowercase(), typed.to_lowercase());
    if name.starts_with(&typed) {
        Some(0)
    } else if name.split(['_', ' ']).any(|part| part.starts_with(&typed)) {
        Some(1)
    } else {
        (typed.chars().count() > 2 && name.contains(&typed)).then_some(2)
    }
}

/// Those that answer, the best first and otherwise as they came.
fn best(all: Vec<(String, Suggestion)>, typed: &str) -> Vec<Suggestion> {
    let mut fit: Vec<(u8, Suggestion)> = all
        .into_iter()
        .filter_map(|(name, item)| Some((fits(&name, typed)?, item)))
        .collect();
    fit.sort_by_key(|(how, _)| *how);
    fit.into_iter().map(|(_, item)| item).collect()
}

fn columns_of(engine: Engine, table: &TableInfo, before: &str) -> Vec<(String, Suggestion)> {
    let one = |field: &crate::db::model::Field| {
        let item = Suggestion {
            label: field.name.clone(),
            insert: format!("{before}{}", quoted(engine, &field.name)),
            what: What::Column,
            detail: Some(format!("{} · {}", field.written, table.id.name)),
        };
        (field.name.clone(), item)
    };
    table.fields.iter().map(one).collect()
}

fn tables_of(catalog: &Catalog, only: Option<&str>) -> Vec<(String, Suggestion)> {
    let engine = catalog.engine;
    let own = |table: &&TableInfo| only.is_none_or(|own| same(&table.id.schema, own));
    let one = |table: &TableInfo| {
        let name = quoted(engine, &table.id.name);
        let schema = &table.id.schema;
        let with = only.is_none() && !goes_alone(catalog, schema);
        let item = Suggestion {
            label: table.id.name.clone(),
            insert: match with {
                true => format!("{}.{name}", quoted(engine, schema)),
                false => name,
            },
            what: What::Table,
            detail: (!schema.is_empty()).then(|| schema.clone()),
        };
        (table.id.name.clone(), item)
    };
    catalog.tables.iter().filter(own).map(one).collect()
}

/// Whether a table of `schema` is found without saying it.
fn goes_alone(catalog: &Catalog, schema: &str) -> bool {
    let others = catalog.tables.iter().any(|table| table.id.schema != schema);
    schema.is_empty() || !others || catalog.engine == Engine::Postgres && schema == "public"
}

fn schemas_of(catalog: &Catalog) -> Vec<(String, Suggestion)> {
    let mut names: Vec<&str> = Vec::new();
    for table in &catalog.tables {
        let schema = table.id.schema.as_str();
        if !schema.is_empty() && !names.contains(&schema) {
            names.push(schema);
        }
    }
    let one = |name: &str| {
        let item = Suggestion {
            label: name.into(),
            insert: quoted(catalog.engine, name),
            what: What::Schema,
            detail: None,
        };
        (name.to_string(), item)
    };
    // With only one there is nothing to choose.
    match names.len() {
        0 | 1 => Vec::new(),
        _ => names.into_iter().map(one).collect(),
    }
}

/// The words, in the case the user writes.
fn words(engine: Engine, typed: &str) -> Vec<(String, Suggestion)> {
    let own = match engine {
        Engine::Postgres => POSTGRES,
        Engine::MySql => MYSQL,
        _ => SQLITE,
    };
    let small = typed.contains(|c: char| c.is_lowercase());
    let one = |word: &&str| {
        let word = match small {
            true => word.to_lowercase(),
            false => word.to_string(),
        };
        let item = Suggestion {
            label: word.clone(),
            insert: word.clone(),
            what: What::Word,
            detail: None,
        };
        (word, item)
    };
    let begins =
        |word: &(String, Suggestion)| word.0.to_lowercase().starts_with(&typed.to_lowercase());
    WORDS.iter().chain(own).map(one).filter(begins).collect()
}

/// What is written of the name the cursor is in, and all it takes.
fn typed<'a>(
    text: &'a str,
    pieces: &[Piece<'_>],
    cursor: usize,
) -> Option<(std::ops::Range<usize>, &'a str)> {
    let inside = pieces
        .iter()
        .find(|piece| piece.at < cursor && cursor <= piece.end());
    let Some(piece) = inside else {
        return Some((cursor..cursor, ""));
    };
    match piece.kind {
        Kind::Word => Some((piece.at..piece.end(), &text[piece.at..cursor])),
        Kind::Name => {
            let open = piece.text.chars().next().map_or(0, char::len_utf8);
            // Without its end it would take the rest of the text.
            let end = if piece.closed { piece.end() } else { cursor };
            let from = (piece.at + open).min(cursor);
            Some((piece.at..end, &text[from..cursor]))
        }
        Kind::Mark => Some((cursor..cursor, "")),
        // At its end one may go on after it, but for a comment to the end of
        // the line; a number is only a number.
        Kind::Text if piece.closed && cursor == piece.end() => Some((cursor..cursor, "")),
        Kind::Comment if piece.closed && cursor == piece.end() && piece.text.starts_with("/*") => {
            Some((cursor..cursor, ""))
        }
        Kind::Text | Kind::Comment | Kind::Number => None,
    }
}

pub fn complete(catalog: &Catalog, text: &str, pieces: &[Piece<'_>], cursor: usize) -> Completion {
    let engine = catalog.engine;
    let Some((range, typed)) = typed(text, pieces, cursor) else {
        return Completion::none(cursor);
    };
    // Those of its statement, and of them the ones before the cursor.
    let (parts, ends) = statements(pieces);
    let from = ends
        .iter()
        .filter(|end| **end <= range.start && text[..**end].ends_with(';'))
        .max()
        .copied()
        .unwrap_or(0);
    let to = parts
        .iter()
        .find(|part| part.end >= cursor && part.end > from);
    let to = to.map_or(text.len(), |part| part.end);
    let own: Vec<Piece<'_>> = pieces
        .iter()
        .filter(|piece| piece.kind != Kind::Comment && piece.at >= from && piece.end() <= to)
        .copied()
        .collect();
    let until = own.partition_point(|piece| piece.end() <= range.start);
    let before = &own[..until];
    let used = in_use(catalog, &own);

    if let Some((_, before)) = before.split_last().filter(|(last, _)| last.is(".")) {
        let items = after_dot(catalog, before, &used);
        return Completion {
            range,
            items: best(items, typed),
            by_itself: true,
        };
    }
    let place = place(before);
    let mut items = Vec::new();
    match place {
        Place::Table => {
            items.extend(tables_of(catalog, None));
            items.extend(schemas_of(catalog));
        }
        Place::Column => {
            for one in &used {
                let shared = |field: &str| {
                    let has = |other: &&InUse<'_>| {
                        other.table.fields.iter().any(|own| same(&own.name, field))
                    };
                    used.iter().filter(has).count() > 1
                };
                let alone = columns_of(engine, one.table, "");
                let whose = format!("{}.", quoted(engine, &one.alias));
                let with = columns_of(engine, one.table, &whose);
                let own = alone.into_iter().zip(with);
                items.extend(own.map(|(alone, with)| match shared(&alone.0) {
                    true => with,
                    false => alone,
                }));
            }
            items.extend(used.iter().map(|one| {
                let item = Suggestion {
                    label: one.alias.clone(),
                    insert: quoted(engine, &one.alias),
                    what: What::Table,
                    detail: (one.alias != one.table.id.name).then(|| one.table.id.name.clone()),
                };
                (one.alias.clone(), item)
            }));
        }
        Place::Word => {}
    }
    let mut items = best(items, typed);
    let quoted_name = text[range.clone()].starts_with(['"', '`', '[']);
    if !quoted_name {
        let words = words(engine, typed);
        items.extend(words.into_iter().map(|(_, word)| word));
    }
    let asked = range.start > 0 && place == Place::Table;
    let least = if place == Place::Word && !before.is_empty() {
        2
    } else {
        1
    };
    Completion {
        range,
        items,
        // After a table's name, one letter is most times its alias.
        by_itself: asked || typed.chars().count() >= least,
    }
}

/// What a name and a dot have inside.
fn after_dot(
    catalog: &Catalog,
    before: &[Piece<'_>],
    used: &[InUse<'_>],
) -> Vec<(String, Suggestion)> {
    let Some((last, before)) = before.split_last() else {
        return Vec::new();
    };
    let Some(name) = last.name() else {
        return Vec::new();
    };
    let schema = match before {
        [.., schema, dot] if dot.is(".") => schema.name(),
        _ => None,
    };
    let engine = catalog.engine;
    if let Some(schema) = schema {
        let table = by_name(catalog, Some(&schema), &name);
        return table.map_or(Vec::new(), |table| columns_of(engine, table, ""));
    }
    if let Some(one) = used.iter().find(|one| same(&one.alias, &name)) {
        return columns_of(engine, one.table, "");
    }
    let tables = tables_of(catalog, Some(&name));
    if !tables.is_empty() {
        return tables;
    }
    let table = by_name(catalog, None, &name);
    table.map_or(Vec::new(), |table| columns_of(engine, table, ""))
}
