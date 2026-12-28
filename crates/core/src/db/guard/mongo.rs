//! A query of MongoDB, written as JSON: `{"collection", "filter",
//! "projection", "sort", "skip", "limit"}` or `{"collection", "pipeline"}`.
//! The driver makes its commands of what is here and of nothing else.

use super::{Refusal, Refused};
use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub collection: String,
    pub what: Asked,
}

/// Its values are extended JSON, still to be read as such.
#[derive(Clone, Debug, PartialEq)]
// There is one at a time, on its way to the driver.
#[allow(clippy::large_enum_variant)]
pub enum Asked {
    Find {
        filter: Map<String, Value>,
        projection: Map<String, Value>,
        sort: Map<String, Value>,
        skip: u64,
        limit: Option<u64>,
    },
    Pipeline(Vec<Value>),
}

/// The stages that only read; the ones with pipelines inside are looked into.
const STAGES: [&str; 28] = [
    "$match",
    "$project",
    "$addFields",
    "$set",
    "$unset",
    "$group",
    "$sort",
    "$limit",
    "$skip",
    "$unwind",
    "$lookup",
    "$graphLookup",
    "$unionWith",
    "$facet",
    "$bucket",
    "$bucketAuto",
    "$count",
    "$sortByCount",
    "$replaceRoot",
    "$replaceWith",
    "$sample",
    "$redact",
    "$geoNear",
    "$setWindowFields",
    "$densify",
    "$fill",
    "$search",
    "$vectorSearch",
];

/// What tells of the collection itself, before any other stage.
const FIRST: [&str; 2] = ["$collStats", "$indexStats"];

/// What runs code or writes, wherever it is.
const NEVER: [&str; 10] = [
    "$out",
    "$merge",
    "$where",
    "$function",
    "$accumulator",
    "$code",
    "$scope",
    "$eval",
    "$currentOp",
    "$changeStream",
];

fn form(said: impl Into<String>) -> Refused {
    Refused {
        why: Refusal::Form(said.into()),
        at: None,
    }
}

/// Reads the query, if it is one and it only reads.
pub fn ask(text: &str) -> Result<Ask, Refused> {
    if text.trim().is_empty() {
        return Err(Refused {
            why: Refusal::Empty,
            at: None,
        });
    }
    if let Some(as_query) = console(text) {
        return Err(Refused {
            why: Refusal::Console(as_query),
            at: Some(0),
        });
    }
    let whole: Value = serde_json::from_str(text).map_err(|error| {
        let line = text.split_inclusive('\n').take(error.line().max(1) - 1);
        let at = line.map(str::len).sum::<usize>() + error.column().saturating_sub(1);
        let at = floor(text, at);
        if let Some((from, so)) = as_json(text, at) {
            return Refused {
                why: Refusal::Json(so),
                at: Some(from),
            };
        }
        let said = error.to_string();
        // Its line and column are in the place.
        let said = said.split(" at line ").next().unwrap_or_default();
        Refused {
            why: Refusal::Form(said.into()),
            at: Some(at),
        }
    })?;
    let Value::Object(mut whole) = whole else {
        return Err(form("the query is an object with its \"collection\""));
    };
    let collection = match whole.shift_remove("collection") {
        Some(Value::String(name)) if !name.is_empty() => name,
        _ => return Err(form("\"collection\" is missing")),
    };
    never(&Value::Object(whole.clone()))?;
    let what = if let Some(pipeline) = whole.shift_remove("pipeline") {
        Asked::Pipeline(stages(pipeline)?)
    } else {
        let mut object = |key: &str| match whole.shift_remove(key) {
            None | Some(Value::Null) => Ok(Map::new()),
            Some(Value::Object(value)) => Ok(value),
            Some(_) => Err(form(format!("\"{key}\" is an object"))),
        };
        let (filter, projection, sort) =
            (object("filter")?, object("projection")?, object("sort")?);
        let mut number = |key: &str| match whole.shift_remove(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value
                .as_u64()
                .filter(|number| *number <= i64::MAX as u64)
                .map(Some)
                .ok_or_else(|| form(format!("\"{key}\" is a number, from 0"))),
        };
        Asked::Find {
            filter,
            projection,
            sort,
            skip: number("skip")?.unwrap_or(0),
            // For MongoDB a limit of nothing is none.
            limit: number("limit")?.filter(|limit| *limit > 0),
        }
    };
    if let Some(key) = whole.keys().next() {
        return Err(form(format!("\"{key}\" isn't of a query")));
    }
    Ok(Ask { collection, what })
}

/// What `mongosh` takes and JSON doesn't, when that is what is wrong at `at`:
/// a key without its quotes, a text in `'`, a date or an id as a call, or a
/// `/pattern/`. Where it begins, and how it is written here.
fn as_json(text: &str, at: usize) -> Option<(usize, String)> {
    let in_word = |one: char| one.is_alphanumeric() || "_$.".contains(one);
    let from = text[..at].trim_end_matches(in_word).len();
    let rest = &text[from..];
    let quoted = |text: &str| Value::from(text).to_string();
    if let Some(inside) = rest.strip_prefix('\'') {
        let end = inside.find('\'')?;
        return Some((from, quoted(&inside[..end])));
    }
    if let Some(inside) = rest.strip_prefix('/') {
        let (pattern, after) = inside.split_once('/')?;
        let options = after.split(|one: char| !one.is_ascii_lowercase()).next()?;
        let options = match options {
            "" => String::new(),
            options => format!(r#", "$options": {}"#, quoted(options)),
        };
        let so = format!(r#"{{"$regex": {}{options}}}"#, quoted(pattern));
        return Some((from, so));
    }
    let rest = rest.strip_prefix("new ").unwrap_or(rest).trim_start();
    let (word, after) = rest.split_at(rest.find(|one| !in_word(one))?);
    let after = after.trim_start();
    if !word.is_empty() && after.starts_with(':') {
        return Some((from, format!("{}:", quoted(word))));
    }
    let inside = after.strip_prefix('(')?.split(')').next()?;
    let inside = inside.trim().trim_matches(['"', '\'']);
    let (key, example) = match word {
        "ISODate" | "Date" => ("$date", "2026-01-31T00:00:00Z"),
        "ObjectId" | "ObjectID" => ("$oid", "65b2f0c0a1b2c3d4e5f60718"),
        "NumberLong" | "Long" => ("$numberLong", "1"),
        "NumberInt" | "Int32" => ("$numberInt", "1"),
        "NumberDecimal" | "Decimal128" => ("$numberDecimal", "1.5"),
        "UUID" => ("$uuid", "3b241101-e2bb-4255-8caf-4136c566a962"),
        _ => return None,
    };
    let day = key == "$date" && inside.len() == 10;
    let value = match inside {
        "" => example.to_string(),
        // It needs its hour too.
        inside if day => format!("{inside}T00:00:00Z"),
        inside => inside.to_string(),
    };
    Some((from, format!(r#"{{"{key}": {}}}"#, quoted(&value))))
}

/// Whether a text is an order of `mongosh`.
pub fn is_of_console(text: &str) -> bool {
    console(text).is_some()
}

/// What `mongosh` takes: `db.orders.find({})`, `show collections`. A query to
/// begin with, of the same collection.
fn console(text: &str) -> Option<String> {
    let text = text.trim();
    let begins = ["show ", "use ", "rs.", "sh."];
    let rest = match text.strip_prefix("db") {
        Some(rest) if rest.starts_with(['.', '[']) => rest,
        _ if begins.iter().any(|with| text.starts_with(with)) => "",
        _ => return None,
    };
    let quoted = rest
        .strip_prefix(".getCollection(")
        .or_else(|| rest.strip_prefix('['));
    let collection = match quoted {
        Some(quoted) => quoted.trim_start().chars().next().and_then(|quote| {
            let inside = quoted.trim_start().strip_prefix(['"', '\'', '`'])?;
            inside.split(quote).next()
        }),
        // All but what is asked of it.
        None => rest
            .split('(')
            .next()
            .and_then(|path| path.rsplit_once('.'))
            .and_then(|(name, _)| name.strip_prefix('.')),
    };
    let collection = collection
        .filter(|name| !name.is_empty())
        .unwrap_or("collection");
    Some(format!(
        r#"{{"collection": {}, "filter": {{}}}}"#,
        Value::from(collection)
    ))
}

fn floor(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn never(value: &Value) -> Result<(), Refused> {
    match value {
        Value::Object(all) => all.iter().try_for_each(|(key, value)| {
            if NEVER.iter().any(|never| key.eq_ignore_ascii_case(never)) {
                return Err(Refused {
                    why: Refusal::Operator(key.clone()),
                    at: None,
                });
            }
            never(value)
        }),
        Value::Array(all) => all.iter().try_for_each(never),
        _ => Ok(()),
    }
}

/// Each stage an object of one key of the list, and the pipelines inside too.
fn stages(pipeline: Value) -> Result<Vec<Value>, Refused> {
    let Value::Array(all) = pipeline else {
        return Err(form("\"pipeline\" is a list of stages"));
    };
    let first = all.first().and_then(Value::as_object);
    let tells = first
        .is_some_and(|first| first.len() == 1 && first.keys().all(|name| FIRST.contains(&&**name)));
    all.iter().skip(usize::from(tells)).try_for_each(stage)?;
    Ok(all)
}

fn stage(stage: &Value) -> Result<(), Refused> {
    let one = stage.as_object().filter(|stage| stage.len() == 1);
    let Some((name, what)) = one.and_then(|stage| stage.iter().next()) else {
        return Err(form("each stage is an object with one key"));
    };
    if !STAGES.contains(&&**name) {
        return Err(Refused {
            why: Refusal::Stage(name.chars().take(60).collect()),
            at: None,
        });
    }
    let inside = |pipeline: &Value| match pipeline {
        Value::Array(all) => all.iter().try_for_each(self::stage),
        _ => Err(form(format!("a pipeline of {name} is a list of stages"))),
    };
    match &**name {
        "$facet" => what
            .as_object()
            .ok_or_else(|| form("$facet is an object"))?
            .values()
            .try_for_each(inside),
        "$lookup" | "$unionWith" => match what.get("pipeline") {
            Some(pipeline) => inside(pipeline),
            None => Ok(()),
        },
        _ => Ok(()),
    }
}
