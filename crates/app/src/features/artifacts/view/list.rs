//! What the screen shows of the library, without drawing it: which rows, in
//! what order, how many of each kind, and a still look at what one holds.

use std::sync::Arc;

use gentle_core::artifacts::{self, Artifact};
use gentle_core::genui::chart::Chart;
use gentle_core::genui::checklist::Checklist;
use gentle_core::genui::kanban::Board;
use gentle_core::genui::table::Table;
use gentle_core::table_ask::found;
use gentle_core::tabular::Plain;
use gpui_kit::App;
use gpui_kit::assets::IconName;

use super::Listed;
use crate::shared::language;

/// How many rows of a table, columns of a board and values of a chart a look
/// has: there is no room for more in a row of the list.
const ROWS: usize = 2;
const COLUMNS: usize = 6;
const VALUES: usize = 16;
/// The longest cell of it, in letters.
const LETTERS: usize = 24;

/// What the list is ordered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// The last updated first.
    Updated,
    Title,
}

/// A still look at what one holds, where that is cheap.
#[derive(Clone, Debug, PartialEq)]
pub enum Preview {
    /// A board's columns, each with how many cards it has.
    Columns(Vec<(String, usize)>),
    /// The names of a table's columns and its first rows.
    Rows(Vec<Vec<String>>),
    /// How many of a list's items are done, and how many there are.
    Done(usize, usize),
    /// The first series of a chart, each value as a part of the tallest.
    Bars(Vec<f32>),
}

pub struct Kind {
    /// The name its artifacts have.
    pub id: &'static str,
    pub icon: IconName,
    pub name: &'static str,
    /// The name of its filter.
    pub many: &'static str,
}

const fn told(id: &'static str, icon: IconName, name: &'static str, many: &'static str) -> Kind {
    Kind {
        id,
        icon,
        name,
        many,
    }
}

/// What is told apart, in the order of the filters; a newer app's go last.
const KINDS: [Kind; 14] = [
    told(
        "diagram",
        IconName::Workflow,
        "artifacts.kind.diagram",
        "artifacts.kinds.diagram",
    ),
    told(
        "table",
        IconName::Table,
        "artifacts.kind.table",
        "artifacts.kinds.table",
    ),
    told(
        "kanban",
        IconName::SquareKanban,
        "artifacts.kind.kanban",
        "artifacts.kinds.kanban",
    ),
    told(
        "checklist",
        IconName::ListChecks,
        "artifacts.kind.checklist",
        "artifacts.kinds.checklist",
    ),
    told(
        "form",
        IconName::ClipboardList,
        "artifacts.kind.form",
        "artifacts.kinds.form",
    ),
    told(
        "chart",
        IconName::ChartColumn,
        "artifacts.kind.chart",
        "artifacts.kinds.chart",
    ),
    told(
        "timeline",
        IconName::ChartGantt,
        "artifacts.kind.timeline",
        "artifacts.kinds.timeline",
    ),
    told(
        "sequence",
        IconName::ArrowLeftRight,
        "artifacts.kind.sequence",
        "artifacts.kinds.sequence",
    ),
    told(
        "state",
        IconName::CircleDot,
        "artifacts.kind.state",
        "artifacts.kinds.state",
    ),
    told(
        "erd",
        IconName::Database,
        "artifacts.kind.erd",
        "artifacts.kinds.erd",
    ),
    told(
        "review",
        IconName::GitCompare,
        "artifacts.kind.review",
        "artifacts.kinds.review",
    ),
    told(
        artifacts::MERMAID,
        IconName::Waypoints,
        "artifacts.kind.mermaid",
        "artifacts.kinds.mermaid",
    ),
    told(
        "html",
        IconName::CodeXml,
        "artifacts.kind.html",
        "artifacts.kinds.html",
    ),
    told(
        "",
        IconName::Shapes,
        "artifacts.kind.other",
        "artifacts.kinds.other",
    ),
];

/// The kind called `id`. A table is one, of an answer or of the agent's.
pub fn kind(id: &str) -> &'static Kind {
    let id = if id == artifacts::TABLE { "table" } else { id };
    let known = KINDS.iter().find(|kind| kind.id == id);
    known.unwrap_or(&KINDS[KINDS.len() - 1])
}

/// What a thing of the kind `id` is called.
pub fn kind_name(id: &str, cx: &App) -> String {
    language::text(cx, kind(id).name)
}

/// The kinds there are among `all`, each with how many it has.
pub fn counts(all: &[Arc<Listed>]) -> Vec<(&'static Kind, usize)> {
    let of = |own: &Kind| {
        let same = |listed: &&Arc<Listed>| kind(&listed.artifact.kind).id == own.id;
        all.iter().filter(same).count()
    };
    let counted = KINDS.iter().map(|kind| (kind, of(kind)));
    counted.filter(|(_, count)| *count > 0).collect()
}

/// The rows of `all` that `filter` and `query` leave. Each word searched is
/// found in a title, a conversation or a kind, which `named` says, whatever
/// its capitals and accents.
pub fn rows(
    all: &[Arc<Listed>],
    filter: Option<&'static str>,
    query: &str,
    order: Order,
    named: impl Fn(&str) -> String,
) -> Vec<Arc<Listed>> {
    let has = |listed: &Listed| {
        let artifact = &listed.artifact;
        let name = named(&artifact.kind);
        let texts = [&artifact.title, &artifact.conversation, &name];
        let mut words = query.split_whitespace();
        words.all(|word| texts.iter().any(|text| found(text, word).is_some()))
    };
    let taken = |listed: &&Arc<Listed>| {
        filter.is_none_or(|filter| kind(&listed.artifact.kind).id == filter) && has(listed)
    };
    let mut rows: Vec<_> = all.iter().filter(taken).cloned().collect();
    match order {
        Order::Updated => {
            rows.sort_by_key(|listed| std::cmp::Reverse(listed.artifact.updated));
        }
        // One without a title is drawn with its kind's name.
        Order::Title => rows.sort_by_cached_key(|listed| match listed.artifact.title.trim() {
            "" => named(&listed.artifact.kind).to_lowercase(),
            title => title.to_lowercase(),
        }),
    }
    rows
}

/// `text` in one line, cut where a cell of a look ends.
fn cell(text: &str) -> String {
    let mut letters = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if letters.chars().count() > LETTERS {
        letters = letters.chars().take(LETTERS).collect::<String>() + "\u{2026}";
    }
    letters
}

/// A look at what `artifact` holds.
pub fn preview(artifact: &Artifact) -> Option<Preview> {
    let spec = &artifact.spec;
    let table = |table: Plain| {
        let rows = std::iter::once(&table.columns).chain(table.rows.iter().take(ROWS));
        let rows = rows.map(|row| row.iter().take(COLUMNS).map(|text| cell(text)).collect());
        Preview::Rows(rows.collect())
    };
    match artifact.kind.as_str() {
        "kanban" => {
            let board = Board::parse(spec).ok()?;
            let cards = |id: &str| board.cards.iter().filter(|card| card.column == id).count();
            let columns = board.columns.iter().take(COLUMNS);
            let columns = columns.map(|column| (cell(&column.label), cards(&column.id)));
            Some(Preview::Columns(columns.collect()))
        }
        "table" => Table::parse(spec)
            .ok()
            .map(|it| table(Plain::of_surface(&it))),
        artifacts::TABLE => Plain::from_csv(spec.as_str()?).map(table),
        "checklist" => {
            let list = Checklist::parse(spec).ok()?;
            (list.count() > 0).then(|| Preview::Done(list.done(), list.count()))
        }
        "chart" => {
            let chart = Chart::parse(spec).ok()?;
            let values = &chart.series.first()?.values;
            let tallest = values
                .iter()
                .fold(0f64, |most, value| most.max(value.abs()));
            let bars = values.iter().take(VALUES);
            let bars: Vec<f32> = bars.map(|value| (value.abs() / tallest) as f32).collect();
            (tallest > 0. && !bars.is_empty()).then_some(Preview::Bars(bars))
        }
        _ => None,
    }
}
