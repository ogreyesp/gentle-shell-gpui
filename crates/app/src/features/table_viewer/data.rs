//! The engine of the viewer: a [`Table`] is a file, or a table of a
//! conversation, copied into DuckDB and asked from there. This app reads the
//! file (`reading`) and writes the ones it exports (`export`); the engine
//! (`store`) is closed to files, network and extensions before it holds a row.
//! Its copies are in `scratch`. The rows of a query of a database come from
//! outside, by `filling`. The SQL and the CSV are in `gentle-core`'s
//! `table_query`.

mod export;
mod filling;
mod reading;
mod scratch;
mod store;
#[cfg(test)]
mod tests;

// Until the screen of the databases is joined.
#[allow(unused_imports)]
pub use filling::Filling;
pub use gentle_core::table_query::{Problem, Progress};

use gentle_core::table_query::{Cell, Groups, Measure, Query, Row, Source, Summary};
use reading::{Origin, Reading, Stop};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
};
use store::Store;

/// Where the reading goes, which tests make small.
#[derive(Clone, Copy, Debug)]
struct Limits {
    /// A file with more bytes than these tells its first rows at once.
    first: u64,
    /// A file with more bytes than these is copied to the disk.
    memory: u64,
    /// How many bytes are read at once, by each thread.
    part: usize,
    /// The bytes that can still be written in a folder, if it is known.
    free: fn(&Path) -> Option<u64>,
}

const LIMITS: Limits = Limits {
    first: 20 << 20,
    memory: 100 << 20,
    part: 8 << 20,
    free: scratch::free,
};

/// A table that is open. When the last of its clones goes away, so do its
/// threads and its files, whatever they were at.
#[derive(Clone)]
pub struct Table(Arc<Handle>);

/// What the clones share; the thread that reads holds only what is inside.
struct Handle(Arc<Shared>);

struct Shared {
    source: Source,
    /// Its rows come from outside, once: there is nothing to read again.
    filled: bool,
    root: PathBuf,
    limits: Limits,
    told: Mutex<Box<dyn Fn(Progress) + Send>>,
    state: Mutex<State>,
}

struct State {
    /// What there is to ask, or why there is nothing.
    store: Result<Arc<Store>, Problem>,
    /// The file that was read, as it was.
    origin: Option<Origin>,
    stop: Arc<Stop>,
    reader: Option<JoinHandle<()>>,
}

fn still_reading() -> Problem {
    Problem::Other("the table is still being read".into())
}

fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes away the copies that a crash left, for the app to call as it starts:
/// they are of the user's files. It waits for nobody.
#[cfg_attr(test, allow(dead_code))]
pub fn sweep() {
    scratch::sweep(&scratch::root());
}

impl Table {
    /// Begins to read it, on a thread of its own, from which it is `told`.
    pub fn open(source: Source, told: impl Fn(Progress) + Send + 'static) -> Self {
        Self::open_in(scratch::root(), LIMITS, source, told)
    }

    fn open_in(
        root: PathBuf,
        limits: Limits,
        source: Source,
        told: impl Fn(Progress) + Send + 'static,
    ) -> Self {
        let table = Self::empty(root, limits, source, false, told);
        table.resume();
        table
    }

    /// One that nobody reads yet.
    fn empty(
        root: PathBuf,
        limits: Limits,
        source: Source,
        filled: bool,
        told: impl Fn(Progress) + Send + 'static,
    ) -> Self {
        Self(Arc::new(Handle(Arc::new(Shared {
            source,
            filled,
            root,
            limits,
            told: Mutex::new(Box::new(told)),
            state: Mutex::new(State {
                store: Err(still_reading()),
                origin: None,
                stop: Arc::default(),
                reader: None,
            }),
        }))))
    }

    /// Stops the reading; what was read stays. Once it is over, stops whatever
    /// is being asked, which gives [`Problem::Superseded`]: whoever closes the
    /// table says so with this, as those who ask hold a clone of it.
    pub fn cancel(&self) {
        let state = locked(&self.shared().state);
        state.stop.cancel();
        let store = state.store.clone();
        drop(state);
        if let Ok(store) = store {
            store.stop();
        }
    }

    /// Reads it again whole, after it was cancelled or its file changed. What
    /// there was is asked until the file is open again. The rows of a query
    /// stay as they are: it never runs again by itself.
    pub fn resume(&self) {
        let shared = self.shared();
        if shared.filled {
            return filling::tell_again(shared);
        }
        let mut state = locked(&shared.state);
        state.stop.abandon();
        let stop = Arc::<Stop>::default();
        state.stop = stop.clone();
        let before = state.reader.take();
        let reader = shared.clone();
        let started = thread::Builder::new()
            .name("table-reader".into())
            .spawn(move || {
                if let Some(before) = before {
                    let _ = before.join();
                }
                reader.read(&stop);
            });
        match started {
            Ok(thread) => state.reader = Some(thread),
            Err(error) => {
                drop(state);
                shared.tell(Progress::Failed(Problem::Other(error.to_string())));
            }
        }
    }

    /// `count` rows from the one at `first`, from 0, of what the query leaves.
    pub fn rows(&self, query: &Query, first: u64, count: usize) -> Result<Vec<Row>, Problem> {
        self.store()?.rows(query, first, count)
    }

    pub fn count(&self, query: &Query) -> Result<u64, Problem> {
        self.store()?.count(query)
    }

    pub fn summary(&self, query: &Query, column: usize) -> Result<Summary, Problem> {
        self.store()?.summary(query, column)
    }

    /// The groups of a column. The ones of a column of days are days, or
    /// months when the query leaves more than [`store::DAYS`] of them.
    pub fn groups(
        &self,
        query: &Query,
        by: usize,
        measure: Measure,
        limit: usize,
    ) -> Result<Groups, Problem> {
        self.store()?.groups(query, by, measure, limit)
    }

    /// The most repeated values of the whole column, and their rows.
    pub fn values(&self, column: usize, limit: usize) -> Result<Vec<(Cell, u64)>, Problem> {
        self.store()?.values(column, limit)
    }

    /// Writes what the query leaves, in its order, whole or not at all and
    /// never over the file that was read, wherever it is now. How many rows it
    /// wrote.
    pub fn export(&self, query: &Query, to: &Path) -> Result<u64, Problem> {
        let shared = self.shared();
        let state = locked(&shared.state);
        let (store, origin) = (state.store.clone()?, state.origin.clone());
        drop(state);
        let open = match &shared.source {
            Source::File(path) => Some((&**path, origin.as_ref())),
            Source::Rows { .. } | Source::Result { .. } => None,
        };
        export::export(&store, query, open, to)
    }

    /// Whether the file isn't the one that was read, or is no longer there.
    pub fn changed(&self) -> bool {
        let Source::File(path) = &self.shared().source else {
            return false;
        };
        let origin = locked(&self.shared().state).origin.clone();
        origin.is_some_and(|origin| origin.changed(path))
    }

    fn shared(&self) -> &Arc<Shared> {
        &self.0.0
    }

    fn store(&self) -> Result<Arc<Store>, Problem> {
        locked(&self.shared().state).store.clone()
    }

    /// SQL as a person would type it, on a connection like all the others.
    #[cfg(test)]
    fn sql(&self, sql: &str) -> Result<Vec<Vec<Cell>>, Problem> {
        self.store()?.typed(sql)
    }

    /// A question with no end, in the place of `rows`, `count` or `summary`.
    #[cfg(test)]
    fn long_question(
        &self,
        kind: usize,
        began: &std::sync::mpsc::Sender<()>,
    ) -> Result<(), Problem> {
        self.store()?.endless(kind, began)
    }
}

impl Shared {
    fn tell(&self, progress: Progress) {
        locked(&self.told)(progress);
    }

    fn read(&self, stop: &Stop) {
        let reading = Reading {
            root: &self.root,
            limits: self.limits,
            stop,
            tell: &|progress| {
                if !stop.is_abandoned() {
                    self.tell(progress);
                }
            },
            begun: &|origin| {
                let mut state = locked(&self.state);
                if !stop.is_abandoned() {
                    state.origin = origin;
                    let before = std::mem::replace(&mut state.store, Err(still_reading()));
                    drop(state);
                    // Its room is for the new one.
                    if let Ok(before) = before {
                        store::let_go(before);
                    }
                }
            },
        };
        let read = catch_unwind(AssertUnwindSafe(|| reading.read(&self.source)))
            .unwrap_or_else(|_| Err(Problem::Other("the reading broke".into())));
        let mut state = locked(&self.state);
        if stop.is_abandoned() {
            // Out of the lock: it closes a database and removes its file.
            drop(state);
            return drop(read);
        }
        let end = match read {
            Ok((store, whole)) => {
                let meta = store.meta().clone();
                state.store = Ok(Arc::new(store));
                if whole {
                    Progress::Ready(meta)
                } else {
                    Progress::Stopped(meta)
                }
            }
            Err(problem) => {
                // The one there was stays when its file can't be opened again.
                if state.store.is_err() {
                    state.store = Err(problem.clone());
                }
                Progress::Failed(problem)
            }
        };
        drop(state);
        self.tell(end);
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let mut state = locked(&self.0.state);
        state.stop.abandon();
        let store = std::mem::replace(&mut state.store, Err(still_reading()));
        drop(state);
        if let Ok(store) = store {
            // Closing it and removing its file take a while: not on the
            // thread that draws. If there can't be another, on this one.
            let closing = thread::Builder::new().name("table-closer".into());
            let _ = closing.spawn(move || drop(store));
        }
    }
}
