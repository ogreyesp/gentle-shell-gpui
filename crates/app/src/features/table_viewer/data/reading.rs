//! Reading a file into the engine: one thread at a time takes the next part of
//! it, several read their cells and put them in the table. Each part waits for
//! its turn to know the numbers of its rows, so a reading that is stopped
//! leaves the beginning of the file, without holes.

use super::{
    Limits, locked,
    scratch::{self, Scratch},
    store::{Put, Store, engine, problem},
};
use duckdb::{Appender, Connection, appender_params_from_iter};
use gentle_core::table_query::{
    Cell, Column, Meta, Problem, Progress, Row, Source, Unread,
    csv::{self, Format},
    kinds::{Guess, How, settle},
};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Seek, Take},
    path::Path,
    sync::{
        Condvar, Mutex, PoisonError,
        atomic::{AtomicU8, Ordering},
    },
    thread,
    time::SystemTime,
};

/// How much of a file says how it is written.
const SAMPLE: u64 = 1 << 20;
/// The rows told before it is read whole.
const FIRST: usize = 200;
/// A record longer than this isn't one of a table.
const LONGEST: usize = 64 << 20;

/// How a reading is told to stop.
#[derive(Default)]
pub(super) struct Stop(AtomicU8);

impl Stop {
    const CANCELLED: u8 = 1;
    const ABANDONED: u8 = 2;

    /// What was read stays.
    pub(super) fn cancel(&self) {
        self.0.fetch_max(Self::CANCELLED, Ordering::Relaxed);
    }

    /// Nobody waits for it any more, nor is told.
    pub(super) fn abandon(&self) {
        self.0.store(Self::ABANDONED, Ordering::Relaxed);
    }

    pub(super) fn is_abandoned(&self) -> bool {
        self.0.load(Ordering::Relaxed) == Self::ABANDONED
    }

    pub(super) fn is_asked(&self) -> bool {
        self.0.load(Ordering::Relaxed) != 0
    }
}

/// What tells a file from another, or from itself once changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    #[cfg(unix)]
    place: (u64, u64),
}

impl Stamp {
    pub(super) fn of(path: &Path) -> io::Result<Self> {
        fs::metadata(path).map(|file| Self::new(&file))
    }

    fn new(file: &Metadata) -> Self {
        Self {
            size: file.len(),
            modified: file.modified().ok(),
            created: file.created().ok(),
            #[cfg(unix)]
            place: {
                use std::os::unix::fs::MetadataExt;
                (file.dev(), file.ino())
            },
        }
    }
}

pub(super) struct Reading<'a> {
    pub(super) root: &'a Path,
    pub(super) limits: Limits,
    pub(super) stop: &'a Stop,
    pub(super) tell: &'a (dyn Fn(Progress) + Sync),
    /// Called once it is known that it can be read.
    pub(super) begun: &'a (dyn Fn(Option<Stamp>) + Sync),
}

fn unreadable(error: io::Error) -> Problem {
    match error.kind() {
        io::ErrorKind::NotFound => Problem::Missing,
        _ => Problem::Unreadable(error.to_string()),
    }
}

impl Reading<'_> {
    /// The table, and whether it is whole.
    pub(super) fn read(&self, source: &Source) -> Result<(Store, bool), Problem> {
        match source {
            Source::File(path) => self.file(path),
            Source::Rows {
                title,
                columns,
                rows,
            } => self.written(title, columns, rows),
            // Whoever runs the query fills it (`filling`): there is nothing
            // here to read.
            Source::Result { .. } => Err(Problem::Other("nobody filled it".into())),
        }
    }

    fn file(&self, path: &Path) -> Result<(Store, bool), Problem> {
        // Asked before it is opened: to open a pipe would wait for its writer.
        if !fs::metadata(path).map_err(unreadable)?.is_file() {
            return Err(Problem::Unreadable("it isn't a file".into()));
        }
        let mut file = File::open(path).map_err(unreadable)?;
        let stamp = Stamp::new(&file.metadata().map_err(unreadable)?);
        let size = stamp.size;
        let mut sample = Vec::new();
        let taken = file.by_ref().take(SAMPLE).read_to_end(&mut sample);
        let whole = (taken.map_err(unreadable)? as u64) < SAMPLE;
        let format = csv::look(&sample, whole).map_err(|_| Problem::NotUtf8)?;
        let large = size > self.limits.memory;
        let free = self.limits.spare.or_else(|| scratch::free(self.root));
        if let Some(free) = free.filter(|free| large && *free < size) {
            return Err(Problem::NoRoom { needs: size, free });
        }
        (self.begun)(Some(stamp));
        if large {
            if !whole {
                sample.truncate(csv::cut(&sample, &format, true));
            }
            (self.tell)(first_rows(sample, &format));
        }

        let scratch = Scratch::new(self.root).map_err(unreadable)?;
        let db = engine(&scratch, large, free, format.names.len()).map_err(problem)?;
        file.rewind().map_err(unreadable)?;
        let parts = Mutex::new(Parts {
            file: file.take(size),
            rest: Vec::new(),
            next: 0,
            ended: false,
        });
        let copy = Copying {
            reading: self,
            format: &format,
            size,
            parts,
            tally: Mutex::default(),
            turn: Condvar::new(),
        };
        copy.run(&db).map_err(|failed| {
            // The disk may fill up while it is written.
            let free = scratch::free(self.root).filter(|_| large);
            match (failed, free) {
                (Problem::Other(text), Some(free)) if is_full(&text) => {
                    Problem::NoRoom { needs: size, free }
                }
                (other, _) => other,
            }
        })?;
        let ended = locked(&copy.parts).ended;
        let mut tally = std::mem::take(&mut *locked(&copy.tally));
        tally
            .guesses
            .resize_with(format.names.len(), Guess::default);
        let how = settle(&tally.guesses, format.delimiter);
        let meta = Meta {
            title: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: Some(path.to_path_buf()),
            size: Some(size),
            columns: columns(&format.names, &how),
            rows: tally.rows,
            unread: tally.unread,
            unread_total: tally.unread_total,
        };
        let store = Store::new(db, scratch, meta, how, Some(format)).map_err(problem)?;
        Ok((store, ended))
    }

    /// A table that is already in memory.
    fn written(
        &self,
        title: &str,
        written: &[String],
        rows: &[Vec<String>],
    ) -> Result<(Store, bool), Problem> {
        (self.begun)(None);
        let widest = rows.iter().map(Vec::len).max().unwrap_or(0);
        let names = csv::names(written, written.len().max(widest));
        let scratch = Scratch::new(self.root).map_err(unreadable)?;
        let db = engine(&scratch, false, scratch::free(self.root), names.len()).map_err(problem)?;
        let mut guesses = vec![Guess::default(); names.len()];
        let mut fill = || -> duckdb::Result<()> {
            let mut into = db.appender("t")?;
            for (at, row) in rows.iter().enumerate() {
                let cells = (0..names.len()).map(|column| {
                    let cell = row.get(column).map(String::as_str);
                    cell.filter(|cell| !cell.is_empty())
                });
                for (guess, cell) in guesses.iter_mut().zip(cells.clone()) {
                    cell.into_iter().for_each(|cell| guess.see(cell));
                }
                put(&mut into, at as u64, at as u64 + 1, cells)?;
            }
            into.flush()
        };
        fill().map_err(problem)?;
        let how = settle(&guesses, b',');
        let meta = Meta {
            title: title.into(),
            path: None,
            size: None,
            columns: columns(&names, &how),
            rows: rows.len() as u64,
            unread: Vec::new(),
            unread_total: 0,
        };
        let store = Store::new(db, scratch, meta, how, None).map_err(problem)?;
        Ok((store, true))
    }
}

fn is_full(error: &str) -> bool {
    let error = error.to_lowercase();
    ["no space left", "not enough space", "disk full"]
        .iter()
        .any(|full| error.contains(full))
}

fn columns(names: &[String], how: &[How]) -> Vec<Column> {
    let column = |(name, how): (&String, &How)| Column {
        name: name.clone(),
        kind: how.kind(),
    };
    names.iter().zip(how).map(column).collect()
}

fn put<'a>(
    into: &mut Appender<'_>,
    at: u64,
    number: u64,
    cells: impl Iterator<Item = Option<&'a str>>,
) -> duckdb::Result<()> {
    let whole = [Put::Whole(at), Put::Whole(number)];
    into.append_row(appender_params_from_iter(
        whole.into_iter().chain(cells.map(Put::Text)),
    ))
}

fn first_rows(sample: Vec<u8>, format: &Format) -> Progress {
    let part = Part::read(sample, format, true);
    let row = |at: usize| Row {
        number: u64::from(part.rows.places[at]) + 1,
        cells: part
            .row(at)
            .map(|cell| cell.map(Into::into))
            .collect::<Vec<Cell>>(),
    };
    Progress::First {
        columns: columns(&format.names, &settle(&part.guesses, format.delimiter)),
        rows: (0..part.rows.places.len().min(FIRST)).map(row).collect(),
    }
}

/// A part of the file, read.
struct Part {
    rows: csv::Rows,
    guesses: Vec<Guess>,
}

impl Part {
    fn read(text: Vec<u8>, format: &Format, first: bool) -> Self {
        let mut part = Self {
            rows: csv::read(text, format, first),
            guesses: Vec::new(),
        };
        let mut guesses = vec![Guess::default(); format.names.len()];
        for at in 0..part.rows.places.len() {
            for (guess, cell) in guesses.iter_mut().zip(part.row(at)) {
                cell.into_iter().for_each(|cell| guess.see(cell));
            }
        }
        part.guesses = guesses;
        part
    }

    fn row(&self, at: usize) -> impl Iterator<Item = Option<&str>> {
        let width = self.rows.cells.len() / self.rows.places.len();
        self.rows.cells[at * width..][..width]
            .iter()
            .map(|&(from, to)| {
                let cell = self.rows.text.get(from as usize..to as usize);
                cell.filter(|cell| !cell.is_empty())
            })
    }
}

/// What is still to be read of the file.
struct Parts {
    file: Take<File>,
    /// The record that the last part left in two.
    rest: Vec<u8>,
    next: usize,
    ended: bool,
}

/// What the parts so far add up to.
#[derive(Default)]
struct Tally {
    turn: usize,
    rows: u64,
    records: u64,
    lines: u64,
    bytes: u64,
    unread: Vec<Unread>,
    unread_total: u64,
    guesses: Vec<Guess>,
    cent: Option<u8>,
    /// One of the threads failed: nobody's turn will come.
    broken: bool,
}

struct Copying<'a> {
    reading: &'a Reading<'a>,
    format: &'a Format,
    size: u64,
    parts: Mutex<Parts>,
    tally: Mutex<Tally>,
    turn: Condvar,
}

impl Copying<'_> {
    fn run(&self, db: &Connection) -> Result<(), Problem> {
        let threads = thread::available_parallelism().map_or(1, |threads| threads.get());
        // Each holds some thousands of rows of its own: few of a wide table.
        let threads = threads
            .min(8)
            .min(self.size.div_ceil(self.reading.limits.part as u64) as usize)
            .min(1024 / self.format.names.len().max(1))
            .max(1);
        let own = (0..threads)
            .map(|_| db.try_clone())
            .collect::<Result<Vec<_>, _>>();
        let own = own.map_err(problem)?;
        thread::scope(|scope| {
            let all: Vec<_> = own
                .into_iter()
                .map(|db| {
                    scope.spawn(move || {
                        let _break = Break(self);
                        let done = self.work(&db);
                        if done.is_err() {
                            self.break_off();
                        }
                        done
                    })
                })
                .collect();
            let mut done = Ok(());
            for one in all {
                let one = one.join();
                let one = one.unwrap_or_else(|_| Err(Problem::Other("the reading broke".into())));
                done = done.and(one);
            }
            done
        })
    }

    /// The parts of one thread, all in one transaction: the engine writes them
    /// to the disk as they come, and once.
    fn work(&self, db: &Connection) -> Result<(), Problem> {
        db.execute_batch("BEGIN").map_err(problem)?;
        let mut into = db.appender("t").map_err(problem)?;
        while let Some((turn, text)) = self.next()? {
            let bytes = text.len() as u64;
            let mut part = Part::read(text, self.format, turn == 0);
            let Some((rows, records)) = self.count(turn, bytes, &mut part) else {
                break;
            };
            for (at, &place) in part.rows.places.iter().enumerate() {
                let number = records + u64::from(place) + 1;
                put(&mut into, rows + at as u64, number, part.row(at)).map_err(problem)?;
            }
        }
        into.flush().map_err(problem)?;
        drop(into);
        db.execute_batch("COMMIT").map_err(problem)
    }

    /// The next whole records of the file, and their turn.
    fn next(&self) -> Result<Option<(usize, Vec<u8>)>, Problem> {
        let mut parts = locked(&self.parts);
        if parts.ended || self.reading.stop.is_asked() {
            return Ok(None);
        }
        let mut text = std::mem::take(&mut parts.rest);
        loop {
            let more = self.reading.limits.part.max(text.len()) as u64;
            let taken = parts.file.by_ref().take(more).read_to_end(&mut text);
            if taken.map_err(unreadable)? as u64 != more {
                parts.ended = true;
                break;
            }
            let whole = csv::cut(&text, self.format, parts.next == 0);
            if whole > 0 {
                parts.rest = text.split_off(whole);
                break;
            }
            if text.len() > LONGEST {
                return Err(Problem::Unreadable("a line has no end".into()));
            }
        }
        let turn = parts.next;
        parts.next += 1;
        Ok(Some((turn, text)))
    }

    /// Adds a part once the ones before it are; the rows and the records that
    /// there were. None when one of them never will.
    fn count(&self, turn: usize, bytes: u64, part: &mut Part) -> Option<(u64, u64)> {
        let mut tally = locked(&self.tally);
        while tally.turn != turn {
            if tally.broken {
                return None;
            }
            let waited = self.turn.wait(tally);
            tally = waited.unwrap_or_else(PoisonError::into_inner);
        }
        let before = (tally.rows, tally.records);
        let lines = tally.lines;
        for mut unread in part.rows.unread.drain(..) {
            if tally.unread.len() < csv::KEPT {
                // From the line of its part, from 0, to the file's, from 1.
                unread.line += lines + 1;
                tally.unread.push(unread);
            }
        }
        tally.turn += 1;
        tally.rows += part.rows.places.len() as u64;
        tally.records += part.rows.records;
        tally.lines += part.rows.lines;
        tally.unread_total += part.rows.unread_total;
        let own = std::mem::take(&mut part.guesses);
        if tally.guesses.is_empty() {
            tally.guesses = own;
        } else {
            let all = tally.guesses.iter_mut().zip(own);
            all.for_each(|(all, own)| all.join(own));
        }
        tally.bytes += bytes;
        let cent = (tally.bytes * 100).checked_div(self.size);
        let cent = cent.map(|cent| cent.min(100) as u8);
        if self.size > self.reading.limits.memory && cent != tally.cent {
            tally.cent = cent;
            (self.reading.tell)(Progress::Reading(cent));
        }
        drop(tally);
        self.turn.notify_all();
        Some(before)
    }

    fn break_off(&self) {
        locked(&self.tally).broken = true;
        self.turn.notify_all();
    }
}

/// A thread that panics doesn't leave the others waiting for its turn.
struct Break<'a>(&'a Copying<'a>);

impl Drop for Break<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.break_off();
        }
    }
}
