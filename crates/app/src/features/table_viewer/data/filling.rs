//! A table whose rows come from outside: what a query of a database gives,
//! as it comes. An empty text stays apart from nothing, and the columns hold
//! what the database says of them. It lives in the memory of the engine, and
//! what doesn't fit there in the table's own folder: both go with the table.

use super::{
    LIMITS, Limits, Shared, Table, locked,
    reading::Stop,
    scratch::{self, Scratch},
    store::{Put, Store, engine, problem},
};
use duckdb::{Connection, appender_params_from_iter};
use gentle_core::{
    db::model::RowSink,
    table_query::{
        Cell, Column, Kind, Meta, Problem, Progress, Row, Source,
        kinds::{Day, Decimals, How, Order},
    },
};
use std::{path::PathBuf, sync::Arc};

/// The rows told before they are all there.
const FIRST: usize = 200;

/// Where the rows are put. When it is dropped they are all there, and the
/// table can be asked.
pub struct Filling {
    shared: Arc<Shared>,
    stop: Arc<Stop>,
    title: String,
    columns: Vec<Column>,
    /// None before the columns are told.
    held: Option<(Connection, Scratch)>,
    failed: Option<Problem>,
    rows: u64,
}

impl Table {
    /// A table to be filled by who has the other half, from any thread. It is
    /// told the first rows when they come, and that it is ready when the
    /// other half is dropped; `cancel`, or closing the table, make that one
    /// say that it wants no more.
    pub fn fill(
        title: impl Into<String>,
        told: impl Fn(Progress) + Send + 'static,
    ) -> (Self, Filling) {
        Self::fill_in(scratch::root(), LIMITS, title.into(), told)
    }

    fn fill_in(
        root: PathBuf,
        limits: Limits,
        title: String,
        told: impl Fn(Progress) + Send + 'static,
    ) -> (Self, Filling) {
        let source = Source::Result {
            title: title.clone(),
        };
        let table = Self::empty(root, limits, source, true, told);
        let shared = table.shared().clone();
        let stop = locked(&shared.state).stop.clone();
        let filling = Filling {
            shared,
            stop,
            title,
            columns: Vec::new(),
            held: None,
            failed: None,
            rows: 0,
        };
        (table, filling)
    }
}

/// In the place of reading it again: how it is, once it is whole.
pub(super) fn tell_again(shared: &Shared) {
    let state = locked(&shared.state);
    let stopped = state.stop.is_asked();
    let store = state.store.clone();
    drop(state);
    if let Ok(store) = store {
        shared.tell(ended(store.meta().clone(), stopped));
    }
}

fn ended(meta: Meta, stopped: bool) -> Progress {
    if stopped {
        Progress::Stopped(meta)
    } else {
        Progress::Ready(meta)
    }
}

/// How the drivers write each kind: days as in the standard, numbers with a
/// point.
fn how(kind: Kind) -> How {
    match kind {
        Kind::Text => How::Text,
        Kind::List => How::List,
        Kind::Number => How::Number(Decimals {
            comma: false,
            grouped: false,
        }),
        Kind::Date => How::Date(Day {
            order: Order::YearFirst,
            separator: '-',
            padded: true,
            times: Day::ALONE | Day::MINUTES | Day::SECONDS | Day::FRACTION,
            zoned: true,
        }),
    }
}

impl Filling {
    fn begin(&self) -> Result<(Connection, Scratch), Problem> {
        let root = &self.shared.root;
        let scratch = Scratch::new(root).map_err(|error| Problem::Unreadable(error.to_string()))?;
        let db = engine(&scratch, false, scratch::free(root), self.columns.len());
        Ok((db.map_err(problem)?, scratch))
    }

    fn put(&self, db: &Connection, rows: &[Vec<Cell>]) -> duckdb::Result<()> {
        let mut into = db.appender("t")?;
        for (at, row) in (self.rows..).zip(rows) {
            // Always as many as there are columns.
            let cells = (0..self.columns.len()).map(|at| row.get(at).and_then(Option::as_deref));
            let places = [Put::Whole(at), Put::Whole(at + 1)];
            into.append_row(appender_params_from_iter(
                places.into_iter().chain(cells.map(Put::Text)),
            ))?;
        }
        into.flush()
    }
}

impl RowSink for Filling {
    fn columns(&mut self, columns: &[Column]) {
        self.columns = columns.into();
        match self.begin() {
            Ok(held) => self.held = Some(held),
            Err(failed) => self.failed = Some(failed),
        }
    }

    fn rows(&mut self, rows: Vec<Vec<Cell>>) -> bool {
        if self.failed.is_some() || self.stop.is_asked() {
            return false;
        }
        let Some((db, _)) = &self.held else {
            return false;
        };
        if let Err(error) = self.put(db, &rows) {
            self.failed = Some(problem(error));
            return false;
        }
        if self.rows == 0 && !rows.is_empty() {
            let first = rows.iter().take(FIRST).zip(1..);
            self.shared.tell(Progress::First {
                columns: self.columns.clone(),
                rows: first
                    .map(|(cells, number)| Row {
                        number,
                        cells: cells.clone(),
                    })
                    .collect(),
            });
        }
        self.rows += rows.len() as u64;
        !self.stop.is_asked()
    }
}

impl Drop for Filling {
    fn drop(&mut self) {
        let held = match (self.failed.take(), self.held.take()) {
            (Some(failed), _) => Err(failed),
            (None, Some(held)) => Ok(held),
            (None, None) => Err(Problem::Other("the query gave no table".into())),
        };
        let store = held.and_then(|(db, scratch)| {
            let meta = Meta {
                title: std::mem::take(&mut self.title),
                path: None,
                size: None,
                columns: std::mem::take(&mut self.columns),
                rows: self.rows,
                unread: Vec::new(),
                unread_total: 0,
            };
            let how = meta.columns.iter().map(|column| how(column.kind)).collect();
            Store::new(db, scratch, meta, how, None).map_err(problem)
        });
        let mut state = locked(&self.shared.state);
        if self.stop.is_abandoned() {
            // Nobody has the table any more. Out of the lock: it closes a
            // database and removes its folder.
            drop(state);
            return drop(store);
        }
        let end = match store {
            Ok(store) => {
                let meta = store.meta().clone();
                state.store = Ok(Arc::new(store));
                ended(meta, self.stop.is_asked())
            }
            Err(failed) => {
                state.store = Err(failed.clone());
                Progress::Failed(failed)
            }
        };
        drop(state);
        self.shared.tell(end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gentle_core::table_query::{Filter, Query, Shape, Sort};
    use std::{
        fs,
        path::Path,
        sync::mpsc,
        time::{Duration, Instant},
    };

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("gsg-table-filling-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }

        fn fill(&self) -> (Table, Filling, mpsc::Receiver<Progress>) {
            let (tell, told) = mpsc::channel();
            let told_to = move |progress| {
                let _ = tell.send(progress);
            };
            let (table, filling) =
                Table::fill_in(self.0.clone(), LIMITS, "Query 1".into(), told_to);
            (table, filling, told)
        }

        /// Every file and folder under it, but the lock of them all.
        fn left(&self) -> Vec<PathBuf> {
            fn look(folder: &Path, found: &mut Vec<PathBuf>) {
                for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        look(&path, found);
                    }
                    found.push(path);
                }
            }
            let mut found = Vec::new();
            look(&self.0, &mut found);
            found.retain(|path| path.parent() != Some(&self.0) || path.is_dir());
            found
        }

        fn wait_for_nothing(&self) {
            let start = Instant::now();
            while !self.left().is_empty() {
                assert!(
                    start.elapsed() < Duration::from_secs(20),
                    "{:?}",
                    self.left()
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn column(name: &str, kind: Kind) -> Column {
        Column {
            name: name.into(),
            kind,
        }
    }

    fn row(cells: &[Option<&str>]) -> Vec<Cell> {
        cells.iter().map(|cell| cell.map(Into::into)).collect()
    }

    fn next(told: &mpsc::Receiver<Progress>) -> Progress {
        told.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    #[test]
    fn the_rows_of_a_query_are_seen_as_they_are() {
        let folder = Folder::new("seen");
        let (table, mut filling, told) = folder.fill();
        // Until it is whole nobody asks it.
        assert!(table.count(&Query::default()).is_err());
        let columns = [
            column("id", Kind::Number),
            column("name", Kind::Text),
            column("at", Kind::Date),
            column("name", Kind::List),
        ];
        filling.columns(&columns);
        let first = vec![
            row(&[
                Some("9007199254740993"),
                Some(""),
                Some("2026-03-02 10:00:00+00"),
                Some("a"),
            ]),
            row(&[Some("-1.50"), None, None, Some("b")]),
        ];
        assert!(filling.rows(first.clone()));
        let Progress::First {
            columns: seen,
            rows,
        } = next(&told)
        else {
            panic!("the first ones come at once")
        };
        assert_eq!((seen, rows.len()), (columns.to_vec(), 2));
        assert!(filling.rows(vec![row(&[
            Some("1e3"),
            Some("x"),
            Some("2026-03-01"),
            Some("a")
        ])]));
        drop(filling);
        let Progress::Ready(meta) = next(&told) else {
            panic!("it is whole")
        };
        assert_eq!((&*meta.title, meta.rows, meta.path), ("Query 1", 3, None));
        assert_eq!(meta.columns, columns);

        let all = table.rows(&Query::default(), 0, 10).unwrap();
        assert_eq!(
            all.iter().map(|row| row.number).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!([all[0].cells.clone(), all[1].cells.clone()].to_vec(), first);
        // Nothing isn't an empty text, also to look for it.
        let empty = |filter| {
            let query = Query {
                filters: vec![filter],
                ..Query::default()
            };
            table.count(&query).unwrap()
        };
        assert_eq!(empty(Filter::Empty { column: 1 }), 1);
        let texts = vec![Some(String::new())];
        assert_eq!(
            empty(Filter::OneOf {
                column: 1,
                values: texts
            }),
            1
        );
        assert_eq!(table.summary(&Query::default(), 1).unwrap().empty, 1);
        // Numbers and days are taken for what they are.
        let sorted = |column| {
            let sort = Some(Sort {
                column,
                descending: false,
            });
            let query = Query {
                sort,
                ..Query::default()
            };
            let rows = table.rows(&query, 0, 10).unwrap();
            rows.iter().map(|row| row.number).collect::<Vec<_>>()
        };
        assert_eq!(sorted(0), [2, 3, 1]);
        assert_eq!(sorted(2), [3, 1, 2]);
        let numbers = table.summary(&Query::default(), 0).unwrap();
        assert!(matches!(numbers.shape, Shape::Bars(_)));
    }

    #[test]
    fn asking_for_it_again_runs_nothing_and_changes_nothing() {
        let folder = Folder::new("again");
        let (table, mut filling, told) = folder.fill();
        table.resume();
        filling.columns(&[column("a", Kind::Text)]);
        assert!(filling.rows(vec![row(&[Some("x")])]));
        next(&told);
        table.cancel();
        assert!(!filling.rows(vec![row(&[Some("y")])]), "it wants no more");
        drop(filling);
        assert!(matches!(next(&told), Progress::Stopped(meta) if meta.rows == 1));
        // It answers the same, for who waits for it.
        table.resume();
        assert!(matches!(next(&told), Progress::Stopped(meta) if meta.rows == 1));
        assert_eq!(table.rows(&Query::default(), 0, 9).unwrap().len(), 1);
        assert!(!table.changed());
    }

    #[test]
    fn a_query_without_rows_or_without_anything_ends_too() {
        let folder = Folder::new("none");
        let (table, mut filling, told) = folder.fill();
        filling.columns(&[column("a", Kind::Text)]);
        drop(filling);
        assert!(matches!(next(&told), Progress::Ready(meta) if meta.rows == 0));
        assert_eq!(table.count(&Query::default()), Ok(0));
        // As a collection without documents.
        let (table, mut filling, told) = folder.fill();
        filling.columns(&[]);
        drop(filling);
        assert!(matches!(next(&told), Progress::Ready(meta) if meta.columns.is_empty()));
        assert_eq!(table.rows(&Query::default(), 0, 9), Ok(Vec::new()));
        // It was wrong: no columns came.
        let (_table, filling, told) = folder.fill();
        drop(filling);
        assert!(matches!(next(&told), Progress::Failed(_)));
    }

    #[test]
    fn closing_it_stops_who_fills_it_and_leaves_no_file() {
        let folder = Folder::new("files");
        let secret = "a very particular text";
        let (table, mut filling, told) = folder.fill();
        filling.columns(&[column("a", Kind::Text)]);
        for _ in 0..20 {
            assert!(filling.rows(vec![row(&[Some(secret)]); 1000]));
        }
        for path in folder.left().iter().filter(|path| path.is_file()) {
            let held = fs::read(path).unwrap();
            let found = held
                .windows(secret.len())
                .any(|part| part == secret.as_bytes());
            assert!(!found, "{path:?}");
        }
        drop(table);
        assert!(!filling.rows(vec![row(&[Some("x")])]), "nobody has it");
        drop(filling);
        assert!(!told.iter().any(|told| matches!(told, Progress::Ready(_))));
        folder.wait_for_nothing();

        let (table, mut filling, told) = folder.fill();
        filling.columns(&[column("a", Kind::Text)]);
        assert!(filling.rows(vec![row(&[Some(secret)])]));
        drop(filling);
        next(&told);
        next(&told);
        drop(table);
        folder.wait_for_nothing();
    }

    #[test]
    fn it_can_be_filled_from_another_thread() {
        fn goes<T: Send + 'static>(_: &T) {}
        let folder = Folder::new("thread");
        let (_table, filling, _told) = folder.fill();
        goes(&filling);
    }
}
