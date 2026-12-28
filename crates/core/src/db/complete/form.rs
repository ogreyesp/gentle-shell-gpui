//! Mongo's form: `{"collection", "filter", "projection", "sort", "limit"}`
//! or `{"collection", "pipeline"}`.

use std::ops::Range;

use super::cut::{Kind, Piece};
use super::{Completion, Suggestion, What};
use crate::db::model::Catalog;

const KEYS: &[&str] = &[
    "collection",
    "filter",
    "projection",
    "sort",
    "limit",
    "pipeline",
];
/// Only the ones that read.
const STAGES: &[&str] = &[
    "$match",
    "$group",
    "$sort",
    "$limit",
    "$skip",
    "$project",
    "$unwind",
    "$lookup",
    "$count",
    "$addFields",
    "$set",
    "$unset",
    "$facet",
    "$bucket",
    "$sortByCount",
    "$replaceRoot",
    "$sample",
];
const TESTS: &[&str] = &[
    "$eq",
    "$ne",
    "$gt",
    "$gte",
    "$lt",
    "$lte",
    "$in",
    "$nin",
    "$exists",
    "$type",
    "$regex",
    "$options",
    "$and",
    "$or",
    "$nor",
    "$not",
    "$all",
    "$size",
    "$elemMatch",
];
const WORKED: &[&str] = &[
    "$sum",
    "$avg",
    "$min",
    "$max",
    "$first",
    "$last",
    "$push",
    "$addToSet",
];

/// Each object of the text, and where the cursor is still in it.
pub fn objects(text: &str, pieces: &[Piece<'_>]) -> (Vec<Range<usize>>, Vec<usize>) {
    let mut parts: Vec<Range<usize>> = Vec::new();
    let (mut deep, mut from) = (0usize, None);
    for piece in pieces {
        if piece.is("{") {
            deep += 1;
            from.get_or_insert(piece.at);
        } else if piece.is("}") {
            deep = deep.saturating_sub(1);
            if deep == 0
                && let Some(from) = from.take()
            {
                parts.push(from..piece.end());
            }
        }
    }
    let whole = text.trim_end().len();
    match from {
        Some(from) => parts.push(from..whole),
        // Whoever runs it says what is wrong with it.
        None if parts.is_empty() && whole > 0 => {
            parts.push(whole - text.trim().len()..whole);
        }
        None => {}
    }
    let ends = parts.iter().map(|part| part.end).collect();
    (parts, ends)
}

/// The text between the quotes.
fn inside(piece: &Piece<'_>) -> String {
    let whole = piece.text.trim_start_matches('"');
    let whole = match piece.closed {
        true => whole.strip_suffix('"').unwrap_or(whole),
        false => whole,
    };
    whole.replace("\\\"", "\"").replace("\\\\", "\\")
}

fn written(names: &[&str], what: What) -> Vec<Suggestion> {
    let one = |name: &&str| Suggestion {
        label: name.to_string(),
        insert: serde_json::Value::from(*name)
            .to_string()
            .trim_matches('"')
            .to_string(),
        what,
        detail: None,
    };
    names.iter().map(one).collect()
}

pub fn complete(catalog: &Catalog, text: &str, pieces: &[Piece<'_>], cursor: usize) -> Completion {
    // Only between quotes, where all its names are.
    let own = |piece: &&Piece<'_>| {
        let end = if piece.closed {
            piece.end() - 1
        } else {
            piece.end()
        };
        piece.kind == Kind::Text && piece.at < cursor && cursor <= end
    };
    let Some(at) = pieces.iter().position(|piece| own(&piece)) else {
        return Completion::none(cursor);
    };
    let piece = &pieces[at];
    let typed = &text[piece.at + 1..cursor];
    let end = if piece.closed {
        piece.end() - 1
    } else {
        cursor
    };
    let range = piece.at + 1..end;

    // The keys that lead to it; none for an item of a list.
    let mut path: Vec<Option<String>> = Vec::new();
    let mut key = None;
    for (ix, piece) in pieces[..at].iter().enumerate() {
        if piece.is("{") || piece.is("[") {
            path.push(key.take());
        } else if piece.is("}") || piece.is("]") {
            path.pop();
            key = None;
        } else if piece.is(",") {
            key = None;
        } else if piece.kind == Kind::Text && pieces[ix + 1].is(":") {
            key = Some(inside(piece));
        }
    }
    let object = objects(text, pieces).0;
    let object = object.into_iter().find(|part| part.contains(&piece.at));
    let is_value = at > 0 && pieces[at - 1].is(":");
    let own = |one: &Piece<'_>| object.as_ref().is_some_and(|part| part.contains(&one.at));
    let collection = pieces.windows(3).find_map(|three| {
        let named = own(&three[0]) && three[0].kind == Kind::Text && three[1].is(":");
        (named && inside(&three[0]) == "collection").then(|| inside(&three[2]))
    });
    let fields = || -> Vec<&str> {
        let table = catalog
            .tables
            .iter()
            .find(|table| Some(&table.id.name) == collection.as_ref());
        let fields = table.map(|table| table.fields.iter().map(|field| field.name.as_str()));
        fields.into_iter().flatten().collect()
    };
    let deep = path.len();
    let in_pipeline = path
        .get(1)
        .is_some_and(|key| key.as_deref() == Some("pipeline"));
    let items = if is_value {
        if deep == 1 && key.as_deref() == Some("collection") {
            let names: Vec<&str> = catalog
                .tables
                .iter()
                .map(|table| table.id.name.as_str())
                .collect();
            written(&names, What::Table)
        } else if typed.starts_with('$') && in_pipeline {
            let fields: Vec<String> = fields().iter().map(|name| format!("${name}")).collect();
            let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
            written(&fields, What::Column)
        } else {
            Vec::new()
        }
    } else if deep == 1 {
        written(KEYS, What::Word)
    } else if in_pipeline && deep == 3 {
        written(STAGES, What::Word)
    } else {
        let mut items = written(&fields(), What::Column);
        items.extend(written(TESTS, What::Word));
        if in_pipeline {
            items.extend(written(WORKED, What::Word));
        }
        items
    };
    let begins = typed.to_lowercase();
    let fits = |item: &Suggestion| item.label.to_lowercase().starts_with(&begins);
    Completion {
        range,
        items: items.into_iter().filter(fits).collect(),
        by_itself: true,
    }
}
