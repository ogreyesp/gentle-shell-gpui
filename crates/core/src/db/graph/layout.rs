//! Where each table goes and which way each relation takes.
//!
//! Tables stand in columns, all of them over the whole diagram: between two
//! columns there is always a free lane, and between two tables of a column a
//! gap. A relation only goes by lanes and gaps, so it never goes over a table,
//! and each one that turns in a lane has a track of its own there; only those
//! that point to the same table by the same side share it, as branches of one
//! trunk. Lanes and gaps are as wide as what goes by them needs.
//!
//! Who stands beside whom ([`place`]) is decided once: the tables that hang
//! together, by the layered layout of the surfaces' data model or, when that
//! would be a tower, by pulling the related ones near each other; then the
//! parts, and the schemas, side by side. Folding a table only stacks its
//! columns again ([`Layout::new`]), and one moved by hand moves no other.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::{Graph, Relation};
use crate::db::model::Catalog;
use crate::genui::diagram::{Diagram, Direction, Edge, EdgeStyle, Node, NodeKind};
use crate::genui::layout::{self as layered, GROUP_HEADER, GROUP_PAD, Point, Rect};

pub use crate::genui::erd::{COLUMN_ROW, HEADER};

pub const CARD_W: f32 = 248.;
/// Under a card's last row.
const FOOT: f32 = 8.;
/// Between two tables of a column, two parts and two schemas; a line more by
/// each relation that goes there.
const STACK_GAP: f32 = 40.;
const PART_GAP: f32 = 64.;
const SCHEMA_GAP: f32 = 56.;
/// The narrowest lane, and what is left at each side of it for the ends of
/// the relations.
const LANE: f32 = 112.;
pub const REACH: f32 = 40.;
/// Between two tracks of a lane, and two of a gap.
const TRACK: f32 = 9.;
/// How far from the middle of its row a relation leaves by each side.
const ASIDE: f32 = 3.;
/// The same, where some leave and others arrive.
const APART: f32 = 7.;
/// What a line in a gap keeps from the tables.
const CLEAR: f32 = 12.;
/// How wide a diagram is for its height, as a screen.
const SHAPE: f32 = 1.5;
/// With more tables than these the layered layout is a tower.
const LAYERED_UP_TO: usize = 60;

/// The rows a card shows: some of its fields, and how many it leaves out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub fields: Vec<usize>,
    pub more: usize,
}

impl Shown {
    fn count(&self) -> usize {
        self.fields.len() + usize::from(self.more > 0)
    }

    pub fn height(&self) -> f32 {
        HEADER + self.count() as f32 * COLUMN_ROW + FOOT
    }
}

/// What each card of the catalog shows, by its table.
#[derive(Clone, Debug)]
pub struct Rows {
    shown: Vec<Shown>,
    /// The fields each relation starts and ends at.
    ends: Vec<(Option<usize>, Option<usize>)>,
}

impl Rows {
    /// All the columns of the tables that are `whole`, only the keys of the
    /// others: the primary one, those that point to another table and those
    /// that others point to.
    pub fn new(catalog: &Catalog, graph: &Graph, whole: impl Fn(usize) -> bool) -> Self {
        let field = |table: usize, name: Option<&String>| {
            let fields = &catalog.tables[table].fields;
            fields.iter().position(|field| Some(&field.name) == name)
        };
        let shown = catalog.tables.iter().enumerate().map(|(table, info)| {
            if whole(table) {
                return Shown {
                    fields: (0..info.fields.len()).collect(),
                    more: 0,
                };
            }
            let keys = graph.keys(catalog, table);
            let fields = info.fields.iter().enumerate();
            let fields: Vec<usize> = fields
                .filter(|(_, field)| keys.contains(&field.name))
                .map(|(ix, _)| ix)
                .collect();
            Shown {
                more: info.fields.len() - fields.len(),
                fields,
            }
        });
        let ends = graph.relations.iter().map(|r| {
            let first = r.columns.first();
            (
                field(r.from, first.map(|c| &c.0)),
                field(r.to, first.map(|c| &c.1)),
            )
        });
        Self {
            shown: shown.collect(),
            ends: ends.collect(),
        }
    }
}

// ── Who stands beside whom ─────────────────────────────────────────────────

/// Tables in neighbouring columns, from the first one it has.
#[derive(Clone, Debug, PartialEq)]
struct Block {
    at: usize,
    columns: Vec<Vec<usize>>,
}

/// A schema's blocks, or all of them when there is one.
#[derive(Clone, Debug, PartialEq)]
struct Area {
    schema: Option<usize>,
    at: usize,
    width: usize,
    blocks: Vec<Block>,
}

/// Which column each table is in, and after which.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    areas: Vec<Area>,
}

/// Place `only`, whose cards are as tall as `rows` says.
pub fn place(graph: &Graph, only: &[usize], rows: &Rows) -> Placement {
    let height = |table: usize| rows.shown[table].height();
    let schemas: BTreeSet<usize> = only.iter().map(|&t| graph.schema[t]).collect();
    let boxed = graph.several_schemas() && !schemas.is_empty();
    let mut areas: Vec<(Area, f32)> = Vec::new();
    for schema in schemas {
        let own: Vec<usize> = only
            .iter()
            .copied()
            .filter(|&t| graph.schema[t] == schema)
            .collect();
        let mut blocks: Vec<Vec<Vec<usize>>> = Vec::new();
        let mut alone: Vec<usize> = Vec::new();
        for part in graph.parts(&own) {
            match part[..] {
                [table] => alone.push(table),
                _ => blocks.push(columns_of(graph, &part, &height)),
            }
        }
        let mut sizes: Vec<(usize, f32)> = blocks
            .iter()
            .map(|columns| (columns.len(), tallest(columns, &height)))
            .collect();
        if !alone.is_empty() {
            // As a screen, or as wide as the rest: what makes it seen bigger.
            let widest = sizes.iter().map(|size| size.0).max();
            let grids = [None, widest].map(|width| grid(&alone, width, &height));
            let whole = |grid: &Vec<Vec<usize>>| {
                let all: Vec<_> = sizes
                    .iter()
                    .copied()
                    .chain([(grid.len(), tallest(grid, &height))])
                    .collect();
                let (_, width, tall) = pack(&all, PART_GAP);
                seen(width, tall)
            };
            let [square, wide] = grids;
            let best = if whole(&wide) < whole(&square) {
                wide
            } else {
                square
            };
            sizes.push((best.len(), tallest(&best, &height)));
            blocks.push(best);
        }
        let (at, width, tall) = pack(&sizes, PART_GAP);
        let blocks = at
            .into_iter()
            .zip(blocks)
            .map(|(at, columns)| Block { at, columns })
            .collect();
        let area = Area {
            schema: boxed.then_some(schema),
            at: 0,
            width,
            blocks,
        };
        areas.push((area, tall + heading(only.len()) + 2. * GROUP_PAD));
    }
    // The biggest first; the sort keeps the others by name.
    areas.sort_by(|a, b| (b.0.width as f32 * b.1).total_cmp(&(a.0.width as f32 * a.1)));
    let sizes: Vec<(usize, f32)> = areas.iter().map(|(a, tall)| (a.width, *tall)).collect();
    let (at, ..) = pack(&sizes, SCHEMA_GAP);
    let areas = at
        .into_iter()
        .zip(areas)
        .map(|(at, (area, _))| Area { at, ..area })
        .collect();
    Placement { areas }
}

/// The room for a schema's name over its tables: more with many tables, which
/// are seen from further.
fn heading(tables: usize) -> f32 {
    GROUP_HEADER * (tables as f32 / 80.).clamp(1., 4.)
}

/// `only`, those near `table`: it in the middle, what it points to before it
/// and what points to it after, further by each step.
pub fn place_around(graph: &Graph, table: usize, only: &[usize], rows: &Rows) -> Placement {
    let mut column: HashMap<usize, i32> = HashMap::from([(table, 0)]);
    let mut order = vec![table];
    let mut at = 0;
    while let Some(&from) = order.get(at) {
        at += 1;
        for &relation in &graph.of[from] {
            let r = &graph.relations[relation];
            let other = r.other(from);
            if !only.contains(&other) || column.contains_key(&other) {
                continue;
            }
            // Further out by the side it is on.
            let step = match column[&from].signum() {
                0 if r.from == from => -1,
                0 => 1,
                side => side,
            };
            column.insert(other, column[&from] + step);
            order.push(other);
        }
    }
    let first = column.values().min().copied().unwrap_or(0);
    let last = column.values().max().copied().unwrap_or(0);
    // As tall as a screen for all of them, in several columns if needed.
    let height = |table: usize| rows.shown[table].height() + STACK_GAP;
    let all: f32 = order.iter().map(|&t| height(t)).sum();
    let limit = (all * (CARD_W + LANE) / SHAPE).sqrt().max(height(table));
    let mut columns: Vec<Vec<usize>> = Vec::new();
    for at in first..=last {
        let own: Vec<usize> = order.iter().copied().filter(|t| column[t] == at).collect();
        let tall: f32 = own.iter().map(|&t| height(t)).sum();
        let count = (tall / limit).ceil().max(1.) as usize;
        let each = own.len().div_ceil(count).max(1);
        let parts = own.chunks(each).map(<[usize]>::to_vec);
        // The first ones nearer to the middle.
        match at < 0 {
            true => columns.extend(parts.rev()),
            false => columns.extend(parts),
        }
    }
    in_columns(columns)
}

/// The tables of a way, one after another.
pub fn place_along(tables: &[usize]) -> Placement {
    in_columns(tables.iter().map(|&table| vec![table]).collect())
}

/// As given, with no boxes for the schemas: they are mixed.
fn in_columns(columns: Vec<Vec<usize>>) -> Placement {
    let area = Area {
        schema: None,
        at: 0,
        width: columns.len(),
        blocks: vec![Block { at: 0, columns }],
    };
    Placement { areas: vec![area] }
}

fn tallest(columns: &[Vec<usize>], height: &dyn Fn(usize) -> f32) -> f32 {
    let tall = |column: &Vec<usize>| {
        let cards: f32 = column.iter().map(|&t| height(t) + STACK_GAP).sum();
        cards - STACK_GAP
    };
    columns.iter().map(tall).fold(0., f32::max)
}

/// How far from the shape of a screen `width` columns and `tall` are: the
/// side that decides how small it is seen.
fn seen(width: usize, tall: f32) -> f32 {
    (width as f32 * (CARD_W + LANE) / SHAPE).max(tall)
}

/// The first column of each box of `sizes` (columns and height), put one
/// after another as high as each one fits, and what they take together.
fn pack(sizes: &[(usize, f32)], gap: f32) -> (Vec<usize>, usize, f32) {
    let widest = sizes.iter().map(|s| s.0).max().unwrap_or(0);
    let all: usize = sizes.iter().map(|s| s.0).sum();
    let mut best: Option<(f32, Vec<usize>, usize, f32)> = None;
    for limit in widest..=all.min(widest + 40) {
        let mut top = vec![0_f32; limit];
        let mut places = Vec::with_capacity(sizes.len());
        let mut tall = 0_f32;
        for &(width, height) in sizes {
            let level = |at: usize| top[at..at + width].iter().copied().fold(0., f32::max);
            let at = (0..=limit - width)
                .min_by(|&a, &b| level(a).total_cmp(&level(b)))
                .unwrap_or(0);
            let bottom = level(at) + height;
            tall = tall.max(bottom);
            top[at..at + width].fill(bottom + gap);
            places.push(at);
        }
        let seen = seen(limit, tall);
        if best.as_ref().is_none_or(|best| seen < best.0) {
            best = Some((seen, places, limit, tall));
        }
    }
    best.map_or_else(Default::default, |(_, places, width, tall)| {
        (places, width, tall)
    })
}

/// Those with no relations: by name, each one under the shortest of `width`
/// columns, or of as many as make it the shape of a screen.
fn grid(tables: &[usize], width: Option<usize>, height: &dyn Fn(usize) -> f32) -> Vec<Vec<usize>> {
    let all: f32 = tables.iter().map(|&t| height(t) + STACK_GAP).sum();
    let square = (SHAPE * all / (CARD_W + LANE)).sqrt().round() as usize;
    let count = width.unwrap_or(square);
    let mut columns = vec![Vec::new(); count.clamp(1, tables.len().max(1))];
    let mut tops = vec![0_f32; columns.len()];
    for &table in tables {
        let at = (0..tops.len()).min_by(|&a, &b| tops[a].total_cmp(&tops[b]));
        let at = at.unwrap_or(0);
        columns[at].push(table);
        tops[at] += height(table) + STACK_GAP;
    }
    columns
}

/// The columns of tables that hang together, the better of two ways: where
/// the relations are shorter, and it is seen bigger.
fn columns_of(graph: &Graph, part: &[usize], height: &dyn Fn(usize) -> f32) -> Vec<Vec<usize>> {
    let index: HashMap<usize, usize> = part.iter().enumerate().map(|(i, &t)| (t, i)).collect();
    let edges: BTreeSet<(usize, usize)> = part
        .iter()
        .flat_map(|t| &graph.of[*t])
        .filter_map(|&r| {
            let Relation { from, to, .. } = graph.relations[r];
            (from != to).then_some((*index.get(&to)?, *index.get(&from)?))
        })
        .collect();
    let edges: Vec<(usize, usize)> = edges.into_iter().collect();
    let heights: Vec<f32> = part.iter().map(|&t| height(t)).collect();
    let pulled = pulled(&edges, &heights);
    let columns = match part.len() <= LAYERED_UP_TO {
        true => {
            let layered = by_layers(part.len(), &edges);
            let score = |columns: &Vec<Vec<usize>>| {
                let tall = tallest(columns, &|i| heights[i]);
                let spots = Spots::new(columns, &heights);
                let long: f32 = edges.iter().map(|&(a, b)| spots.length(a, b)).sum();
                long / edges.len().max(1) as f32 + seen(columns.len(), tall)
            };
            match score(&layered) <= score(&pulled) {
                true => layered,
                false => pulled,
            }
        }
        false => pulled,
    };
    let table = |column: Vec<usize>| column.into_iter().map(|i| part[i]).collect();
    columns.into_iter().map(table).collect()
}

/// A column for each rank of the surfaces' layered layout: the ones pointed
/// to before the ones that point to them.
fn by_layers(count: usize, edges: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let name = |i: usize| i.to_string();
    let diagram = Diagram {
        nodes: (0..count)
            .map(|i| Node::new(name(i), String::new(), NodeKind::Database))
            .collect(),
        edges: edges
            .iter()
            .enumerate()
            .map(|(i, &(from, to))| Edge {
                id: name(i),
                from: name(from),
                to: name(to),
                label: None,
                style: EdgeStyle::Sync,
                color: None,
            })
            .collect(),
        groups: Vec::new(),
        direction: Direction::LeftRight,
    };
    let laid = layered::layout(&diagram);
    let ranks = laid.ranks.iter().max().map_or(0, |last| last + 1);
    let mut columns = vec![Vec::new(); ranks];
    for (i, &rank) in laid.ranks.iter().enumerate() {
        columns[rank].push(i);
    }
    for column in &mut columns {
        column.sort_by(|&a: &usize, &b| laid.nodes[a].y.total_cmp(&laid.nodes[b].y));
    }
    columns
}

/// Where the tables of some columns are, to say how long a relation would be.
struct Spots {
    column: Vec<usize>,
    middle: Vec<f32>,
}

impl Spots {
    fn new(columns: &[Vec<usize>], heights: &[f32]) -> Self {
        let mut spots = Self {
            column: vec![0; heights.len()],
            middle: vec![0.; heights.len()],
        };
        for (c, column) in columns.iter().enumerate() {
            for &i in column {
                spots.column[i] = c;
            }
            spots.stack(column, heights);
        }
        spots
    }

    /// The tables of one column, one under another around the middle line.
    fn stack(&mut self, column: &[usize], heights: &[f32]) {
        let all: f32 = column.iter().map(|&i| heights[i] + STACK_GAP).sum();
        let mut y = -all / 2.;
        for &i in column {
            self.middle[i] = y + heights[i] / 2.;
            y += heights[i] + STACK_GAP;
        }
    }

    fn length(&self, a: usize, b: usize) -> f32 {
        let across = self.column[a].abs_diff(self.column[b]) as f32;
        // In the same column it goes out and back in.
        across.max(0.5) * (CARD_W + LANE) + (self.middle[a] - self.middle[b]).abs()
    }
}

/// Tables pulled by their relations and pushed by the rest, put in columns of
/// about the same height, and then changed of place while that makes the
/// relations shorter.
fn pulled(edges: &[(usize, usize)], heights: &[f32]) -> Vec<Vec<usize>> {
    let count = heights.len();
    let mut near: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(a, b) in edges {
        near[a].push(b);
        near[b].push(a);
    }
    let spots = pull(edges, &near);
    let all: f32 = heights.iter().map(|h| h + STACK_GAP).sum();
    let wanted = (SHAPE * all / (CARD_W + LANE)).sqrt().round() as usize;
    let mut best: Option<(f32, Vec<Vec<usize>>)> = None;
    for wanted in [wanted, wanted + 1] {
        let wanted = wanted.clamp(1, count);
        let mut order: Vec<usize> = (0..count).collect();
        order.sort_by(|&a, &b| spots[a].0.total_cmp(&spots[b].0).then(a.cmp(&b)));
        let mut columns: Vec<Vec<usize>> = vec![Vec::new(); wanted];
        let mut done = 0.;
        for i in order {
            let middle = done + (heights[i] + STACK_GAP) / 2.;
            let at = (middle / all * wanted as f32) as usize;
            columns[at.min(wanted - 1)].push(i);
            done += heights[i] + STACK_GAP;
        }
        columns.retain(|column| !column.is_empty());
        for column in &mut columns {
            column.sort_by(|&a, &b| spots[a].1.total_cmp(&spots[b].1).then(a.cmp(&b)));
        }
        let long = settle(&mut columns, &near, heights);
        let tall = tallest(&columns, &|i| heights[i]);
        let score = long / edges.len().max(1) as f32 + seen(columns.len(), tall);
        if best.as_ref().is_none_or(|best| score < best.0) {
            best = Some((score, columns));
        }
    }
    best.map(|(_, columns)| columns).unwrap_or_default()
}

/// Fruchterman and Reingold's forces, in units of the distance two related
/// tables want, wider than tall.
fn pull(edges: &[(usize, usize)], near: &[Vec<usize>]) -> Vec<(f32, f32)> {
    let count = near.len();
    // From the most related one outwards, each next to who brought it.
    let first = (0..count).max_by_key(|&i| (near[i].len(), usize::MAX - i));
    let mut order: Vec<usize> = first.into_iter().collect();
    let mut known = vec![false; count];
    known[order.first().copied().unwrap_or(0)] = true;
    let mut at = 0;
    while let Some(&i) = order.get(at) {
        at += 1;
        for &other in &near[i] {
            if !std::mem::replace(&mut known[other], true) {
                order.push(other);
            }
        }
    }
    let mut spots = vec![(0_f32, 0_f32); count];
    for (turn, &i) in order.iter().enumerate() {
        // The sunflower's seeds.
        let (far, angle) = ((turn as f32 + 0.5).sqrt(), turn as f32 * 2.399_963);
        spots[i] = (far * angle.cos(), far * angle.sin());
    }
    let rounds = if count > 500 { 60 } else { 140 };
    let mut heat = (count as f32).sqrt() / 4.;
    let cool = (0.02_f32 / heat.max(0.03)).powf(1. / rounds as f32);
    let mut push = vec![(0_f32, 0_f32); count];
    for _ in 0..rounds {
        push.fill((0., 0.));
        for i in 0..count {
            let (x, y) = spots[i];
            let mut sum = (0., 0.);
            for (other, spot) in spots.iter().enumerate().skip(i + 1) {
                let (dx, dy) = (x - spot.0, y - spot.1);
                let near = 1. / (dx * dx + dy * dy).max(0.01);
                let (dx, dy) = (dx * near, dy * near);
                sum.0 += dx;
                sum.1 += dy;
                push[other].0 -= dx;
                push[other].1 -= dy;
            }
            push[i].0 += sum.0;
            push[i].1 += sum.1;
        }
        for &(a, b) in edges {
            let (dx, dy) = (spots[a].0 - spots[b].0, spots[a].1 - spots[b].1);
            let far = dx.hypot(dy);
            push[a].0 -= dx * far;
            push[a].1 -= dy * far;
            push[b].0 += dx * far;
            push[b].1 += dy * far;
        }
        for (spot, push) in spots.iter_mut().zip(&push) {
            let strong = push.0.hypot(push.1).max(1e-6);
            let step = strong.min(heat) / strong;
            spot.0 += push.0 * step;
            spot.1 += push.1 * step;
        }
        heat *= cool;
    }
    spots
}

/// Change tables of place while the relations get shorter; how long they are
/// at the end.
fn settle(columns: &mut [Vec<usize>], near: &[Vec<usize>], heights: &[f32]) -> f32 {
    let mut spots = Spots::new(columns, heights);
    let around = |spots: &Spots, i: usize| -> f32 {
        near[i].iter().map(|&other| spots.length(i, other)).sum()
    };
    let rounds = if heights.len() > 500 { 4 } else { 10 };
    for _ in 0..rounds {
        let mut moved = false;
        for i in 0..heights.len() {
            if near[i].is_empty() {
                continue;
            }
            // Where its neighbours would have it.
            let mut across: Vec<usize> = near[i].iter().map(|&o| spots.column[o]).collect();
            across.sort_unstable();
            let wanted = across[across.len() / 2];
            let mut down: Vec<f32> = near[i].iter().map(|&o| spots.middle[o]).collect();
            down.sort_by(f32::total_cmp);
            let wanted_y = down[down.len() / 2];
            let own = spots.column[i];
            let mut best: Option<(f32, usize)> = None;
            let first = wanted
                .min(own)
                .saturating_sub(1)
                .max(wanted.saturating_sub(2));
            for column in columns.iter().take(wanted + 3).skip(first) {
                let mut close = column.clone();
                close.sort_by(|&a, &b| {
                    let off = |i: usize| (spots.middle[i] - wanted_y).abs();
                    off(a).total_cmp(&off(b)).then(a.cmp(&b))
                });
                for other in close.into_iter().take(4).filter(|&other| other != i) {
                    let before = around(&spots, i) + around(&spots, other);
                    swap(&mut spots, i, other);
                    let gain = before - around(&spots, i) - around(&spots, other);
                    swap(&mut spots, i, other);
                    // Two of very different height would move the rest.
                    let gain = gain - (heights[i] - heights[other]).abs() / 4.;
                    if gain > 1. && best.is_none_or(|best| gain > best.0) {
                        best = Some((gain, other));
                    }
                }
            }
            if let Some((_, other)) = best {
                let (a, b) = (spots.column[i], spots.column[other]);
                let place = |column: &[usize], i| column.iter().position(|&own| own == i);
                if let (Some(at), Some(to)) = (place(&columns[a], i), place(&columns[b], other)) {
                    columns[a][at] = other;
                    columns[b][to] = i;
                }
                swap(&mut spots, i, other);
                spots.stack(&columns[a], heights);
                spots.stack(&columns[b], heights);
                moved = true;
            }
        }
        // Each column by where its neighbours are, if that is shorter.
        for column in columns.iter_mut() {
            let long = |spots: &Spots| column.iter().map(|&i| around(spots, i)).sum::<f32>();
            let before = long(&spots);
            let mean = |i: usize| match near[i].len() {
                0 => spots.middle[i],
                count => near[i].iter().map(|&o| spots.middle[o]).sum::<f32>() / count as f32,
            };
            let mut keyed: Vec<(f32, usize)> = column.iter().map(|&i| (mean(i), i)).collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let sorted: Vec<usize> = keyed.into_iter().map(|(_, i)| i).collect();
            spots.stack(&sorted, heights);
            if long(&spots) + 1. < before {
                *column = sorted;
                moved = true;
            } else {
                spots.stack(column, heights);
            }
        }
        if !moved {
            break;
        }
    }
    let all: f32 = (0..heights.len()).map(|i| around(&spots, i)).sum();
    all / 2.
}

fn swap(spots: &mut Spots, a: usize, b: usize) {
    spots.column.swap(a, b);
    spots.middle.swap(a, b);
}

// ── Where each thing is ────────────────────────────────────────────────────

/// A relation drawn: along the axes, from the column that has the key to the
/// one it points to.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub relation: usize,
    pub points: Vec<Point>,
    /// Which way each end goes out of its table: 1 to the right, −1 to the
    /// left.
    pub from_dir: f32,
    pub to_dir: f32,
    /// Whether its end says that there may be none: all those that arrive at
    /// the same point have to.
    pub optional: bool,
}

impl Line {
    pub fn bounds(&self) -> Rect {
        let at = |p: &Point| Rect {
            x: p.x,
            y: p.y,
            w: 0.,
            h: 0.,
        };
        let points = self.points.iter().map(at);
        points.reduce(|a, b| a.union(&b)).unwrap_or_default()
    }

    fn distance(&self, p: Point) -> f32 {
        let off = |a: Point, b: Point| {
            let x = p.x.clamp(a.x.min(b.x), a.x.max(b.x));
            let y = p.y.clamp(a.y.min(b.y), a.y.max(b.y));
            (p.x - x).hypot(p.y - y)
        };
        let runs = self.points.windows(2).map(|pair| off(pair[0], pair[1]));
        runs.fold(f32::INFINITY, f32::min)
    }
}

/// Everything in its place. `rects` and `rows` go by slot, as `tables`, which
/// says the table of the catalog in each one.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub tables: Vec<usize>,
    pub rects: Vec<Rect>,
    pub rows: Vec<Shown>,
    pub lines: Vec<Line>,
    /// Each schema's, when there are several.
    pub boxes: Vec<(usize, Rect)>,
    /// How tall the part of a box over its tables is, where its name goes.
    pub heading: f32,
    pub bounds: Rect,
    slots: HashMap<usize, usize>,
    ends: Vec<(Option<usize>, Option<usize>)>,
    /// The schema of each slot.
    schema: Vec<usize>,
}

impl Layout {
    /// `placement` with the cards as `rows` says, but for the tables moved by
    /// hand, which are where `places` says.
    pub fn new(
        graph: &Graph,
        placement: &Placement,
        rows: Rows,
        places: &HashMap<usize, Point>,
    ) -> Self {
        let mut streets = Streets::new(placement, &rows);
        let slots: HashMap<usize, usize> = streets
            .tables
            .iter()
            .enumerate()
            .map(|(slot, &table)| (table, slot))
            .collect();
        let shown: Vec<Shown> = streets
            .tables
            .iter()
            .map(|&table| rows.shown[table].clone())
            .collect();
        let relations: Vec<(usize, usize, usize)> = graph
            .relations
            .iter()
            .enumerate()
            .filter_map(|(i, r)| Some((i, *slots.get(&r.from)?, *slots.get(&r.to)?)))
            .collect();
        let ports: Vec<(f32, f32)> = relations
            .iter()
            .map(|&(i, from, to)| {
                let (a, b) = rows.ends[i];
                (port(&shown[from], a), port(&shown[to], b))
            })
            .collect();
        let points = streets.route(&relations, &ports);
        let mut layout = Self {
            rects: streets.rects(),
            lines: relations
                .iter()
                .zip(points)
                .map(|(&(relation, ..), (points, from_dir, to_dir))| Line {
                    relation,
                    points,
                    from_dir,
                    to_dir,
                    optional: graph.relations[relation].optional,
                })
                .collect(),
            boxes: placement
                .areas
                .iter()
                .filter_map(|area| Some((area.schema?, Rect::default())))
                .collect(),
            heading: heading(streets.tables.len()),
            schema: streets.tables.iter().map(|&t| graph.schema[t]).collect(),
            tables: streets.tables,
            rows: shown,
            bounds: Rect::default(),
            slots,
            ends: rows.ends,
        };
        let mut moved: Vec<(&usize, &Point)> = places.iter().collect();
        moved.sort_by_key(|(table, _)| **table);
        for &(&table, &to) in &moved {
            if let Some(&slot) = layout.slots.get(&table) {
                (layout.rects[slot].x, layout.rects[slot].y) = (to.x, to.y);
            }
        }
        for (table, _) in moved {
            layout.connect(graph, *table);
        }
        layout.agree(graph);
        layout.enclose();
        layout
    }

    /// Where `table` is in `rects`, when it is shown.
    pub fn slot(&self, table: usize) -> Option<usize> {
        self.slots.get(&table).copied()
    }

    /// The row of a field of the catalog's table in `slot`.
    pub fn row_rect(&self, slot: usize, field: usize) -> Option<Rect> {
        let row = self.rows[slot].fields.iter().position(|&f| f == field)?;
        let rect = self.rects[slot];
        Some(Rect {
            y: rect.y + HEADER + row as f32 * COLUMN_ROW,
            h: COLUMN_ROW,
            ..rect
        })
    }

    /// The table under `p`, of the catalog's.
    pub fn table_at(&self, p: Point) -> Option<usize> {
        let slot = self.rects.iter().rposition(|rect| rect.contains(p))?;
        Some(self.tables[slot])
    }

    /// The field of the row under `p`.
    pub fn field_at(&self, slot: usize, p: Point) -> Option<usize> {
        let down = (p.y - self.rects[slot].y - HEADER) / COLUMN_ROW;
        let row = (down >= 0.).then_some(down as usize)?;
        self.rows[slot].fields.get(row).copied()
    }

    /// The nearest of `lines` to `p`, `within` at most.
    pub fn line_at(&self, p: Point, within: f32) -> Option<usize> {
        let far = self.lines.iter().map(|line| line.distance(p)).enumerate();
        far.filter(|(_, far)| *far <= within)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(ix, _)| ix)
    }

    /// Take a table there, with its relations; nothing else moves.
    pub fn move_table(&mut self, graph: &Graph, table: usize, to: Point) {
        let Some(slot) = self.slot(table) else { return };
        (self.rects[slot].x, self.rects[slot].y) = (to.x, to.y);
        self.connect(graph, table);
        self.agree(graph);
        self.enclose();
    }

    /// One mark where several relations arrive at the same point.
    fn agree(&mut self, graph: &Graph) {
        let at = |line: &Line| {
            let p = line.points.last().copied().unwrap_or_default();
            (p.x.to_bits(), p.y.to_bits())
        };
        let mut all: HashMap<(u32, u32), bool> = HashMap::new();
        for line in &self.lines {
            *all.entry(at(line)).or_insert(true) &= graph.relations[line.relation].optional;
        }
        for line in &mut self.lines {
            line.optional = all[&at(line)];
        }
    }

    /// The relations of a table that isn't in its column, straight to it.
    fn connect(&mut self, graph: &Graph, table: usize) {
        for line in &mut self.lines {
            let r = &graph.relations[line.relation];
            if r.from != table && r.to != table {
                continue;
            }
            let (Some(&a), Some(&b)) = (self.slots.get(&r.from), self.slots.get(&r.to)) else {
                continue;
            };
            let ends = self.ends[line.relation];
            let from = (self.rects[a], port(&self.rows[a], ends.0));
            let to = (self.rects[b], port(&self.rows[b], ends.1));
            (line.points, line.from_dir, line.to_dir) = direct(from, to, a == b);
        }
    }

    /// The boxes of the schemas and of it all, around what they have.
    fn enclose(&mut self) {
        for (schema, area) in &mut self.boxes {
            let own = self.rects.iter().zip(&self.schema);
            let own = own.filter(|(_, own)| *own == schema).map(|(rect, _)| *rect);
            let mut rect = own.reduce(|a, b| a.union(&b)).unwrap_or_default();
            rect = rect.inflate(GROUP_PAD);
            rect.y -= self.heading;
            rect.h += self.heading;
            *area = rect;
        }
        self.bounds = self
            .rects
            .iter()
            .copied()
            .chain(self.boxes.iter().map(|(_, rect)| *rect))
            .chain(self.lines.iter().map(Line::bounds))
            .reduce(|a, b| a.union(&b))
            .unwrap_or_default();
    }
}

/// How far down a card a relation leaves it: the middle of its row, or of the
/// row that says there are more.
fn port(shown: &Shown, field: Option<usize>) -> f32 {
    let row = field.and_then(|field| shown.fields.iter().position(|&f| f == field));
    match row.or((shown.more > 0).then_some(shown.fields.len())) {
        Some(row) => HEADER + (row as f32 + 0.5) * COLUMN_ROW,
        None => HEADER / 2.,
    }
}

type Route = (Vec<Point>, f32, f32);

/// A way between two cards that are anywhere: out of the sides that face each
/// other, or both of the right when neither does.
fn direct((a, down_a): (Rect, f32), (b, down_b): (Rect, f32), itself: bool) -> Route {
    let (ya, yb) = (a.y + down_a, b.y + down_b);
    let p = |x: f32, y: f32| Point { x, y };
    let (from, to, x, dirs) = if !itself && b.x - a.right() >= 2. * REACH {
        let x = (a.right() + b.x) / 2.;
        (p(a.right(), ya), p(b.x, yb), x, (1., -1.))
    } else if !itself && a.x - b.right() >= 2. * REACH {
        let x = (b.right() + a.x) / 2.;
        (p(a.x, ya), p(b.right(), yb), x, (-1., 1.))
    } else {
        let x = a.right().max(b.right()) + REACH + TRACK;
        (p(a.right(), ya), p(b.right(), yb), x, (1., 1.))
    };
    let points = vec![from, p(x, from.y), p(x, to.y), to];
    (tidy(points), dirs.0, dirs.1)
}

/// Without the points that turn nowhere.
fn tidy(points: Vec<Point>) -> Vec<Point> {
    let same = |a: f32, b: f32| (a - b).abs() < 0.01;
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for p in points {
        if out.last().is_some_and(|l| same(l.x, p.x) && same(l.y, p.y)) {
            continue;
        }
        if let [.., a, b] = out[..]
            && ((same(a.x, b.x) && same(b.x, p.x)) || (same(a.y, b.y) && same(b.y, p.y)))
        {
            out.pop();
        }
        out.push(p);
    }
    out
}

/// Whom a relation goes to and by which side: those that share it go by the
/// same tracks.
type Trunk = (usize, i32, bool);

/// The columns with their tables, one under another, and what goes between.
struct Streets {
    tables: Vec<usize>,
    heights: Vec<f32>,
    /// The column of each slot, and its top.
    column: Vec<usize>,
    top: Vec<f32>,
    /// The slots of each column, from top to bottom.
    columns: Vec<Vec<usize>>,
    /// The left side of each column.
    left: Vec<f32>,
    /// The first slots of each block's columns, as they were placed.
    areas: Vec<Stacked>,
}

/// An area by its slots: its columns, whether it has a box, and its blocks,
/// each from its first column.
struct Stacked {
    at: usize,
    width: usize,
    boxed: bool,
    blocks: Vec<(usize, Vec<Vec<usize>>)>,
}

/// A line's way through the columns: the gap it takes in each one.
struct Trip {
    from: usize,
    to: usize,
    from_right: bool,
    to_right: bool,
    /// (column, the gap over the slot at that place), in the order it goes.
    through: Vec<(usize, usize)>,
    trunk: Trunk,
}

impl Streets {
    fn new(placement: &Placement, rows: &Rows) -> Self {
        let mut tables: Vec<usize> = Vec::new();
        let mut column = Vec::new();
        let mut areas = Vec::new();
        for area in &placement.areas {
            let mut blocks = Vec::new();
            for block in &area.blocks {
                let at = area.at + block.at;
                let mut slots = Vec::new();
                for (c, own) in block.columns.iter().enumerate() {
                    slots.push((tables.len()..tables.len() + own.len()).collect());
                    column.extend(own.iter().map(|_| at + c));
                    tables.extend(own);
                }
                blocks.push((at, slots));
            }
            areas.push(Stacked {
                at: area.at,
                width: area.width,
                boxed: area.schema.is_some(),
                blocks,
            });
        }
        let count = column.iter().max().map_or(0, |last| last + 1);
        let heights: Vec<f32> = tables.iter().map(|&t| rows.shown[t].height()).collect();
        let mut streets = Self {
            top: vec![0.; tables.len()],
            tables,
            heights,
            column,
            columns: vec![Vec::new(); count],
            left: (0..count).map(|c| c as f32 * (CARD_W + LANE)).collect(),
            areas,
        };
        streets.stack(&HashMap::new());
        for (slot, &column) in streets.column.iter().enumerate() {
            streets.columns[column].push(slot);
        }
        let Self { columns, top, .. } = &mut streets;
        for column in columns {
            column.sort_by(|&a, &b| top[a].total_cmp(&top[b]));
        }
        streets
    }

    /// The top of every table, with `room` more over some of them.
    fn stack(&mut self, room: &HashMap<usize, f32>) {
        let over = |slot: Option<&usize>| slot.and_then(|slot| room.get(slot)).unwrap_or(&0.);
        let mut below: Vec<f32> = vec![f32::NEG_INFINITY; self.columns.len()];
        for area in &self.areas {
            let Stacked {
                at,
                width,
                boxed,
                blocks,
            } = area;
            let (lead, gap) = match boxed {
                true => (heading(self.tables.len()) + GROUP_PAD, SCHEMA_GAP),
                false => (0., PART_GAP),
            };
            let span = *at..(at + width).min(below.len());
            // Over the first table of each of its columns, the most of all.
            let mut firsts: BTreeMap<usize, &usize> = BTreeMap::new();
            for (at, columns) in blocks {
                for (c, column) in columns.iter().enumerate() {
                    if let Some(slot) = column.first() {
                        firsts.entry(at + c).or_insert(slot);
                    }
                }
            }
            let more = firsts.values().map(|slot| *over(Some(slot)));
            let more = more.fold(0., f32::max);
            let level = below[span.clone()].iter().copied();
            let level = level.fold(f32::NEG_INFINITY, f32::max);
            let start = match level.is_finite() {
                true => level + gap + more + lead,
                false => lead,
            };
            let mut inside = vec![f32::NEG_INFINITY; self.columns.len()];
            let mut end = start;
            for (at, columns) in blocks {
                let own = *at..at + columns.len();
                let level = inside[own.clone()].iter().copied();
                let level = level.fold(f32::NEG_INFINITY, f32::max);
                let y = match level.is_finite() {
                    true => {
                        let more = columns.iter().map(|column| *over(column.first()));
                        level + PART_GAP + more.fold(0., f32::max)
                    }
                    false => start,
                };
                let tall = |column: &Vec<usize>| {
                    let mut all = 0.;
                    for (i, slot) in column.iter().enumerate() {
                        let gap = if i > 0 {
                            STACK_GAP + over(Some(slot))
                        } else {
                            0.
                        };
                        all += gap + self.heights[*slot];
                    }
                    all
                };
                let block = columns.iter().map(tall).fold(0., f32::max);
                for column in columns {
                    let mut top = y + (block - tall(column)) / 2.;
                    for (i, &slot) in column.iter().enumerate() {
                        if i > 0 {
                            top += STACK_GAP + over(Some(&slot));
                        }
                        self.top[slot] = top;
                        top += self.heights[slot];
                    }
                }
                inside[own].fill(y + block);
                end = f32::max(end, y + block);
            }
            let end = end + if *boxed { GROUP_PAD } else { 0. };
            below[span].fill(end);
        }
    }

    fn rects(&self) -> Vec<Rect> {
        (0..self.tables.len())
            .map(|slot| Rect {
                x: self.left[self.column[slot]],
                y: self.top[slot],
                w: CARD_W,
                h: self.heights[slot],
            })
            .collect()
    }

    /// The free heights of the gap at `place` of a column: over its slot at
    /// that place, or under the last one.
    fn gap(&self, column: usize, place: usize) -> (f32, f32) {
        let slots = &self.columns[column];
        let lo = match place.checked_sub(1).and_then(|before| slots.get(before)) {
            Some(&slot) => self.top[slot] + self.heights[slot] + CLEAR,
            None => f32::NEG_INFINITY,
        };
        let hi = match slots.get(place) {
            Some(&slot) => self.top[slot] - CLEAR,
            None => f32::INFINITY,
        };
        (lo, hi)
    }

    /// The way of each relation (its place in the graph, and its slots) that
    /// leaves and arrives as far down its cards as `ports` says. The columns
    /// move apart as what goes between them needs.
    fn route(&mut self, relations: &[(usize, usize, usize)], ports: &[(f32, f32)]) -> Vec<Route> {
        let mut used: HashMap<(usize, usize), BTreeSet<Trunk>> = HashMap::new();
        let trips: Vec<Trip> = relations
            .iter()
            .zip(ports)
            .map(|(&(_, from, to), &(down_from, down_to))| {
                let trip = self.trip(from, to, (down_from, down_to), &used);
                for &gap in &trip.through {
                    used.entry(gap).or_default().insert(trip.trunk);
                }
                trip
            })
            .collect();
        // Room for what goes over each table.
        let mut room = HashMap::new();
        for ((column, place), trunks) in &used {
            let Some(&slot) = self.columns[*column].get(*place) else {
                continue;
            };
            let wants = (trunks.len() - 1) as f32 * TRACK + 2. * CLEAR;
            room.insert(slot, (wants - STACK_GAP).max(0.));
        }
        self.stack(&room);

        // Where some leave, and where some arrive.
        type Port = (usize, i32, bool);
        let leaves: BTreeSet<Port> = trips
            .iter()
            .zip(ports)
            .map(|(trip, down)| (trip.from, down.0 as i32, trip.from_right))
            .collect();
        let arrives: BTreeSet<Port> = trips
            .iter()
            .zip(ports)
            .map(|(trip, down)| (trip.to, down.1 as i32, trip.to_right))
            .collect();

        // How high each one goes through each gap.
        let mut taken: HashMap<(usize, usize), Vec<(f32, Trunk)>> = HashMap::new();
        let levels: Vec<Vec<f32>> = trips
            .iter()
            .zip(ports)
            .map(|(trip, &(down_from, down_to))| {
                // A little to each side of the middle, so that two rows level
                // with each other don't share a line; and more where some
                // leave and some arrive, whose marks would be one over the
                // other.
                let both = |port: &Port| leaves.contains(port) && arrives.contains(port);
                let off = |port: Port, leaving: bool| match (both(&port), leaving, port.2) {
                    (true, true, _) => APART,
                    (true, false, _) => -APART,
                    (false, _, true) => ASIDE,
                    (false, _, false) => -ASIDE,
                };
                let from = (trip.from, down_from as i32, trip.from_right);
                let to = (trip.to, down_to as i32, trip.to_right);
                let mut start = self.top[trip.from] + down_from + off(from, true);
                let mut end = self.top[trip.to] + down_to + off(to, false);
                if trip.through.is_empty() && trip.from_right != trip.to_right {
                    // Almost level: level.
                    if (start - end).abs() < COLUMN_ROW / 2. && !both(&from) && !both(&to) {
                        start = (start + end) / 2.;
                        end = start;
                    }
                }
                let mut levels = vec![start];
                let mut at = start;
                for (i, &(column, place)) in trip.through.iter().enumerate() {
                    let (lo, hi) = self.gap(column, place);
                    let taken = taken.entry((column, place)).or_default();
                    // Straight on, or already at its end's height.
                    let last = i + 1 == trip.through.len();
                    let wanted = if last && end > lo && end < hi {
                        end
                    } else {
                        at
                    };
                    at = free(taken, trip.trunk, wanted, lo, hi);
                    levels.push(at);
                }
                levels.push(end);
                levels
            })
            .collect();

        // The turns in each lane; lane `c` is the one before column `c`.
        type Turns = BTreeMap<Trunk, (f32, f32)>;
        let mut lanes: Vec<Turns> = vec![Turns::new(); self.columns.len() + 1];
        let mut lanes_of: Vec<Vec<usize>> = Vec::with_capacity(trips.len());
        for (trip, levels) in trips.iter().zip(&levels) {
            let mut lane = self.column[trip.from] + usize::from(trip.from_right);
            let mut own = Vec::with_capacity(levels.len() - 1);
            for (i, pair) in levels.windows(2).enumerate() {
                own.push(lane);
                let (lo, hi) = (pair[0].min(pair[1]), pair[0].max(pair[1]));
                if hi - lo > 0.01 || trip.from_right == trip.to_right {
                    let span = lanes[lane].entry(trip.trunk).or_insert((lo, hi));
                    *span = (span.0.min(lo), span.1.max(hi));
                }
                if i < trip.through.len() {
                    match trip.from_right {
                        true => lane += 1,
                        false => lane -= 1,
                    }
                }
            }
            lanes_of.push(own);
        }
        // A track for each trunk, those that don't meet in the same one.
        let mut tracks: Vec<HashMap<Trunk, usize>> = Vec::with_capacity(lanes.len());
        let mut counts = Vec::with_capacity(lanes.len());
        for lane in &lanes {
            let mut order: Vec<(&Trunk, &(f32, f32))> = lane.iter().collect();
            order.sort_by(|a, b| a.1.0.total_cmp(&b.1.0).then(a.0.cmp(b.0)));
            let mut ends: Vec<f32> = Vec::new();
            let mut own = HashMap::new();
            for (trunk, (lo, hi)) in order {
                let track = ends.iter().position(|end| *end + TRACK < *lo);
                let track = track.unwrap_or(ends.len());
                match ends.get_mut(track) {
                    Some(end) => *end = *hi,
                    None => ends.push(*hi),
                }
                own.insert(*trunk, track);
            }
            tracks.push(own);
            counts.push(ends.len());
        }
        let width = |count: usize| {
            let tracks = count.saturating_sub(1) as f32 * TRACK;
            (tracks + 2. * REACH).max(LANE)
        };
        let mut x = 0.;
        for (column, left) in self.left.iter_mut().enumerate() {
            if column > 0 {
                x += width(counts[column]);
            }
            *left = x;
            x += CARD_W;
        }
        let left = &self.left;
        let at_track = |lane: usize, trunk: &Trunk| {
            let count = counts[lane];
            // Before the first column there is nothing to its left.
            let start = match lane {
                0 => -width(count),
                _ => left[lane - 1] + CARD_W,
            };
            let all = count.saturating_sub(1) as f32 * TRACK;
            let track = tracks[lane].get(trunk).copied().unwrap_or(0);
            start + (width(count) - all) / 2. + track as f32 * TRACK
        };

        trips
            .iter()
            .zip(&levels)
            .zip(&lanes_of)
            .map(|((trip, levels), lanes)| {
                let side = |slot: usize, right: bool| {
                    left[self.column[slot]] + if right { CARD_W } else { 0. }
                };
                let mut points = vec![Point {
                    x: side(trip.from, trip.from_right),
                    y: levels[0],
                }];
                for (pair, &lane) in levels.windows(2).zip(lanes) {
                    let x = at_track(lane, &trip.trunk);
                    points.push(Point { x, y: pair[0] });
                    points.push(Point { x, y: pair[1] });
                }
                points.push(Point {
                    x: side(trip.to, trip.to_right),
                    y: levels[levels.len() - 1],
                });
                let dir = |right: bool| if right { 1. } else { -1. };
                (tidy(points), dir(trip.from_right), dir(trip.to_right))
            })
            .collect()
    }

    /// The gaps that make the way from one card to another the shortest,
    /// where fewer go already when it is about the same.
    fn trip(
        &self,
        from: usize,
        to: usize,
        down: (f32, f32),
        used: &HashMap<(usize, usize), BTreeSet<Trunk>>,
    ) -> Trip {
        let (a, b) = (self.column[from], self.column[to]);
        let (from_right, to_right) = match a.cmp(&b) {
            std::cmp::Ordering::Less => (true, false),
            std::cmp::Ordering::Greater => (false, true),
            std::cmp::Ordering::Equal => (true, true),
        };
        let trunk = (to, down.1 as i32, to_right);
        let start = self.top[from] + down.0;
        let end = self.top[to] + down.1;
        let between: Vec<usize> = match from_right {
            true => (a + 1..b.max(a + 1)).collect(),
            false => (b + 1..a).rev().collect(),
        };
        // For each gap of the column before: how far it is by it, how high it
        // goes there, and which one it came from.
        let mut steps: Vec<Vec<(f32, f32, usize)>> = Vec::new();
        for &column in &between {
            let gaps = 0..=self.columns[column].len();
            let step = gaps.map(|place| {
                let (lo, hi) = self.gap(column, place);
                let busy = match used.get(&(column, place)) {
                    Some(trunks) if !trunks.contains(&trunk) => trunks.len() as f32 * TRACK,
                    _ => 0.,
                };
                let by = |far: f32, y: f32, gap: usize| {
                    // Never past what it needs; a gap always has some room.
                    let at = y.max(lo).min(hi);
                    (far + (at - y).abs() + busy, at, gap)
                };
                match steps.last() {
                    None => by(0., start, 0),
                    Some(before) => before
                        .iter()
                        .enumerate()
                        .map(|(gap, &(far, y, _))| by(far, y, gap))
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .unwrap_or((0., start, 0)),
                }
            });
            let step = step.collect();
            steps.push(step);
        }
        let mut through = Vec::with_capacity(between.len());
        let last = steps.last().and_then(|step| {
            let whole = |s: &(f32, f32, usize)| s.0 + (s.1 - end).abs();
            let gaps = step.iter().enumerate();
            gaps.min_by(|a, b| whole(a.1).total_cmp(&whole(b.1)))
        });
        let mut place = last.map_or(0, |(place, _)| place);
        for (step, &column) in steps.iter().zip(&between).rev() {
            through.push((column, place));
            place = step[place].2;
        }
        through.reverse();
        Trip {
            from,
            to,
            from_right,
            to_right,
            through,
            trunk,
        }
    }
}

/// The height nearest to `wanted` between `lo` and `hi` that no other trunk
/// has, which is then taken; the one its own has already, if any.
fn free(taken: &mut Vec<(f32, Trunk)>, trunk: Trunk, wanted: f32, lo: f32, hi: f32) -> f32 {
    if let Some((own, _)) = taken.iter().find(|(_, other)| *other == trunk) {
        return *own;
    }
    let clear = |y: f32| {
        taken
            .iter()
            .all(|(other, _)| (other - y).abs() >= TRACK - 1.)
    };
    let wanted = wanted.max(lo).min(hi);
    let mut at = wanted;
    for i in 0..200_u32 {
        if clear(at) {
            break;
        }
        // One way and the other, each time further.
        let off = (i / 2 + 1) as f32 * TRACK / 2.;
        let next = if i % 2 == 0 {
            wanted + off
        } else {
            wanted - off
        };
        if next >= lo && next <= hi {
            at = next;
        }
    }
    taken.push((at, trunk));
    at
}
