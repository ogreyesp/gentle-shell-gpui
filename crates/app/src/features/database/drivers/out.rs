//! The rows on their way to who takes them: in batches, soon the first one,
//! and no more than the ones that were asked for.

use gentle_core::{
    db::{
        model::{Ran, RowSink},
        values::{is_day, is_number},
    },
    table_query::{Cell, Column, Kind},
};
use std::time::{Duration, Instant};

/// The rows of the first batch, and of the others.
const FIRST: usize = 100;
const EACH: usize = 1000;
/// The text of a batch, and of the whole: more than this isn't looked at in a
/// grid, and would fill the memory.
const HELD: usize = 1 << 20;
const WHOLE: usize = 256 << 20;
/// Rows that come slowly are given all the same.
const SLOW: Duration = Duration::from_millis(200);

pub(super) struct Out<'a> {
    sink: &'a mut dyn RowSink,
    limit: usize,
    whole: usize,
    columns: Vec<Column>,
    /// Their types don't say it all: the first rows do.
    loose: bool,
    told: bool,
    rows: Vec<Vec<Cell>>,
    held: usize,
    since: Instant,
    given: u64,
    text: usize,
    cut: bool,
}

impl<'a> Out<'a> {
    pub(super) fn new(
        sink: &'a mut dyn RowSink,
        limit: usize,
        columns: Vec<Column>,
        loose: bool,
    ) -> Self {
        Self {
            sink,
            limit,
            whole: WHOLE,
            columns,
            loose,
            told: false,
            rows: Vec::new(),
            held: 0,
            since: Instant::now(),
            given: 0,
            text: 0,
            cut: false,
        }
    }

    /// Takes a row; `false` when no more are wanted.
    pub(super) fn row(&mut self, row: Vec<Cell>) -> bool {
        if self.cut {
            return false;
        }
        if self.given + self.rows.len() as u64 >= self.limit as u64 || self.text >= self.whole {
            self.cut = true;
            return false;
        }
        let long: usize = row.iter().flatten().map(String::len).sum();
        self.held += long;
        self.text += long;
        self.rows.push(row);
        let many = if self.told { EACH } else { FIRST };
        if self.rows.len() >= many || self.held >= HELD || self.since.elapsed() >= SLOW {
            return self.give();
        }
        true
    }

    fn tell(&mut self) {
        if !self.told {
            self.told = true;
            if self.loose {
                settle(&mut self.columns, &self.rows);
            }
            self.sink.columns(&self.columns);
        }
    }

    fn give(&mut self) -> bool {
        self.tell();
        self.held = 0;
        self.since = Instant::now();
        let rows = std::mem::take(&mut self.rows);
        if rows.is_empty() {
            return true;
        }
        self.given += rows.len() as u64;
        if !self.sink.rows(rows) {
            // Who takes them wants no more: there may be.
            self.cut = true;
        }
        !self.cut
    }

    /// The columns are told also when there are no rows.
    pub(super) fn end(mut self) -> Ran {
        let cut = self.cut;
        self.give();
        Ran {
            rows: self.given,
            cut: cut || self.cut,
        }
    }
}

/// What the columns hold by their first values, where the database has no
/// types or doesn't keep to them.
fn settle(columns: &mut [Column], rows: &[Vec<Cell>]) {
    for (at, column) in columns.iter_mut().enumerate() {
        let mut values = rows
            .iter()
            .filter_map(|row| row.get(at)?.as_deref())
            .peekable();
        if values.peek().is_none() {
            continue;
        }
        let all: Vec<&str> = values.collect();
        column.kind = if all.iter().all(|value| is_number(value)) {
            Kind::Number
        } else if all.iter().all(|value| is_day(value)) {
            Kind::Date
        } else if column.kind == Kind::List {
            Kind::List
        } else {
            Kind::Text
        };
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Taken;
    use super::*;

    fn column(name: &str, kind: Kind) -> Column {
        Column {
            name: name.into(),
            kind,
        }
    }

    fn cell(text: &str) -> Vec<Cell> {
        vec![Some(text.into())]
    }

    #[test]
    fn no_more_rows_go_than_the_limit_and_it_is_said() {
        for (there, limit, rows, cut) in [(5, 3, 3, true), (3, 3, 3, false), (0, 3, 0, false)] {
            let mut sink = Taken::default();
            let mut out = Out::new(&mut sink, limit, vec![column("a", Kind::Text)], false);
            for at in 0..there {
                if !out.row(cell(&at.to_string())) {
                    break;
                }
            }
            assert_eq!(out.end(), Ran { rows, cut });
            assert_eq!(sink.rows.len() as u64, rows);
            assert_eq!(sink.columns.len(), 1);
        }
    }

    #[test]
    fn it_ends_when_nobody_wants_more_or_there_is_too_much() {
        let mut sink = Taken {
            most: 1,
            ..Taken::default()
        };
        let mut out = Out::new(&mut sink, 10_000, vec![column("a", Kind::Text)], false);
        let went = (0..10_000).take_while(|_| out.row(cell("x"))).count();
        assert_eq!(went + 1, FIRST);
        assert!(out.end().cut);
        let mut sink = Taken::default();
        let mut out = Out::new(&mut sink, 10, vec![column("a", Kind::Text)], false);
        out.whole = 5;
        assert!(out.row(cell("12345")));
        assert!(!out.row(cell("6")));
        assert_eq!(out.end(), Ran { rows: 1, cut: true });
    }

    #[test]
    fn the_first_values_say_what_a_loose_column_holds() {
        let mut columns: Vec<Column> = ["n", "d", "t", "none"]
            .map(|name| column(name, Kind::Text))
            .into();
        columns[3].kind = Kind::Number;
        columns.push(column("wrong", Kind::Date));
        let row =
            |all: [Option<&str>; 5]| -> Vec<Cell> { all.map(|cell| cell.map(String::from)).into() };
        let rows = [
            row([Some("1"), Some("2026-01-02"), Some("1"), None, Some("17")]),
            row([None, Some("2026-01-02 10:00"), Some("x"), None, Some("18")]),
        ];
        settle(&mut columns, &rows);
        let kinds: Vec<Kind> = columns.iter().map(|column| column.kind).collect();
        use Kind::*;
        assert_eq!(kinds, [Number, Date, Text, Number, Number]);
    }
}
