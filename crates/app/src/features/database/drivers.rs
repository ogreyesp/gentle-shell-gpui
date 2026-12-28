//! Each engine behind the same face. Everything here blocks: it is called off
//! the thread that draws. Two walls keep it to reading: `gentle_core`'s guard
//! looks at the text, and the connection itself, however it is asked, lets
//! nothing be written (each driver says how in its own file).

use gentle_core::db::model::{
    Catalog, Connection, DbProblem, Engine, Ran, RowSink, TableId, TableInfo,
};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::Duration,
};
use zeroize::Zeroizing;

mod clean;
mod mongo;
mod mysql;
mod out;
mod postgres;
mod sqlite;
mod stop;
#[cfg(test)]
mod tests;
mod tls;
#[cfg(test)]
mod trial;

/// How long a server is waited for, to connect.
const PATIENCE: Duration = Duration::from_secs(10);
/// The rows that are counted one by one when a table is looked at; more than
/// these are the ones the database says that there are, about.
const COUNTED: u64 = 100_000;
/// The rows that a table shows first.
pub const PEEK: usize = 1_000;

/// A password. Nothing shows it: it has neither `Debug` nor `Display`.
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(secret: impl Into<String>) -> Self {
        Self(Zeroizing::new(secret.into()))
    }

    pub(super) fn reveal(&self) -> &str {
        &self.0
    }
}

/// An open connection. It asks one thing at a time: who calls while something
/// runs waits for it to end.
pub trait Database: Send + Sync {
    /// Everything it holds, in few round trips.
    fn catalog(&self) -> Result<Catalog, DbProblem>;
    /// All of one table: what the catalog left out, or may be old in it.
    fn details(&self, table: &TableId) -> Result<TableInfo, DbProblem>;
    /// Runs one reading statement; the rows go to `sink` as they come, `limit`
    /// at most.
    fn run(&self, text: &str, limit: usize, sink: &mut dyn RowSink) -> Result<Ran, DbProblem>;
    /// The text that shows the first rows of a table, in its own dialect.
    fn peek(&self, table: &TableId) -> String;
    /// Stops what runs now, from any thread, in the server too. It returns
    /// once that is over, or a few seconds later if the server doesn't listen.
    fn cancel(&self);
    /// `run` without looking at the text: what the connection stops alone.
    #[cfg(test)]
    fn run_unguarded(
        &self,
        text: &str,
        limit: usize,
        sink: &mut dyn RowSink,
    ) -> Result<Ran, DbProblem> {
        self.run(text, limit, sink)
    }
}

/// Opens it, in some seconds at most.
pub fn connect(to: &Connection, secret: Option<&Secret>) -> Result<Arc<dyn Database>, DbProblem> {
    let Some(engine) = to.engine else {
        return Err(DbProblem::Other("the connection has no engine".into()));
    };
    if engine != Engine::Sqlite && to.host.contains(['@', '/', '?']) && !to.host.starts_with('/') {
        // A whole address, maybe with its password: it isn't said again.
        return Err(DbProblem::Unreachable(
            "the host is only a name or a number, not an address".into(),
        ));
    }
    if to.host.chars().chain(to.user.chars()).any(char::is_control) {
        return Err(DbProblem::Unreachable("the host isn't one".into()));
    }
    let to = to.clone();
    let secret = secret.map(|secret| Secret::new(secret.reveal()));
    within(PATIENCE + Duration::from_secs(2), move || {
        tls::install();
        Ok(match engine {
            Engine::Sqlite => Arc::new(sqlite::Sqlite::open(&to)?) as Arc<dyn Database>,
            Engine::Postgres => Arc::new(postgres::Postgres::open(&to, secret)?),
            Engine::MySql => Arc::new(mysql::MySql::open(&to, secret)?),
            Engine::Mongo => Arc::new(mongo::Mongo::open(&to, secret)?),
        })
    })
}

/// Does it on another thread, and waits for it no longer than this: a server
/// may take the call and never speak.
fn within<T: Send + 'static>(
    patience: Duration,
    what: impl FnOnce() -> Result<T, DbProblem> + Send + 'static,
) -> Result<T, DbProblem> {
    let (tell, told) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("database-connect".into())
        .spawn(move || {
            let _ = tell.send(what());
        })
        .map_err(|error| DbProblem::Other(error.to_string()))?;
    told.recv_timeout(patience).unwrap_or_else(|error| {
        Err(match error {
            mpsc::RecvTimeoutError::Timeout => DbProblem::Unreachable(format!(
                "the server didn't answer in {} seconds",
                patience.as_secs()
            )),
            mpsc::RecvTimeoutError::Disconnected => {
                DbProblem::Other("the connection broke while it was opened".into())
            }
        })
    })
}

fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A name between its quotes.
fn quoted(name: &str, quote: char) -> String {
    let twice = format!("{quote}{quote}");
    format!("{quote}{}{quote}", name.replace(quote, &twice))
}

/// A table with its schema, when it has one.
fn quoted_table(table: &TableId, quote: char) -> String {
    let name = quoted(&table.name, quote);
    if table.schema.is_empty() {
        name
    } else {
        format!("{}.{name}", quoted(&table.schema, quote))
    }
}

fn no_table(table: &TableId) -> DbProblem {
    DbProblem::Other(format!("there is no table {} there now", table.name))
}
