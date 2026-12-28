//! The grid's table filled with the rows of a query as they come: stands for
//! `Table::fill` of `table_viewer/data`. This one waits for them all and then
//! gives them to the engine, as a table of a conversation.

use std::sync::{Arc, Mutex, OnceLock};

use gentle_core::db::model::RowSink;
use gentle_core::table_query::{
    Cell, Column, Groups, Measure, Problem, Query, Row, Source, Summary,
};

use crate::features::table_viewer::{TableData, Told, engine};

/// A table called `title`, and who takes its rows: it is whole once that one
/// is dropped.
pub fn fill(title: &str, told: Told) -> (Arc<dyn TableData>, Box<dyn RowSink + Send>) {
    let table = Arc::new(Filled(OnceLock::new()));
    let taking = Taking {
        title: title.into(),
        columns: Vec::new(),
        rows: Vec::new(),
        told: Mutex::new(Some(told)),
        table: table.clone(),
    };
    (table, Box::new(taking))
}

struct Filled(OnceLock<Arc<dyn TableData>>);

struct Taking {
    title: String,
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    told: Mutex<Option<Told>>,
    table: Arc<Filled>,
}

impl RowSink for Taking {
    fn columns(&mut self, columns: &[Column]) {
        self.columns = columns.iter().map(|column| column.name.clone()).collect();
    }

    fn rows(&mut self, rows: Vec<Vec<Cell>>) -> bool {
        let written = |row: Vec<Cell>| row.into_iter().map(Option::unwrap_or_default).collect();
        self.rows.extend(rows.into_iter().map(written));
        true
    }
}

impl Drop for Taking {
    fn drop(&mut self) {
        let told = self.told.get_mut().ok().and_then(Option::take);
        let Some(told) = told.filter(|_| !self.columns.is_empty()) else {
            return;
        };
        let source = Source::Rows {
            title: std::mem::take(&mut self.title),
            columns: std::mem::take(&mut self.columns),
            rows: std::mem::take(&mut self.rows),
        };
        let _ = self.table.0.set(engine::open(source, told));
    }
}

impl Filled {
    fn table(&self) -> Result<&Arc<dyn TableData>, Problem> {
        let none = || Problem::Other("its rows haven't come yet".into());
        self.0.get().ok_or_else(none)
    }
}

impl TableData for Filled {
    fn cancel(&self) {
        if let Ok(table) = self.table() {
            table.cancel();
        }
    }

    fn resume(&self) {}

    fn rows(&self, query: &Query, first: u64, count: usize) -> Result<Vec<Row>, Problem> {
        self.table()?.rows(query, first, count)
    }

    fn count(&self, query: &Query) -> Result<u64, Problem> {
        self.table()?.count(query)
    }

    fn summary(&self, query: &Query, column: usize) -> Result<Summary, Problem> {
        self.table()?.summary(query, column)
    }

    fn groups(
        &self,
        query: &Query,
        by: usize,
        measure: Measure,
        limit: usize,
    ) -> Result<Groups, Problem> {
        self.table()?.groups(query, by, measure, limit)
    }

    fn values(&self, column: usize, limit: usize) -> Result<Vec<(Cell, u64)>, Problem> {
        self.table()?.values(column, limit)
    }

    fn export(&self, query: &Query, to: &std::path::Path) -> Result<u64, Problem> {
        self.table()?.export(query, to)
    }

    fn changed(&self) -> bool {
        false
    }
}
