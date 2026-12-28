//! An open connection and the one thread that speaks with it. What is asked
//! waits its turn there, never on the thread that draws. With the [`Link`]
//! goes all of it: what runs is stopped, what waits is never asked, and the
//! database is left.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use gentle_core::db::model::{DbProblem, RowSink};
use gentle_core::table_query::{Cell, Column};

use super::drivers::Database;

/// One stopped just as it began may not have heard: it is told again, this
/// many times.
const TOLD: usize = 40;
const AGAIN: Duration = Duration::from_millis(100);

type Job = Box<dyn FnOnce(&dyn Database) + Send>;

pub struct Link {
    jobs: mpsc::Sender<Job>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    database: Mutex<Option<Arc<dyn Database>>>,
    /// Nobody holds the link any more.
    closed: AtomicBool,
    /// Its thread is over.
    ended: Mutex<bool>,
    over: Condvar,
}

fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What is told once, when it is; nothing when its thread went before.
pub type Answer<R> = async_channel::Receiver<R>;

/// A connection on its way out.
pub struct Leaving(Arc<Shared>);

impl Leaving {
    /// Waits until it has left its database, with nothing of it running
    /// there, and no longer than `until`.
    pub fn wait(&self, until: Instant) {
        // One that isn't open yet has nothing running.
        if locked(&self.0.database).is_none() {
            return;
        }
        let ended = locked(&self.0.ended);
        let left = until.saturating_duration_since(Instant::now());
        let _ = self.0.over.wait_timeout_while(ended, left, |ended| !*ended);
    }
}

impl Link {
    /// Begins to connect. The answer is `None` when it is open.
    pub fn open(
        connect: impl FnOnce() -> Result<Arc<dyn Database>, DbProblem> + Send + 'static,
    ) -> (Self, Answer<Option<DbProblem>>) {
        let (jobs, asked) = mpsc::channel::<Job>();
        let (tell, told) = async_channel::bounded(1);
        let shared = Arc::<Shared>::default();
        let own = shared.clone();
        let failed = tell.clone();
        let started = thread::Builder::new()
            .name("database".into())
            .spawn(move || {
                let connected = catch_unwind(AssertUnwindSafe(connect))
                    .unwrap_or_else(|_| Err(DbProblem::Other("the driver broke".into())));
                match connected {
                    Ok(database) => {
                        *locked(&own.database) = Some(database.clone());
                        let _ = tell.try_send(None);
                        own.work(&*database, asked);
                        // The last one: here it is closed.
                        locked(&own.database).take();
                        drop(database);
                    }
                    Err(problem) => {
                        let _ = tell.try_send(Some(problem));
                    }
                }
                *locked(&own.ended) = true;
                own.over.notify_all();
            });
        if let Err(error) = started {
            let _ = failed.try_send(Some(DbProblem::Other(error.to_string())));
        }
        (Self { jobs, shared }, told)
    }

    /// Ask something, after what was asked before.
    pub fn ask<R: Send + 'static>(
        &self,
        what: impl FnOnce(&dyn Database) -> R + Send + 'static,
    ) -> Answer<R> {
        let (tell, told) = async_channel::bounded(1);
        let _ = self.jobs.send(Box::new(move |database| {
            let _ = tell.try_send(what(database));
        }));
        told
    }

    /// Stop `run`: before its turn it never begins, and in it the database is
    /// told.
    pub fn stop(&self, run: &Arc<Run>) {
        run.stopped.store(true, Ordering::SeqCst);
        let (shared, run) = (self.shared.clone(), run.clone());
        self.shared.clone().insist(move |database| {
            if shared.closed.load(Ordering::SeqCst) {
                return true;
            }
            // While it is told, what runs is this one: it doesn't end its
            // turn until this is let go.
            let _telling = locked(&run.telling);
            if run.begun.load(Ordering::SeqCst) && !run.is_over() {
                database.cancel();
            }
            run.is_over()
        });
    }

    /// Leaves it, as when it is dropped, to wait for it.
    pub fn leave(self) -> Leaving {
        Leaving(self.shared.clone())
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        let own = self.shared.clone();
        self.shared.clone().insist(move |database| {
            if !*locked(&own.ended) {
                database.cancel();
            }
            *locked(&own.ended)
        });
    }
}

impl Shared {
    fn work(&self, database: &dyn Database, asked: mpsc::Receiver<Job>) {
        while let Ok(job) = asked.recv() {
            if self.closed.load(Ordering::SeqCst) {
                break;
            }
            // One that breaks says nothing: whoever asked hears that.
            let _ = catch_unwind(AssertUnwindSafe(|| job(database)));
        }
    }

    /// `tell` the database to stop until it is over, on a thread of its own:
    /// it may take a while to hear.
    fn insist(self: Arc<Self>, tell: impl Fn(&dyn Database) -> bool + Send + 'static) {
        let telling = thread::Builder::new().name("database-stop".into());
        let _ = telling.spawn(move || {
            for _ in 0..TOLD {
                if *locked(&self.ended) {
                    break;
                }
                let database = locked(&self.database).clone();
                if database.is_some_and(|database| tell(&*database)) {
                    break;
                }
                thread::sleep(AGAIN);
            }
        });
    }
}

/// A statement on its way, which can be stopped.
#[derive(Default)]
pub struct Run {
    stopped: AtomicBool,
    begun: AtomicBool,
    over: AtomicBool,
    /// Held while the database is told to stop it.
    telling: Mutex<()>,
}

impl Run {
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn is_over(&self) -> bool {
        self.over.load(Ordering::SeqCst)
    }

    /// Do it, unless it was stopped before its turn came. How many rows came,
    /// and how it ended.
    pub fn go<R>(
        &self,
        sink: Box<dyn RowSink + Send>,
        run: impl FnOnce(&mut dyn RowSink) -> Result<R, DbProblem>,
    ) -> (u64, Result<R, DbProblem>) {
        let mut passing = Passing {
            sink,
            run: self,
            rows: 0,
        };
        self.begun.store(true, Ordering::SeqCst);
        let ended = match self.is_stopped() {
            true => Err(DbProblem::Cancelled),
            false => run(&mut passing),
        };
        self.over.store(true, Ordering::SeqCst);
        // Who is telling it to stop has to end before the next one begins.
        drop(locked(&self.telling));
        (passing.rows, ended)
    }
}

/// Counts the rows that go by, and lets no more once it is stopped.
struct Passing<'a> {
    sink: Box<dyn RowSink + Send>,
    run: &'a Run,
    rows: u64,
}

impl RowSink for Passing<'_> {
    fn columns(&mut self, columns: &[Column]) {
        self.sink.columns(columns);
    }

    fn rows(&mut self, rows: Vec<Vec<Cell>>) -> bool {
        self.rows += rows.len() as u64;
        self.sink.rows(rows) && !self.run.is_stopped()
    }
}
