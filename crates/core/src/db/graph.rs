//! The tables of a database and how they point to each other: neighbours, the
//! way from one to another, which ones hang together, and what a search of the
//! diagram finds. Where each one goes is [`layout`]; the picture and the
//! Mermaid text, [`picture`].
//!
//! A table is its place in [`Catalog::tables`]. Everything here gives the same
//! for the same catalog.

use std::collections::{BTreeSet, HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use super::model::{Catalog, TableId, TableInfo, TableKind};
use crate::genui::style::Tint;

pub mod layout;
pub mod picture;
#[cfg(test)]
mod tests;

/// One foreign key, of one or several columns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relation {
    /// The table that has the key, and the one it points to.
    pub from: usize,
    pub to: usize,
    /// Each column with the one it points to.
    pub columns: Vec<(String, String)>,
    pub name: String,
    /// Whether several rows of `from` can point to the same one.
    pub many: bool,
    /// Whether a row of `from` can point to none.
    pub optional: bool,
    pub guessed: bool,
}

impl Relation {
    /// The other table of the two.
    pub fn other(&self, table: usize) -> usize {
        if self.from == table {
            self.to
        } else {
            self.from
        }
    }
}

/// The shortest way between two tables: `relations[i]` joins `tables[i]` and
/// `tables[i + 1]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Way {
    pub tables: Vec<usize>,
    pub relations: Vec<usize>,
}

/// What a search of the diagram found: a table, or a column of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub table: usize,
    pub column: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub relations: Vec<Relation>,
    /// The relations of each table, those that point to it too.
    pub of: Vec<Vec<usize>>,
    /// By name; one, perhaps without a name, when the engine has none.
    pub schemas: Vec<String>,
    /// Each table's, in `schemas`.
    pub schema: Vec<usize>,
}

impl Graph {
    /// A key to a table that isn't in the catalog (another database, or no
    /// permission to see it) is left out.
    pub fn new(catalog: &Catalog) -> Self {
        let tables = &catalog.tables;
        let index: HashMap<&TableId, usize> =
            tables.iter().enumerate().map(|(i, t)| (&t.id, i)).collect();
        // SQLite takes a table's name in any case.
        let folded: HashMap<(String, String), usize> = tables
            .iter()
            .enumerate()
            .rev()
            .map(|(i, t)| (folded(&t.id), i))
            .collect();
        let mut relations: Vec<Relation> = Vec::new();
        for (from, table) in tables.iter().enumerate() {
            let first = relations.len();
            for key in &table.foreign {
                let to = index
                    .get(&key.to)
                    .or_else(|| folded.get(&self::folded(&key.to)));
                let Some(&to) = to else { continue };
                // Without them, it is to the primary key.
                let targets = match key.to_columns.is_empty() {
                    true => &tables[to].primary,
                    false => &key.to_columns,
                };
                let target = |i: usize| targets.get(i).cloned().unwrap_or_default();
                let columns: Vec<(String, String)> = key
                    .columns
                    .iter()
                    .enumerate()
                    .map(|(i, column)| (column.clone(), target(i)))
                    .collect();
                let known = relations[first..]
                    .iter()
                    .any(|r| r.to == to && r.columns == columns);
                if known {
                    continue;
                }
                relations.push(Relation {
                    from,
                    to,
                    many: !one_each(table, &key.columns),
                    optional: key.columns.iter().any(|name| {
                        let field = table.fields.iter().find(|field| field.name == *name);
                        field.is_none_or(|field| field.nullable)
                    }),
                    columns,
                    name: key.name.clone(),
                    guessed: key.guessed,
                });
            }
        }
        let mut of = vec![Vec::new(); tables.len()];
        for (i, relation) in relations.iter().enumerate() {
            of[relation.from].push(i);
            if relation.to != relation.from {
                of[relation.to].push(i);
            }
        }
        let schemas: BTreeSet<&String> = tables.iter().map(|t| &t.id.schema).collect();
        let schemas: Vec<String> = schemas.into_iter().cloned().collect();
        let schema = tables
            .iter()
            .map(|t| schemas.binary_search(&t.id.schema).unwrap_or_default())
            .collect();
        Self {
            relations,
            of,
            schemas,
            schema,
        }
    }

    pub fn several_schemas(&self) -> bool {
        self.schemas.len() > 1
    }

    /// The tables at `steps` relations at most from `table`, the nearest
    /// first and itself before all.
    pub fn neighbours(&self, table: usize, steps: usize) -> Vec<usize> {
        let far = self.distances(table);
        let mut near: Vec<usize> = (0..far.len())
            .filter(|&t| far[t].is_some_and(|far| far <= steps))
            .collect();
        near.sort_by_key(|&t| (far[t], t));
        near
    }

    /// How many relations each table is from `table`; none when nothing leads
    /// there.
    fn distances(&self, table: usize) -> Vec<Option<usize>> {
        let mut far = vec![None; self.of.len()];
        let Some(start) = far.get_mut(table) else {
            return far;
        };
        *start = Some(0);
        let mut queue = VecDeque::from([table]);
        while let Some(at) = queue.pop_front() {
            let next = far[at].map(|far| far + 1);
            for &relation in &self.of[at] {
                let other = self.relations[relation].other(at);
                if far[other].is_none() {
                    far[other] = next;
                    queue.push_back(other);
                }
            }
        }
        far
    }

    /// The shortest way from one table to another, whoever has the keys; of
    /// two as short, the one with fewer guesses.
    pub fn way(&self, from: usize, to: usize) -> Option<Way> {
        if from >= self.of.len() || to >= self.of.len() {
            return None;
        }
        let left = self.distances(to);
        let steps = left[from]?;
        // The fewest guesses from each table on, the nearest to the end first.
        let mut order: Vec<usize> = (0..left.len())
            .filter(|&t| left[t].is_some_and(|left| left <= steps))
            .collect();
        order.sort_by_key(|&t| left[t]);
        let mut best: Vec<(usize, Option<usize>)> = vec![(usize::MAX, None); left.len()];
        best[to] = (0, None);
        for &at in &order {
            for &relation in &self.of[at] {
                let r = &self.relations[relation];
                let next = r.other(at);
                if left[next].map(|left| left + 1) != left[at] || best[next].0 == usize::MAX {
                    continue;
                }
                let guesses = best[next].0 + usize::from(r.guessed);
                if guesses < best[at].0 {
                    best[at] = (guesses, Some(relation));
                }
            }
        }
        let mut way = Way {
            tables: vec![from],
            relations: Vec::new(),
        };
        let mut at = from;
        while let Some(relation) = best[at].1 {
            at = self.relations[relation].other(at);
            way.relations.push(relation);
            way.tables.push(at);
        }
        Some(way)
    }

    /// The tables of `only` that hang together through relations among them,
    /// each group apart, the biggest first; those alone are at the end.
    pub fn parts(&self, only: &[usize]) -> Vec<Vec<usize>> {
        let mut left = vec![false; self.of.len()];
        for &table in only {
            left[table] = true;
        }
        let mut parts = Vec::new();
        for &first in only {
            if !std::mem::take(&mut left[first]) {
                continue;
            }
            let mut part = vec![first];
            let mut at = 0;
            while let Some(&table) = part.get(at) {
                at += 1;
                for &relation in &self.of[table] {
                    let other = self.relations[relation].other(table);
                    if std::mem::take(&mut left[other]) {
                        part.push(other);
                    }
                }
            }
            part.sort_unstable();
            parts.push(part);
        }
        parts.sort_by_key(|part| (usize::MAX - part.len(), part[0]));
        parts
    }

    /// The columns a table can't go without in the diagram: its primary key,
    /// those that point to another table and those that others point to.
    pub fn keys<'a>(&'a self, catalog: &'a Catalog, table: usize) -> BTreeSet<&'a String> {
        let mut keys: BTreeSet<&String> = catalog.tables[table].primary.iter().collect();
        for &relation in &self.of[table] {
            let r = &self.relations[relation];
            if r.from == table {
                keys.extend(r.columns.iter().map(|c| &c.0));
            }
            if r.to == table {
                keys.extend(r.columns.iter().map(|c| &c.1));
            }
        }
        keys
    }

    /// A table's color: its schema's when there are several, else its kind's.
    pub fn tint(&self, catalog: &Catalog, table: usize) -> Tint {
        if self.several_schemas() {
            return schema_tint(self.schema[table]);
        }
        match catalog.tables[table].kind {
            TableKind::Table => Tint::Blue,
            TableKind::View => Tint::Purple,
            TableKind::Collection => Tint::Green,
        }
    }
}

/// The color of the schema at `ix` of [`Graph::schemas`].
pub fn schema_tint(ix: usize) -> Tint {
    Tint::cycle(ix)
}

fn folded(id: &TableId) -> (String, String) {
    (id.schema.to_lowercase(), id.name.to_lowercase())
}

/// Whether two rows of `table` can't have the same `columns`.
fn one_each(table: &TableInfo, columns: &[String]) -> bool {
    let within = |key: &[String]| !key.is_empty() && key.iter().all(|c| columns.contains(c));
    let mut unique = table.indexes.iter().filter(|index| index.unique);
    within(&table.primary) || unique.any(|index| within(&index.columns))
}

/// The tables and columns `query` finds, best first: a table's own name, then
/// its columns. Every table, in their order, without one. A point goes
/// between a schema and a table, or a table and a column.
pub fn find(catalog: &Catalog, query: &str) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<(u8, usize, usize, Option<usize>)> = Vec::new();
    for (table, info) in catalog.tables.iter().enumerate() {
        if query.is_empty() {
            found.push((0, 0, table, None));
            continue;
        }
        let name = info.id.name.to_lowercase();
        let whole = format!("{}.{name}", info.id.schema.to_lowercase());
        let rank = rank(&name, &query).or_else(|| {
            let dotted = query.contains('.') && whole.contains(&query);
            dotted.then_some(1)
        });
        if let Some(rank) = rank {
            found.push((rank, name.len(), table, None));
        }
        // `orders.user` is a column of a table.
        let of = query
            .rsplit_once('.')
            .filter(|(of, _)| name == *of || whole == *of || (!of.is_empty() && name.contains(of)));
        let wanted = of.map_or(query.as_str(), |(_, column)| column);
        for (ix, field) in info.fields.iter().enumerate() {
            let column = field.name.to_lowercase();
            if let Some(rank) = self::rank(&column, wanted) {
                found.push((rank + 3, column.len(), table, Some(ix)));
            }
        }
    }
    found.sort_unstable();
    found
        .into_iter()
        .map(|(_, _, table, column)| Hit { table, column })
        .collect()
}

/// How well `name` answers `query`: the same, its beginning, or a part.
fn rank(name: &str, query: &str) -> Option<u8> {
    if name == query {
        Some(0)
    } else if name.starts_with(query) {
        Some(1)
    } else {
        name.contains(query).then_some(2)
    }
}

/// Where the user left a table (the layout's units).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub table: TableId,
    pub x: f32,
    pub y: f32,
}

/// What is kept of a diagram after a restart, by the tables' names: one that
/// isn't there any more is of no use, and does no harm.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagramState {
    /// Whether the tables show all their columns, or only their keys; none
    /// until the user says it.
    pub whole: Option<bool>,
    /// The ones that go the other way.
    pub turned: BTreeSet<TableId>,
    /// The ones moved by hand.
    pub places: Vec<Place>,
    /// The schemas not shown.
    pub hidden: BTreeSet<String>,
}

/// With more tables than these, they show only their keys at first.
pub const WHOLE_UP_TO: usize = 40;

impl DiagramState {
    /// Whether the tables show all their columns, but for the turned ones.
    pub fn all_whole(&self, catalog: &Catalog) -> bool {
        self.whole.unwrap_or(catalog.tables.len() <= WHOLE_UP_TO)
    }

    pub fn is_whole(&self, catalog: &Catalog, table: &TableId) -> bool {
        self.all_whole(catalog) != self.turned.contains(table)
    }
}
