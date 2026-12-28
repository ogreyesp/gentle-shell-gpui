//! The grid's table filled with the rows of a query as they come.

use std::sync::Arc;

use gentle_core::db::model::RowSink;

use crate::features::table_viewer::{TableData, Told, engine};

/// A table called `title`, and who takes its rows: it is whole once that one
/// is dropped.
pub fn fill(title: &str, told: Told) -> (Arc<dyn TableData>, Box<dyn RowSink + Send>) {
    let (table, filling) = engine::fill(title.into(), told);
    (table, Box::new(filling))
}
