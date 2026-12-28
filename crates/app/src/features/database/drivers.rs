//! Stands for the drivers: only their face, as the contract says it. No engine
//! answers here.

use std::sync::Arc;

use gentle_core::db::model::{Catalog, Connection, DbProblem, Ran, RowSink, TableId, TableInfo};

/// A password. Nothing shows it: it has neither `Debug` nor `Display`.
pub struct Secret(String);

impl Secret {
    pub fn new(secret: impl Into<String>) -> Self {
        Self(secret.into())
    }

    pub(super) fn reveal(&self) -> &str {
        &self.0
    }
}

/// An open connection; everything but `cancel` and `peek` waits for a server.
pub trait Database: Send + Sync {
    fn catalog(&self) -> Result<Catalog, DbProblem>;
    /// All of one table: what the catalog left out.
    fn details(&self, table: &TableId) -> Result<TableInfo, DbProblem>;
    /// Runs one reading statement; the rows go to `sink` as they come, `limit`
    /// at most.
    fn run(&self, text: &str, limit: usize, sink: &mut dyn RowSink) -> Result<Ran, DbProblem>;
    /// The text that shows the first rows of a table, in its own dialect.
    fn peek(&self, table: &TableId) -> String;
    /// Stops what runs now, from any thread.
    fn cancel(&self);
}

pub fn connect(_: &Connection, _: Option<&Secret>) -> Result<Arc<dyn Database>, DbProblem> {
    Err(DbProblem::Other("this build has no drivers".into()))
}
