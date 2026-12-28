//! An open connection and the one thread that speaks with it. What is asked
//! waits its turn there, never on the thread that draws. With the [`Link`]
//! goes all of it: what runs is stopped, what waits is never asked, and the
//! database is left.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::Duration;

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
    ended: AtomicBool,
}

fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What is told once, when it is; nothing when its thread went before.
pub type Answer<R> = async_channel::Receiver<R>;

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
                own.ended.store(true, Ordering::SeqCst);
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
        shared.insist(move || run.over.load(Ordering::SeqCst), {
            let run = self.shared.clone();
            move || run.closed.load(Ordering::SeqCst)
        });
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::SeqCst);
        let own = self.shared.clone();
        let over = move || own.ended.load(Ordering::SeqCst);
        self.shared.clone().insist(over, || false);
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

    /// Tell the database to stop until `over`, on a thread of its own: it may
    /// take a while to hear.
    fn insist(
        self: Arc<Self>,
        over: impl Fn() -> bool + Send + 'static,
        given_up: impl Fn() -> bool + Send + 'static,
    ) {
        let telling = thread::Builder::new().name("database-stop".into());
        let _ = telling.spawn(move || {
            for _ in 0..TOLD {
                if over() || given_up() {
                    break;
                }
                let database = locked(&self.database).clone();
                if let Some(database) = database {
                    database.cancel();
                }
                if over() {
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
    over: AtomicBool,
}

impl Run {
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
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
        let ended = match self.is_stopped() {
            true => Err(DbProblem::Cancelled),
            false => run(&mut passing),
        };
        self.over.store(true, Ordering::SeqCst);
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
