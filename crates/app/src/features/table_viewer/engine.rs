//! The one place that knows who reads the tables: DuckDB, over a copy.

use std::path::Path;
use std::sync::Arc;

use gentle_core::db::model::RowSink;
use gentle_core::table_query::{Cell, Groups, Measure, Problem, Query, Row, Source, Summary};

use super::data::Table;
use super::{TableData, Told};

/// Open the table of `source`, telling `told` how its reading goes.
pub fn open(source: Source, told: Told) -> Arc<dyn TableData> {
    Arc::new(Table::open(source, told))
}

/// A table for the rows of a query, which come through the other half: from
/// any thread, until it is dropped. Nothing of them is written with a name of
/// its own, and closing the table takes them away.
// Whoever calls it comes apart, with the screen of the databases.
#[allow(dead_code)]
pub fn fill(title: String, told: Told) -> (Arc<dyn TableData>, impl RowSink + Send + 'static) {
    let (table, filling) = Table::fill(title, told);
    (Arc::new(table), filling)
}

impl TableData for Table {
    fn cancel(&self) {
        Table::cancel(self)
    }

    fn resume(&self) {
        Table::resume(self)
    }

    fn rows(&self, query: &Query, first: u64, count: usize) -> Result<Vec<Row>, Problem> {
        Table::rows(self, query, first, count)
    }

    fn count(&self, query: &Query) -> Result<u64, Problem> {
        Table::count(self, query)
    }

    fn summary(&self, query: &Query, column: usize) -> Result<Summary, Problem> {
        Table::summary(self, query, column)
    }

    fn groups(
        &self,
        query: &Query,
        by: usize,
        measure: Measure,
        limit: usize,
    ) -> Result<Groups, Problem> {
        Table::groups(self, query, by, measure, limit)
    }

    fn values(&self, column: usize, limit: usize) -> Result<Vec<(Cell, u64)>, Problem> {
        Table::values(self, column, limit)
    }

    fn export(&self, query: &Query, to: &Path) -> Result<u64, Problem> {
        Table::export(self, query, to)
    }

    fn changed(&self) -> bool {
        Table::changed(self)
    }
}
