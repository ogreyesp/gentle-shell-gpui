//! What a viewer of tables asks for and what it gets back: a file or the rows
//! of a table of a conversation, seen through a search, filters and an order.
//! No engine here: `crates/app` runs it (`features/table_viewer/data`).

pub mod bars;
pub mod csv;
pub mod kinds;
pub mod sql;

use std::path::PathBuf;

/// Where the rows come from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    File(PathBuf),
    /// A table already written in a conversation.
    Rows {
        title: String,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
}

/// What a column holds, as its values say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    /// A day, with its time or not.
    Date,
    /// Text with few different values.
    List,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub kind: Kind,
}

/// A value as the file writes it; none when it is empty.
pub type Cell = Option<String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Its place in the file, from 1, whatever the order asked for.
    pub number: u64,
    pub cells: Vec<Cell>,
}

/// One condition on a column, by its place among [`Meta::columns`].
#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    /// Without looking at accents or capitals.
    Contains {
        column: usize,
        text: String,
    },
    /// Both ends in it; one without a value is open.
    Numbers {
        column: usize,
        from: Option<f64>,
        to: Option<f64>,
    },
    /// Days as `YYYY-MM-DD`, both in it.
    Dates {
        column: usize,
        from: Option<String>,
        to: Option<String>,
    },
    OneOf {
        column: usize,
        values: Vec<Cell>,
    },
    Empty {
        column: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub descending: bool,
}

/// What is seen of the table. The filters all hold at once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// In any column, without looking at accents or capitals.
    pub search: String,
    pub filters: Vec<Filter>,
    pub sort: Option<Sort>,
}

/// What is known of the table once it is read.
#[derive(Clone, Debug, PartialEq)]
pub struct Meta {
    pub title: String,
    pub path: Option<PathBuf>,
    /// Its size in bytes, of a file.
    pub size: Option<u64>,
    pub columns: Vec<Column>,
    pub rows: u64,
    /// The rows that couldn't be read, the first ones, and how many there are.
    pub unread: Vec<Unread>,
    pub unread_total: u64,
}

/// A row that couldn't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unread {
    /// The line of the file it starts at, from 1.
    pub line: u64,
    pub text: String,
    pub why: Why,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// It has this many cells, and not the header's.
    Cells(usize),
    /// This column's value isn't of its kind.
    Kind(String),
    Other(String),
}

/// How a column is, among the rows the query leaves.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub empty: u64,
    pub different: u64,
    /// As the file writes them; none for a text or without values.
    pub least: Cell,
    pub most: Cell,
    pub average: Option<f64>,
    pub shape: Shape,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// How numbers spread: bars side by side, each to its end without it, the
    /// last one with it.
    Bars(Vec<Bar>),
    /// The most repeated values, first the most.
    Values(Vec<(Cell, u64)>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub from: f64,
    pub to: f64,
    pub count: u64,
}

/// What each group is given by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    Count,
    Sum(usize),
    Average(usize),
}

/// The groups of a column, first the largest, and how many there are in all.
#[derive(Clone, Debug, PartialEq)]
pub struct Groups {
    pub rows: Vec<(Cell, f64)>,
    pub total: u64,
}

/// What the reading of a table tells while it goes on.
#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    /// At once, before it is read whole.
    First {
        columns: Vec<Column>,
        rows: Vec<Row>,
    },
    /// Per cent.
    Reading(Option<u8>),
    Ready(Meta),
    /// Cancelled: what was read stays.
    Stopped(Meta),
    Failed(Problem),
}

/// Why a table can't be read or asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    Missing,
    Unreadable(String),
    NotUtf8,
    NoRoom {
        needs: u64,
        free: u64,
    },
    /// A newer question of the same kind took its place.
    Superseded,
    Other(String),
}
