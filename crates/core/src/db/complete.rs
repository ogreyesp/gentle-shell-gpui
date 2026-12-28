//! What the editor of queries needs to know of a text half written: the
//! statement the cursor is in, what may come next there and where a word is.
//! It reads what is there as each engine cuts it, never breaks on what has no
//! end yet, and judges nothing: what may run is the guard's.

use std::ops::Range;

use super::{
    guard,
    model::{Catalog, Engine, TableInfo},
};

mod cut;
mod form;
mod sql;
#[cfg(test)]
mod tests;

use cut::{Kind, Piece};

/// This many are offered, at most.
const OFFERED: usize = 60;

/// What is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Schema,
    Table,
    Column,
    /// Of the dialect, or of Mongo's form.
    Word,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    /// What is written, quoted when its dialect needs it.
    pub insert: String,
    pub what: What,
    /// The type of a column and its table, the schema of a table.
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    /// What the chosen one takes the place of, in bytes.
    pub range: Range<usize>,
    pub items: Vec<Suggestion>,
    /// Whether to show it without being asked.
    pub by_itself: bool,
}

impl Completion {
    fn none(cursor: usize) -> Self {
        Self {
            range: cursor..cursor,
            items: Vec::new(),
            by_itself: false,
        }
    }
}

/// The nearest place to `at` where `text` can be cut, not after it.
fn floor(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The statement the cursor is in, without the `;` at its end; the one before
/// it when it is after them all, else the next. Empty when there is none. For
/// Mongo, the object.
pub fn statement_at(engine: Engine, text: &str, cursor: usize) -> Range<usize> {
    let cursor = floor(text, cursor);
    if engine == Engine::Mongo
        && let Some(order) = order_at(text, cursor)
    {
        return order;
    }
    let pieces = cut::pieces(engine, text);
    let (parts, ends) = match engine {
        Engine::Mongo => form::objects(text, &pieces),
        _ => statements(&pieces),
    };
    let own = parts
        .iter()
        .zip(&ends)
        .find(|(part, end)| part.start <= cursor && cursor <= **end);
    let before = || parts.iter().rfind(|part| part.end <= cursor);
    let found = own.map(|(part, _)| part).or_else(before);
    found.or(parts.first()).cloned().unwrap_or(0..0)
}

/// An order of `mongosh` with the cursor in it, to be refused as what it is:
/// from its line to the next one or the next object.
fn order_at(text: &str, cursor: usize) -> Option<Range<usize>> {
    let mut lines = 0;
    let begins = text.split_inclusive('\n').filter_map(|line| {
        lines += line.len();
        let begins = line.starts_with('{') || guard::is_of_console(line);
        begins.then_some(lines - line.len())
    });
    let begins: Vec<usize> = begins.collect();
    let at = begins.iter().rposition(|from| *from <= cursor)?;
    let from = begins[at];
    let to = begins.get(at + 1).copied().unwrap_or(text.len());
    let order = text[from..to].trim_end();
    guard::is_of_console(order).then(|| from..from + order.len())
}

/// Each statement, and where the cursor is still in it: up to its `;`.
fn statements(pieces: &[Piece<'_>]) -> (Vec<Range<usize>>, Vec<usize>) {
    let (mut parts, mut ends) = (Vec::new(), Vec::new());
    let mut now: Option<Range<usize>> = None;
    for piece in pieces.iter().filter(|piece| piece.kind != Kind::Comment) {
        if piece.is(";") {
            if let Some(whole) = now.take() {
                parts.push(whole);
                ends.push(piece.end());
            }
            continue;
        }
        now.get_or_insert(piece.at..piece.end()).end = piece.end();
    }
    if let Some(whole) = now {
        ends.push(whole.end);
        parts.push(whole);
    }
    (parts, ends)
}

/// What may be written where the cursor is.
pub fn complete(catalog: &Catalog, text: &str, cursor: usize) -> Completion {
    let cursor = floor(text, cursor);
    let pieces = cut::pieces(catalog.engine, text);
    let mut found = match catalog.engine {
        Engine::Mongo => form::complete(catalog, text, &pieces, cursor),
        _ => sql::complete(catalog, text, &pieces, cursor),
    };
    let written = &text[found.range.clone()];
    let whole = |item: &Suggestion| item.insert.eq_ignore_ascii_case(written);
    if found.items.first().is_some_and(whole) {
        // Written whole: Enter is for the next line.
        found.items.clear();
    }
    found.items.truncate(OFFERED);
    found
}

/// `name` as its dialect writes it, in quotes only when it asks for them.
pub fn quoted(engine: Engine, name: &str) -> String {
    let quote = match engine {
        Engine::Mongo => return name.into(),
        Engine::MySql => '`',
        Engine::Postgres | Engine::Sqlite => '"',
    };
    let mut letters = name.chars();
    let begins = letters
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_alphabetic());
    let plain = begins
        && letters.all(|c| c == '_' || c.is_ascii_alphanumeric())
        // PostgreSQL makes small what isn't in quotes.
        && (engine != Engine::Postgres || !name.contains(|c: char| c.is_ascii_uppercase()));
    if plain && !sql::is_reserved(name) {
        return name.into();
    }
    // MySQL takes the letters of any language, small or not.
    let letters = |c: char| c == '_' || c.is_alphanumeric();
    let foreign = engine == Engine::MySql
        && name.chars().next().is_some_and(|c| !c.is_ascii_digit())
        && name.chars().all(letters);
    if foreign && !sql::is_reserved(name) {
        return name.into();
    }
    let twice = format!("{quote}{quote}");
    format!("{quote}{}{quote}", name.replace(quote, &twice))
}

/// What a new query begins with: Mongo's form filled in, nothing for who
/// writes SQL.
pub fn starter(engine: Engine, table: Option<&TableInfo>) -> String {
    if engine != Engine::Mongo {
        return String::new();
    }
    let name = table.map_or("", |table| table.id.name.as_str());
    let name = serde_json::Value::from(name);
    format!(
        "{{\n  \"collection\": {name},\n  \"filter\": {{}},\n  \"sort\": {{ \"_id\": -1 }},\n  \
         \"limit\": 100\n}}\n"
    )
}

/// The word that is at `at`, or the next one, or the last of all: what is
/// marked when the database says where it didn't understand.
pub fn word_from(text: &str, at: usize) -> Range<usize> {
    let at = floor(text, at);
    let letter = |c: char| c == '_' || c.is_alphanumeric();
    let next = text[at..].find(|c: char| !c.is_whitespace());
    let Some(next) = next else {
        let end = text.trim_end().len();
        let word = text[..end].trim_end_matches(letter).len();
        // A mark is a word by itself.
        let last = text[..end].char_indices().next_back();
        return word.min(last.map_or(0, |(at, _)| at))..end;
    };
    let at = at + next;
    let first = text[at..].chars().next().unwrap_or(' ');
    if !letter(first) {
        return at..at + first.len_utf8();
    }
    let start = text[..at].trim_end_matches(letter).len();
    let rest = text[at..].find(|c: char| !letter(c));
    start..rest.map_or(text.len(), |rest| at + rest)
}

/// Where `at` is, as a person counts them: from 1.
pub fn line_and_column(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..floor(text, at)];
    let line = before.rfind('\n').map_or(0, |end| end + 1);
    let lines = before.matches('\n').count();
    (lines + 1, before[line..].chars().count() + 1)
}
