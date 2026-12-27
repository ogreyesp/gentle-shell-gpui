use super::*;
use gentle_core::table_query::{Cell, Filter, Kind, Measure, Meta, Row, Shape, Sort, Why};
use std::{
    fs,
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// A folder of a test's own: its files, and `copies` for the engine's.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("gsg-table-test-{}-{next}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path
    }

    fn copies(&self) -> PathBuf {
        self.0.join("copies")
    }

    /// The folders of the tables that are open.
    fn left(&self) -> Vec<PathBuf> {
        let all = fs::read_dir(self.copies()).into_iter().flatten().flatten();
        all.map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect()
    }

    fn wait_for_none_left(&self) {
        let start = Instant::now();
        while !self.left().is_empty() {
            assert!(start.elapsed() < LIMIT, "{:?}", self.left());
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Over `memory` bytes the copy goes to the disk.
    fn open(&self, source: Source, limits: Limits) -> (Table, mpsc::Receiver<Progress>) {
        let (tell, told) = mpsc::channel();
        let table = Table::open_in(self.copies(), limits, source, move |progress| {
            let _ = tell.send(progress);
        });
        (table, told)
    }

    fn ready(&self, name: &str, text: impl AsRef<[u8]>) -> (Table, Meta) {
        let (table, told) = self.open(Source::File(self.file(name, text)), SMALL);
        (table, ready(&told))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const SMALL: Limits = Limits {
    first: 20 << 20,
    memory: 100 << 20,
    part: 8 << 20,
    free: scratch::free,
};
/// Everything to the disk, in parts of nothing.
const LARGE: Limits = Limits {
    first: 0,
    memory: 0,
    part: 4 << 10,
    free: scratch::free,
};

fn next(told: &mpsc::Receiver<Progress>) -> Progress {
    told.recv_timeout(LIMIT).expect("something is told")
}

/// No test waits longer for anything.
const LIMIT: Duration = Duration::from_secs(30);

/// Fails, and doesn't wait for ever, when `work` does.
fn in_time(work: impl FnOnce() + Send + 'static) {
    let (end, ended) = mpsc::channel::<()>();
    let working = thread::spawn(move || {
        let _end = end;
        work();
    });
    let waited = ended.recv_timeout(2 * LIMIT);
    assert_eq!(
        waited,
        Err(mpsc::RecvTimeoutError::Disconnected),
        "it still waits"
    );
    if let Err(panic) = working.join() {
        std::panic::resume_unwind(panic);
    }
}

/// What is told at the end, after the rest.
fn last(told: &mpsc::Receiver<Progress>) -> Progress {
    loop {
        match next(told) {
            Progress::First { .. } | Progress::Reading(_) => {}
            end => return end,
        }
    }
}

fn ready(told: &mpsc::Receiver<Progress>) -> Meta {
    match last(told) {
        Progress::Ready(meta) => meta,
        other => panic!("{other:?}"),
    }
}

fn failed(told: &mpsc::Receiver<Progress>) -> Problem {
    match last(told) {
        Progress::Failed(problem) => problem,
        other => panic!("{other:?}"),
    }
}

fn kinds(meta: &Meta) -> Vec<Kind> {
    meta.columns.iter().map(|column| column.kind).collect()
}

fn names(meta: &Meta) -> Vec<&str> {
    meta.columns.iter().map(|column| &*column.name).collect()
}

fn some(cells: &[&str]) -> Vec<Cell> {
    let cell = |cell: &&str| (!cell.is_empty()).then(|| cell.to_string());
    cells.iter().map(cell).collect()
}

/// A column of the rows a query leaves.
fn column(table: &Table, query: &Query, at: usize) -> Vec<String> {
    let rows = table.rows(query, 0, 500).unwrap();
    assert_eq!(table.count(query).unwrap(), rows.len() as u64);
    let cell = |row: Row| row.cells[at].clone().unwrap_or_default();
    rows.into_iter().map(cell).collect()
}

fn only(filter: Filter) -> Query {
    Query {
        filters: vec![filter],
        ..Query::default()
    }
}

fn sorted(column: usize, descending: bool) -> Query {
    Query {
        sort: Some(Sort { column, descending }),
        ..Query::default()
    }
}

/// `count` rows of a number, a city with an accent, an amount and a day.
fn cities(count: u64) -> String {
    let mut text = String::from("id,city,amount,day\n");
    for n in 1..=count {
        let city = ["Málaga", "Lima", "Oslo"][n as usize % 3];
        let amount = n * 7919 % 10_007;
        text += &format!(
            "{n},{city},{amount}.5,2026-{:02}-{:02}\n",
            n % 12 + 1,
            n % 28 + 1
        );
    }
    text
}

// 1: where it is read to

#[test]
fn a_small_file_is_read_whole_before_it_is_shown() {
    let folder = Folder::new();
    let path = folder.file("a.csv", "id,name\n1,Ana\n2,\n");
    let (table, told) = folder.open(Source::File(path.clone()), SMALL);
    let Progress::Ready(meta) = next(&told) else {
        panic!("not ready")
    };
    assert_eq!(
        (&*meta.title, meta.path, meta.size),
        ("a.csv", Some(path), Some(17))
    );
    assert_eq!((meta.rows, meta.unread_total), (2, 0));
    let rows = table.rows(&Query::default(), 0, 200).unwrap();
    assert_eq!(
        rows[1],
        Row {
            number: 2,
            cells: some(&["2", ""])
        }
    );
    // Nothing of it goes to the disk.
    assert!(!folder.left()[0].join("table.duckdb").exists());
    drop(table);
    folder.wait_for_none_left();
}

#[test]
fn a_table_of_a_conversation_is_read_too() {
    let folder = Folder::new();
    let row = |cells: &[&str]| {
        cells
            .iter()
            .map(|cell| cell.to_string())
            .collect::<Vec<_>>()
    };
    let source = Source::Rows {
        title: "Prices".into(),
        columns: row(&["what", "price"]),
        rows: vec![
            row(&["tea", "2,50"]),
            row(&["coffee", "1,20"]),
            row(&["water"]),
        ],
    };
    let (table, told) = folder.open(source, SMALL);
    let meta = ready(&told);
    assert_eq!(
        (&*meta.title, meta.path.clone(), meta.size),
        ("Prices", None, None)
    );
    assert_eq!(kinds(&meta), [Kind::Text, Kind::Number]);
    assert_eq!(
        column(&table, &sorted(1, false), 0),
        ["coffee", "tea", "water"]
    );
    assert!(!table.changed());
}

#[test]
fn a_large_file_tells_its_first_rows_and_then_how_far_it_is() {
    let folder = Folder::new();
    let path = folder.file("large.csv", cities(20_000));
    let (table, told) = folder.open(Source::File(path), LARGE);
    let Progress::First { columns, rows } = next(&told) else {
        panic!("no first rows")
    };
    assert_eq!((columns.len(), rows.len(), rows[199].number), (4, 200, 200));
    assert_eq!(columns[2].kind, Kind::Number);
    let mut cents = Vec::new();
    let meta = loop {
        match next(&told) {
            Progress::Reading(Some(cent)) => cents.push(cent),
            Progress::Ready(meta) => break meta,
            other => panic!("{other:?}"),
        }
    };
    assert!(cents.len() > 5 && cents.is_sorted() && cents.iter().all(|cent| *cent <= 100));
    assert_eq!(meta.rows, 20_000);
    assert!(folder.left()[0].join("table.duckdb").exists());
    // Read by several parts at once, and in its order all the same.
    let rows = table.rows(&Query::default(), 12_345, 3).unwrap();
    let ids: Vec<_> = rows
        .iter()
        .map(|row| (row.number, row.cells[0].clone().unwrap()))
        .collect();
    assert_eq!(
        ids,
        [
            (12_346, "12346".into()),
            (12_347, "12347".into()),
            (12_348, "12348".into())
        ]
    );
    drop(table);
    folder.wait_for_none_left();
}

#[test]
fn a_copy_that_does_not_fit_is_not_begun() {
    let folder = Folder::new();
    let path = folder.file("large.csv", cities(100));
    let size = fs::metadata(&path).unwrap().len();
    let (_table, told) = folder.open(
        Source::File(path),
        Limits {
            free: |_| Some(10),
            ..LARGE
        },
    );
    assert_eq!(
        next(&told),
        Progress::Failed(Problem::NoRoom {
            needs: size,
            free: 10
        })
    );
    folder.wait_for_none_left();
}

#[test]
fn what_a_crash_left_goes_away_and_nothing_else_does() {
    let folder = Folder::new();
    let (in_use, meta) = folder.ready("a.csv", "a\n1\n");
    assert_eq!(meta.rows, 1);
    let mine = folder.left();
    let left = folder.copies().join("table-1-1");
    let without_lock = folder.copies().join("table-1-2");
    let other = folder.copies().join("table of mine");
    for path in [&left, &without_lock, &other] {
        fs::create_dir(path).unwrap();
        fs::write(path.join("table.duckdb"), "x").unwrap();
    }
    fs::write(left.join("lock"), "").unwrap();
    let (_new, _) = folder.ready("b.csv", "a\n1\n");
    assert!(!left.exists() && !without_lock.exists());
    assert!(other.exists() && mine[0].exists());
    assert_eq!(in_use.count(&Query::default()), Ok(1));
}

// 2: safety

#[test]
fn nothing_reaches_the_file_nor_any_other() {
    let folder = Folder::new();
    let text = cities(50);
    let path = folder.file("mine.csv", &text);
    let other = folder.file("other.csv", "secret\n1\n");
    for limits in [SMALL, LARGE] {
        let (table, told) = folder.open(Source::File(path.clone()), limits);
        ready(&told);
        let (mine, other) = (path.display(), other.display());
        let new = folder.0.join("written.csv");
        let written = new.display();
        for sql in [
            format!("COPY (SELECT 1) TO '{mine}'"),
            format!("COPY (SELECT 1) TO '{mine}' (USE_TMP_FILE false)"),
            format!("COPY (SELECT 1) TO '{written}'"),
            format!("EXPORT DATABASE '{written}'"),
            format!("ATTACH '{written}'"),
            format!("SELECT * FROM read_csv('{mine}')"),
            format!("SELECT * FROM read_csv('{other}')"),
            format!("SELECT * FROM '{other}'"),
            format!("SELECT * FROM read_text('{other}')"),
            format!("SELECT * FROM read_blob('{other}')"),
            format!("SELECT * FROM glob('{}/*')", folder.0.display()),
            "INSTALL httpfs".into(),
            "LOAD httpfs".into(),
            "LOAD json".into(),
            format!("LOAD '{other}'"),
            "SELECT * FROM read_csv('https://127.0.0.1:9/x.csv')".into(),
            "SET enable_external_access = true".into(),
            "RESET enable_external_access".into(),
            format!("SET allowed_paths = ['{other}']"),
            format!("SET allowed_directories = ['{}']", folder.0.display()),
            "SET lock_configuration = false".into(),
            "SET autoload_known_extensions = true".into(),
            "SET memory_limit = '20GB'".into(),
            "SET temp_directory = '/tmp/other'".into(),
            "SET max_temp_directory_size = '900GB'".into(),
            "CREATE PERSISTENT SECRET s (TYPE s3)".into(),
        ] {
            let done = table.sql(&sql);
            assert!(matches!(done, Err(Problem::Other(_))), "{sql}: {done:?}");
        }
        let settings = "SELECT name, value FROM duckdb_settings() WHERE name IN (\
            'enable_external_access', 'autoinstall_known_extensions', \
            'autoload_known_extensions', 'lock_configuration', 'temp_directory') ORDER BY name";
        let settings = table.sql(settings).unwrap();
        let value = |at: usize| settings[at][1].clone().unwrap();
        assert_eq!(
            (value(0), value(1), value(2), value(3)),
            (
                "false".into(),
                "false".into(),
                "false".into(),
                "true".into()
            )
        );
        assert!(
            value(4).starts_with(&*folder.left()[0].to_string_lossy()),
            "{}",
            value(4)
        );
        assert_eq!(
            table.sql("SELECT count(*)::VARCHAR FROM t").unwrap()[0],
            some(&["50"])
        );
        assert!(!new.exists());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        drop(table);
        folder.wait_for_none_left();
    }
}

// 3: order, search and filters

#[test]
fn rows_keep_their_number_whatever_the_order() {
    let folder = Folder::new();
    let (table, _) = folder.ready("a.csv", "n,name\n10,b\n9,a\n,c\n100,B\n9,á\n");
    let all = |query: &Query| -> Vec<u64> {
        table
            .rows(query, 0, 10)
            .unwrap()
            .iter()
            .map(|row| row.number)
            .collect()
    };
    assert_eq!(all(&Query::default()), [1, 2, 3, 4, 5]);
    // By its number, not by its letters; the empty ones last both ways.
    assert_eq!(all(&sorted(0, false)), [2, 5, 1, 4, 3]);
    assert_eq!(all(&sorted(0, true)), [4, 1, 2, 5, 3]);
    assert_eq!(all(&sorted(1, false)), [2, 5, 4, 1, 3]);
    let filtered = Query {
        filters: vec![Filter::Contains {
            column: 1,
            text: "A".into(),
        }],
        ..sorted(1, true)
    };
    assert_eq!(all(&filtered), [5, 2]);
}

#[test]
fn a_page_in_the_middle_comes_from_an_order_saved_once() {
    let folder = Folder::new();
    let path = folder.file("large.csv", cities(20_000));
    let (table, told) = folder.open(Source::File(path), LARGE);
    ready(&told);
    let saved = "SELECT table_name FROM duckdb_tables() WHERE table_name <> 't' ORDER BY 1";
    for query in [
        sorted(2, true),
        Query {
            search: "malaga".into(),
            ..sorted(1, false)
        },
        Query {
            search: "malaga".into(),
            ..Query::default()
        },
    ] {
        let mut whole = Vec::new();
        let count = table.count(&query).unwrap();
        while (whole.len() as u64) < count {
            whole.extend(table.rows(&query, whole.len() as u64, 1500).unwrap());
        }
        let one = table.sql(saved).unwrap();
        table.rows(&query, count / 2, 200).unwrap();
        assert_eq!(table.sql(saved).unwrap(), one);
        assert!((1..=3).contains(&one.len()));
        assert_eq!(whole.len() as u64, count);
        let value = |row: &Row| row.cells[2].clone().unwrap().parse::<f64>().unwrap();
        if query.search.is_empty() {
            assert!(whole.is_sorted_by(|a, b| value(a) >= value(b)));
        } else {
            assert!(whole.is_sorted_by_key(|row| row.number) && count == 6666);
        }
        // The first page, asked by itself, is the same.
        assert_eq!(table.rows(&query, 0, 200).unwrap(), whole[..200]);
    }
}

#[test]
fn search_and_contains_look_at_neither_accents_nor_capitals() {
    let folder = Folder::new();
    let (table, _) = folder.ready("a.csv", "city,x\nMálaga,1\nÁVILA,ñu\nLIMA,3\n100%,_\n");
    let search = |text: &str| {
        let query = Query {
            search: text.into(),
            ..Query::default()
        };
        let contains = only(Filter::Contains {
            column: 0,
            text: text.into(),
        });
        (column(&table, &query, 0), column(&table, &contains, 0))
    };
    assert_eq!(search("MALAGA").0, ["Málaga"]);
    assert_eq!(search("avilá").1, ["ÁVILA"]);
    assert_eq!(search("Ñ"), (vec!["ÁVILA".into()], vec![]));
    // In any column, but never across two of them.
    assert_eq!(search("a1").0, Vec::<String>::new());
    // No sign stands for others.
    assert_eq!(search("%").0, ["100%"]);
    assert_eq!(search("_").0, ["100%"]);
    assert_eq!(search("'; DROP TABLE t; --").0, Vec::<String>::new());
    assert_eq!(table.count(&Query::default()), Ok(4));
}

#[test]
fn every_filter_holds_at_once() {
    let folder = Folder::new();
    let text =
        "who;amount;day\nAna;1,5;01/02/2026\nEva;2,5;28/02/2026 23:59\nAna;;01/03/2026\n;10,0;\n";
    let (table, meta) = folder.ready("a.csv", text);
    assert_eq!(kinds(&meta), [Kind::Text, Kind::Number, Kind::Date]);
    let who = |filter| column(&table, &only(filter), 1);
    let numbers = |from, to| Filter::Numbers {
        column: 1,
        from,
        to,
    };
    assert_eq!(who(numbers(Some(1.5), Some(2.5))), ["1,5", "2,5"]);
    assert_eq!(who(numbers(Some(2.), None)), ["2,5", "10,0"]);
    assert_eq!(who(numbers(None, Some(2.5f64.next_down()))), ["1,5"]);
    let dates = |from: Option<&str>, to: Option<&str>| Filter::Dates {
        column: 2,
        from: from.map(Into::into),
        to: to.map(Into::into),
    };
    assert_eq!(
        who(dates(Some("2026-02-01"), Some("2026-02-28"))),
        ["1,5", "2,5"]
    );
    assert_eq!(who(dates(Some("2026-02-28"), None)), ["2,5", ""]);
    assert_eq!(
        who(Filter::OneOf {
            column: 0,
            values: some(&["Eva", ""])
        }),
        ["2,5", "10,0"]
    );
    assert_eq!(
        who(Filter::OneOf {
            column: 0,
            values: vec![]
        }),
        Vec::<String>::new()
    );
    assert_eq!(who(Filter::Empty { column: 1 }), [""]);
    let both = Query {
        filters: vec![
            Filter::OneOf {
                column: 0,
                values: some(&["Ana"]),
            },
            dates(None, Some("2026-02-15")),
        ],
        ..Query::default()
    };
    assert_eq!(column(&table, &both, 1), ["1,5"]);
    assert!(matches!(
        table.count(&only(Filter::Empty { column: 9 })),
        Err(Problem::Other(_))
    ));
}

// 4: kinds

#[test]
fn a_cell_shows_what_the_file_writes() {
    let folder = Folder::new();
    let text = "zip,amount,day,list,mixed\n08001,1.50,02/03/2026,yes,1\n28013,2.0,25/03/2026,no,n/a\n28014,1e2,3/4/2026,yes,3\n28015, 7 ,3/4/2026,no,4\n";
    let (table, meta) = folder.ready("a.csv", text);
    assert_eq!(
        kinds(&meta),
        [Kind::Text, Kind::Number, Kind::Date, Kind::List, Kind::Text]
    );
    let rows = table.rows(&sorted(1, true), 0, 10).unwrap();
    assert_eq!(
        rows[0].cells,
        some(&["28014", "1e2", "3/4/2026", "yes", "3"])
    );
    assert_eq!(rows[1].cells[1], Some(" 7 ".into()));
    assert_eq!(rows[3].cells[1], Some("1.50".into()));
}

/// The engine reads every value the kinds let through, as they do.
#[test]
fn the_engine_understands_every_way_of_writing() {
    let folder = Folder::new();
    let same: [(&[&str], &str); 13] = [
        (
            &["3.5", "+3.5", "-0.25", ".5", "1e-3", "1E+3", "-0", " 7 "],
            "",
        ),
        (&["3,5", "-0,25", ",5", "12"], ""),
        (&["1,234.50", "999", "1,234,567", "0.5"], ""),
        (&["1.234,50", "999", "1.234.567", "0,5"], ""),
        (
            &[
                "2026-03-02",
                "2026-03-02 10:11",
                "2026-03-02 9:11",
                "2026-03-02T10:11:12",
                "2026-03-02 10:11:12.5",
            ],
            "2026-03-02",
        ),
        (
            &[
                "2026-03-02",
                "2026-03-02T23:11:12Z",
                "2026-03-02 00:11:12.123456+02:00",
                "2026-03-02 10:11-0330",
                "2026-03-02 10:11+01",
            ],
            "2026-03-02",
        ),
        (&["2026/3/2", "2026/03/02 1:02:03"], "2026-03-02"),
        (&["2026-3-2", "2026-03-02 01:02 pm"], "2026-03-02"),
        (
            &[
                "2/3/2026",
                "02/03/2026",
                "02/03/2026 9:05",
                "02/03/2026 10:11:12",
                "02/03/2026 10:11:12.25",
            ],
            "2026-03-02",
        ),
        (&["2.3.2026", "02.03.2026 9:05"], "2026-03-02"),
        (
            &["3/2/2026 1:05 PM", "3/2/2026 11:05:06 am", "3/2/2026"],
            "2026-03-02",
        ),
        (&["2/3/26", "02/03/26"], "2026-03-02"),
        (&["2/3/99", "02/03/99"], "1999-03-02"),
    ];
    for (values, day) in same {
        // A second column says which goes first and what the comma is.
        let hint = if values[0].starts_with("3/2/") {
            "3/25/2026"
        } else {
            ""
        };
        let mut text = String::from("x;y\n");
        for value in values
            .iter()
            .chain([&hint])
            .filter(|value| !value.is_empty())
        {
            text += &format!("{value};1,5\n");
        }
        let (table, meta) = folder.ready("a.csv", &text);
        let kind = if day.is_empty() {
            Kind::Number
        } else {
            Kind::Date
        };
        assert_eq!(meta.columns[0].kind, kind, "{values:?}");
        let filter = if day.is_empty() {
            Filter::Numbers {
                column: 0,
                from: Some(-1e9),
                to: Some(1e9),
            }
        } else {
            Filter::Dates {
                column: 0,
                from: Some(day.into()),
                to: Some(day.into()),
            }
        };
        assert_eq!(column(&table, &only(filter), 0), values, "{values:?}");
    }
}

// 5: awkward files

#[test]
fn awkward_files_are_read() {
    let folder = Folder::new();
    let first = |text: &[u8]| {
        let (table, meta) = folder.ready("a.csv", text);
        let rows = table.rows(&Query::default(), 0, 10).unwrap();
        (
            names(&meta).join("|"),
            rows.first().map(|row| row.cells.clone()),
            meta.rows,
        )
    };
    let two = Some(some(&["1", "Málaga"]));
    assert_eq!(
        first("id;city\n1;Málaga\n".as_bytes()),
        ("id|city".into(), two.clone(), 1)
    );
    assert_eq!(
        first("id\tcity\n1\tMálaga\n".as_bytes()),
        ("id|city".into(), two.clone(), 1)
    );
    assert_eq!(
        first(b"id,city\n1,M\xe1laga\n"),
        ("id|city".into(), two.clone(), 1)
    );
    assert_eq!(
        first("\u{feff}id,city\r\n1,Málaga\r\n".as_bytes()),
        ("id|city".into(), two.clone(), 1)
    );
    assert_eq!(
        first("1,Málaga\n2,Lima\n".as_bytes()),
        ("A|B".into(), two, 2)
    );
    assert_eq!(
        first(b"id,note\n1,\"two\nlines\"\n").1,
        Some(some(&["1", "two\nlines"]))
    );
    assert_eq!(
        first(b"id,,id\n1,2,3\n"),
        ("id|B|id 2".into(), Some(some(&["1", "2", "3"])), 1)
    );
    assert_eq!(first(b"id,name\n"), ("id|name".into(), None, 0));
    assert_eq!(first(b""), ("".into(), None, 0));
    assert_eq!(first(b"\n\n"), ("".into(), None, 0));
}

#[test]
fn nothing_breaks_in_a_table_without_rows_or_columns() {
    let folder = Folder::new();
    let (empty, _) = folder.ready("a.csv", "");
    let search = Query {
        search: "x".into(),
        ..Query::default()
    };
    assert_eq!(empty.count(&Query::default()), Ok(0));
    assert_eq!(empty.rows(&search, 0, 10), Ok(vec![]));
    assert!(matches!(
        empty.summary(&Query::default(), 0),
        Err(Problem::Other(_))
    ));
    let (header, _) = folder.ready("a.csv", "a,b\n");
    let summary = header.summary(&Query::default(), 0).unwrap();
    assert_eq!(
        (summary.empty, summary.different, summary.least),
        (0, 0, None)
    );
    assert_eq!(
        header
            .groups(&Query::default(), 0, Measure::Count, 5)
            .unwrap()
            .total,
        0
    );
    assert_eq!(header.export(&search, &folder.0.join("out.csv")), Ok(0));
    assert_eq!(
        fs::read_to_string(folder.0.join("out.csv")).unwrap(),
        "a,b\n"
    );
}

#[test]
fn a_table_of_very_many_columns_is_searched_too() {
    let folder = Folder::new();
    let row = |what: &str| {
        (0..3000)
            .map(|n| format!("{what}{n}"))
            .collect::<Vec<_>>()
            .join(",")
            + "\n"
    };
    let (table, meta) = folder.ready("a.csv", row("n") + &row("a") + &row("b"));
    assert_eq!((meta.columns.len(), meta.rows), (3000, 2));
    let search = Query {
        search: "B2999".into(),
        ..Query::default()
    };
    assert_eq!(column(&table, &search, 7), ["b7"]);
}

#[test]
fn rows_that_cannot_be_read_are_counted_and_kept_with_their_line() {
    let folder = Folder::new();
    // Some cells have line breaks: the row's number isn't its line.
    let mut text = String::from("id;note;amount\n");
    let mut lines = 1;
    let mut wrong = Vec::new();
    for n in 1..=3000 {
        if n % 20 == 0 {
            wrong.push(lines + 1);
            text += &format!("{n};short\n");
            lines += 1;
        } else {
            text += &format!("{n};\"two\nlines\";{n},5\n");
            lines += 2;
        }
    }
    let path = folder.file("a.csv", text);
    for limits in [SMALL, LARGE] {
        let (table, told) = folder.open(Source::File(path.clone()), limits);
        let meta = ready(&told);
        assert_eq!(names(&meta), ["id", "note", "amount"]);
        assert_eq!(
            (meta.rows, meta.unread_total, meta.unread.len()),
            (2850, 150, 100)
        );
        let told: Vec<u64> = meta.unread.iter().map(|row| row.line).collect();
        assert_eq!(told, wrong[..100]);
        assert_eq!(
            (&*meta.unread[0].text, &meta.unread[0].why),
            ("20;short", &Why::Cells(2))
        );
        // The number is its place in the file, the unread ones counted.
        let rows = table.rows(&Query::default(), 18, 2).unwrap();
        assert_eq!((rows[0].number, rows[1].number), (19, 21));
        assert_eq!(rows[1].cells[0], Some("21".into()));
        let far = table.rows(&Query::default(), 2849, 9).unwrap();
        assert_eq!((far.len(), far[0].number), (1, 2999));
    }
}

#[test]
fn what_is_no_table_says_why() {
    let folder = Folder::new();
    let fails = |path: PathBuf| failed(&folder.open(Source::File(path), SMALL).1);
    assert_eq!(fails(folder.0.join("none.csv")), Problem::Missing);
    assert!(matches!(fails(folder.0.clone()), Problem::Unreadable(_)));
    assert_eq!(
        fails(folder.file("a.png", b"\x89PNG\0\0\0")),
        Problem::NotUtf8
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = folder.file("shut.csv", "a\n1\n");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o0)).unwrap();
        assert!(matches!(fails(path), Problem::Unreadable(_)));
    }
}

// 6: cancelling, reading again, the last question, the file that changes

#[test]
fn a_cancelled_reading_keeps_what_was_read_and_goes_on_when_asked() {
    in_time(|| {
        let folder = Folder::new();
        let path = folder.file("large.csv", cities(200_000));
        let (tell, told) = mpsc::channel();
        let (reach, reached) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let table = Table::open_in(
            folder.copies(),
            LARGE,
            Source::File(path),
            move |progress| {
                // In the middle of it, not before nor after; only the first time.
                if matches!(progress, Progress::Reading(Some(cent)) if cent >= 5)
                    && reach.send(()).is_ok()
                {
                    let _ = wait.recv_timeout(LIMIT);
                }
                let _ = tell.send(progress);
            },
        );
        reached.recv_timeout(LIMIT).expect("it reads");
        drop(reached);
        assert!(matches!(
            table.count(&Query::default()),
            Err(Problem::Other(_))
        ));
        table.cancel();
        drop(go);
        let Progress::Stopped(meta) = last(&told) else {
            panic!("not stopped")
        };
        assert!(meta.rows > 0 && meta.rows < 200_000, "{}", meta.rows);
        assert_eq!(table.count(&Query::default()), Ok(meta.rows));
        let end = table.rows(&Query::default(), meta.rows - 1, 5).unwrap();
        assert_eq!((end.len(), end[0].number), (1, meta.rows));
        assert_eq!(table.rows(&sorted(0, true), 0, 1).unwrap(), end);
        table.resume();
        assert_eq!(ready(&told).rows, 200_000);
        assert_eq!(table.count(&Query::default()), Ok(200_000));
        assert_eq!(folder.left().len(), 1);
    });
}

#[test]
fn a_newer_question_stops_the_one_under_way() {
    in_time(|| {
        let folder = Folder::new();
        let (table, _) = folder.ready("a.csv", cities(1000));
        // A question that would last hours, in the place of each kind.
        type Ask = fn(&Table) -> Result<(), Problem>;
        let asks: [Ask; 4] = [
            |table| table.rows(&Query::default(), 0, 5).map(drop),
            |table| {
                table
                    .count(&Query {
                        search: "lima".into(),
                        ..Query::default()
                    })
                    .map(drop)
            },
            |table| table.summary(&Query::default(), 1).map(drop),
            |table| {
                let groups = table.groups(&Query::default(), 1, Measure::Count, 5);
                groups.map(drop)
            },
        ];
        for (kind, ask) in asks.into_iter().enumerate() {
            let (begin, began) = mpsc::channel();
            let long = thread::spawn({
                let table = table.clone();
                move || table.long_question(kind, &begin)
            });
            began.recv_timeout(LIMIT).expect("it begins");
            // While it goes on, the other kinds are answered.
            asks[(kind + 1) % 4](&table).unwrap();
            assert!(!long.is_finished());
            let start = Instant::now();
            assert_eq!(ask(&table), Ok(()));
            assert!(start.elapsed() < Duration::from_secs(10));
            assert_eq!(long.join().unwrap(), Err(Problem::Superseded));
            assert_eq!(ask(&table), Ok(()));
        }
    });
}

#[test]
fn many_questions_at_once_and_the_last_one_is_answered() {
    in_time(|| {
        let folder = Folder::new();
        let (table, _) = folder.ready("a.csv", cities(30_000));
        for _ in 0..5 {
            let asking: Vec<_> = (0..8)
                .map(|n| {
                    let table = table.clone();
                    thread::spawn(move || {
                        table
                            .rows(&sorted(n % 4, n > 3), 5000, 10)
                            .map(|rows| rows.len())
                    })
                })
                .collect();
            let answers: Vec<_> = asking.into_iter().map(|one| one.join().unwrap()).collect();
            assert!(answers.contains(&Ok(10)));
            assert!(
                answers
                    .iter()
                    .all(|one| matches!(one, Ok(10) | Err(Problem::Superseded))),
                "{answers:?}"
            );
        }
    });
}

#[test]
fn a_file_that_changes_is_noticed_and_read_again() {
    in_time(|| {
        let folder = Folder::new();
        let path = folder.file("a.csv", "a\n1\n");
        let (table, told) = folder.open(Source::File(path.clone()), SMALL);
        ready(&told);
        assert!(!table.changed());
        // As an editor saves it: another file with its name.
        let other = folder.file("a.csv.new", "a,b\n1,2\n3,4\n");
        fs::rename(other, &path).unwrap();
        assert!(table.changed());
        assert_eq!(table.count(&Query::default()), Ok(1));
        table.resume();
        assert_eq!(names(&ready(&told)), ["a", "b"]);
        assert!(!table.changed());
        // Moved away: what was read stays, though it can't be read again.
        fs::rename(&path, folder.0.join("moved.csv")).unwrap();
        assert!(table.changed());
        table.resume();
        assert_eq!(failed(&told), Problem::Missing);
        assert_eq!(table.count(&Query::default()), Ok(2));
    });
}

#[test]
fn a_dropped_table_leaves_neither_threads_nor_files() {
    in_time(|| {
        let folder = Folder::new();
        let path = folder.file("large.csv", cities(200_000));
        // At once, in the middle of the reading, and in the middle of a question.
        let (table, told) = folder.open(Source::File(path.clone()), LARGE);
        drop(table);
        while told.recv_timeout(LIMIT).is_ok() {}
        folder.wait_for_none_left();

        let (table, told) = folder.open(Source::File(path.clone()), LARGE);
        while !matches!(next(&told), Progress::Reading(_)) {}
        drop(table);
        let after = told
            .iter()
            .filter(|told| !matches!(told, Progress::Reading(_)))
            .count();
        // The closure went away with its thread, and nothing more was told.
        assert_eq!(after, 0);
        folder.wait_for_none_left();

        let (table, told) = folder.open(Source::File(path), LARGE);
        ready(&told);
        let asking = thread::spawn({
            let table = table.clone();
            move || {
                table
                    .rows(&sorted(1, true), 100_000, 10)
                    .map(|rows| rows.len())
            }
        });
        drop(table);
        assert_eq!(asking.join().unwrap(), Ok(10));
        folder.wait_for_none_left();
    });
}

// 7: writing it

#[test]
fn what_is_seen_is_written_to_another_file() {
    let folder = Folder::new();
    let text = "n;note\n3;\"a;b\"\n1;\"say \"\"x\"\"\"\n;\"two\nlines\"\n2,5;ñ\n";
    let (table, _) = folder.ready("a.csv", text);
    let to = folder.0.join("out.csv");
    assert_eq!(table.export(&Query::default(), &to), Ok(4));
    assert_eq!(fs::read_to_string(&to).unwrap(), text);
    // Over another file, whole.
    assert_eq!(table.export(&sorted(0, true), &to), Ok(4));
    let sorted_text = "n;note\n3;\"a;b\"\n2,5;ñ\n1;\"say \"\"x\"\"\"\n;\"two\nlines\"\n";
    assert_eq!(fs::read_to_string(&to).unwrap(), sorted_text);
    let tabs = folder.0.join("out.tsv");
    let query = Query {
        search: "2,5".into(),
        ..Query::default()
    };
    assert_eq!(table.export(&query, &tabs), Ok(1));
    assert_eq!(fs::read_to_string(&tabs).unwrap(), "n\tnote\n2,5\tñ\n");
    assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 4);
}

#[test]
fn a_file_without_names_is_written_without_them() {
    let folder = Folder::new();
    let (table, _) = folder.ready("a.csv", "\u{feff}1,Ana\n2,Eva\n");
    let to = folder.0.join("out.csv");
    assert_eq!(table.export(&Query::default(), &to), Ok(2));
    assert_eq!(fs::read_to_string(&to).unwrap(), "\u{feff}1,Ana\n2,Eva\n");
}

#[test]
fn it_never_writes_over_the_file_that_is_open_nor_half_a_file() {
    let folder = Folder::new();
    let text = cities(10);
    let (table, _) = folder.ready("a.csv", &text);
    let path = folder.0.join("a.csv");
    fs::create_dir(folder.0.join("in")).unwrap();
    let mut same = vec![path.clone(), folder.0.join("in").join("..").join("a.csv")];
    #[cfg(unix)]
    {
        same.extend([folder.0.join("link.csv"), folder.0.join("hard.csv")]);
        std::os::unix::fs::symlink(&path, &same[2]).unwrap();
        fs::hard_link(&path, &same[3]).unwrap();
    }
    for to in same {
        let done = table.export(&Query::default(), &to);
        assert!(matches!(done, Err(Problem::Other(_))), "{to:?}: {done:?}");
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    assert!(!table.changed());

    // What can't be done leaves the one there was, and nothing beside it.
    let other = folder.file("other.csv", "mine");
    let wrong = only(Filter::Empty { column: 9 });
    assert!(table.export(&wrong, &other).is_err());
    assert!(
        table
            .export(&Query::default(), &folder.0.join("in"))
            .is_err()
    );
    assert!(
        table
            .export(&Query::default(), &folder.0.join("no/out.csv"))
            .is_err()
    );
    assert_eq!(fs::read_to_string(&other).unwrap(), "mine");
    let left = fs::read_dir(&folder.0).unwrap().flatten();
    assert!(
        left.map(|entry| entry.file_name())
            .all(|name| !name.to_string_lossy().contains("tmp"))
    );
}

// What the summary and the groups say

#[test]
fn a_summary_of_each_kind() {
    let folder = Folder::new();
    let mut text = String::from("amount;day;who\n");
    for n in 0..=100 {
        text += &format!(
            "{n},50;{:02}/{:02}/2026;w{}\n",
            n % 28 + 1,
            n % 12 + 1,
            n % 3
        );
    }
    text += ";;\n";
    let (table, _) = folder.ready("a.csv", text);
    let all = Query::default();
    let amount = table.summary(&all, 0).unwrap();
    assert_eq!(
        (amount.empty, amount.different, amount.average),
        (1, 101, Some(50.5))
    );
    assert_eq!(
        (amount.least, amount.most),
        (Some("0,50".into()), Some("100,50".into()))
    );
    let Shape::Bars(bars) = amount.shape else {
        panic!("no bars")
    };
    assert_eq!(bars.iter().map(|bar| bar.count).sum::<u64>(), 101);
    for bar in &bars {
        // As the view filters by a bar that is pressed.
        let filter = Filter::Numbers {
            column: 0,
            from: Some(bar.from),
            to: Some(bar.to.next_down()),
        };
        assert_eq!(table.count(&only(filter)), Ok(bar.count));
    }
    let day = table.summary(&all, 1).unwrap();
    assert_eq!((day.least, day.average), (Some("01/01/2026".into()), None));
    let Shape::Bars(bars) = day.shape else {
        panic!("no bars")
    };
    assert_eq!((bars.len(), bars[0].from), (12, 20_454.));
    assert_eq!(bars.iter().map(|bar| bar.count).sum::<u64>(), 101);
    let january = Filter::Dates {
        column: 1,
        from: Some("2026-01-01".into()),
        to: Some("2026-01-31".into()),
    };
    assert_eq!(table.count(&only(january)), Ok(bars[0].count));
    let who = table
        .summary(
            &only(Filter::Numbers {
                column: 0,
                from: None,
                to: Some(3.),
            }),
            2,
        )
        .unwrap();
    assert_eq!((who.empty, who.different, who.least), (0, 3, None));
    assert_eq!(
        who.shape,
        Shape::Values(vec![
            (Some("w0".into()), 1),
            (Some("w1".into()), 1),
            (Some("w2".into()), 1)
        ])
    );
}

#[test]
fn groups_and_values_go_from_the_largest() {
    let folder = Folder::new();
    let text = "who;amount;day\na;1,5;2026-01-01\nb;10;2026-01-01\na;2;2026-02-01 10:00\n;4;\nc;;2026-02-01\n";
    let (table, _) = folder.ready("a.csv", text);
    let all = Query::default();
    let named = |groups: Groups| -> (Vec<(String, f64)>, u64) {
        let rows = groups
            .rows
            .into_iter()
            .map(|(cell, much)| (cell.unwrap_or("-".into()), much));
        (rows.collect(), groups.total)
    };
    let of = |by, measure, limit| named(table.groups(&all, by, measure, limit).unwrap());
    let row = |name: &str, much: f64| (name.to_string(), much);
    assert_eq!(
        of(0, Measure::Count, 2),
        (vec![row("a", 2.), row("b", 1.)], 4)
    );
    assert_eq!(
        of(0, Measure::Sum(1), 9),
        (
            vec![row("b", 10.), row("-", 4.), row("a", 3.5), row("c", 0.)],
            4
        )
    );
    // Nothing to give an average of isn't a zero.
    assert_eq!(
        of(0, Measure::Average(1), 9),
        (vec![row("b", 10.), row("-", 4.), row("a", 1.75)], 3)
    );
    assert_eq!(
        of(2, Measure::Count, 9),
        (
            vec![row("2026-01-01", 2.), row("2026-02-01", 2.), row("-", 1.)],
            3
        )
    );
    assert!(matches!(
        table.groups(&all, 0, Measure::Sum(0), 9),
        Err(Problem::Other(_))
    ));
    assert_eq!(
        table.values(0, 2).unwrap(),
        [(Some("a".into()), 2), (Some("b".into()), 1)]
    );

    let mut text = String::from("day,n\n");
    for n in 0..61 {
        text += &format!("2026-{:02}-{:02},1\n", n / 28 + 1, n % 28 + 1);
    }
    let (many, _) = folder.ready("b.csv", text);
    let months = named(many.groups(&all, 0, Measure::Count, 9).unwrap());
    assert_eq!(
        months,
        (
            vec![row("2026-01", 28.), row("2026-02", 28.), row("2026-03", 5.)],
            3
        )
    );
}

/// As the view does when it goes away: its last word, with a question of its
/// still under way in another thread.
#[test]
fn closing_stops_whatever_is_asked() {
    in_time(|| {
        let folder = Folder::new();
        // `rows`, `count`, `summary`, `groups`, and `values`.
        for kind in 0..5 {
            let (table, _) = folder.ready("a.csv", cities(10));
            let (begin, began) = mpsc::channel();
            let long = thread::spawn({
                let table = table.clone();
                move || table.long_question(kind, &begin)
            });
            began.recv_timeout(LIMIT).expect("it begins");
            table.cancel();
            // Whoever asks after it is answered.
            assert_eq!(table.count(&sorted(1, true)), Ok(10));
            assert_eq!(table.values(1, 9).map(|all| all.len()), Ok(3));
            drop(table);
            assert_eq!(long.join().unwrap(), Err(Problem::Superseded), "{kind}");
            folder.wait_for_none_left();
        }
    });
}

/// The file that is written beside another until it is whole.
fn half(folder: &Folder) -> Option<PathBuf> {
    let all = fs::read_dir(&folder.0).unwrap().flatten();
    let mut names = all.map(|entry| entry.path());
    names.find(|path| path.extension().is_some_and(|end| end == "tmp"))
}

#[test]
fn an_export_stops_with_its_table_and_is_nobody_elses_until_it_ends() {
    in_time(|| {
        let folder = Folder::new();
        let (table, _) = folder.ready("a.csv", cities(500_000));
        let to = folder.file("out.csv", "mine");
        let writing = thread::spawn({
            let (table, to) = (table.clone(), to.clone());
            move || table.export(&sorted(1, true), &to)
        });
        let start = Instant::now();
        let path = loop {
            if let Some(path) = half(&folder) {
                break path;
            }
            assert!(start.elapsed() < LIMIT && !writing.is_finished());
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).map(|file| file.permissions().mode() & 0o777);
            assert_eq!(mode.ok(), Some(0o600));
        }
        let _ = &path;
        table.cancel();
        drop(table);
        assert_eq!(writing.join().unwrap(), Err(Problem::Superseded));
        assert_eq!(fs::read_to_string(&to).unwrap(), "mine");
        assert_eq!(half(&folder), None);
        folder.wait_for_none_left();
    });
}

#[cfg(unix)]
#[test]
fn an_export_keeps_the_permissions_and_the_links_there_are() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let folder = Folder::new();
    let (table, _) = folder.ready("a.csv", "a\n1\n");
    let export = |to: &Path| table.export(&Query::default(), to);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let (old, new) = (folder.file("old.csv", "mine"), folder.0.join("new.csv"));
    fs::set_permissions(&old, fs::Permissions::from_mode(0o640)).unwrap();
    assert_eq!((export(&old), export(&new)), (Ok(1), Ok(1)));
    assert_eq!(mode(&old), 0o640);
    // A new one is as any other file of the user's.
    assert_eq!(mode(&new), mode(&folder.0.join("a.csv")));

    // Through a link, in another folder and written from there.
    let there = folder.0.join("there");
    fs::create_dir(&there).unwrap();
    symlink("../old.csv", there.join("link.csv")).unwrap();
    symlink("link.csv", there.join("twice.csv")).unwrap();
    symlink("none.csv", there.join("empty.csv")).unwrap();
    symlink("round.csv", there.join("round.csv")).unwrap();
    fs::write(&old, "mine").unwrap();
    for (link, real) in [("twice.csv", &old), ("empty.csv", &there.join("none.csv"))] {
        assert_eq!(export(&there.join(link)), Ok(1));
        let kind = fs::symlink_metadata(there.join(link)).unwrap().file_type();
        assert!(kind.is_symlink(), "{link}");
        assert_eq!(fs::read_to_string(real).unwrap(), "a\n1\n");
    }
    assert!(
        fs::symlink_metadata(there.join("link.csv"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(mode(&old), 0o640);
    assert!(export(&there.join("round.csv")).is_err());
}

#[test]
fn an_export_can_have_the_longest_name() {
    let folder = Folder::new();
    let (table, _) = folder.ready("a.csv", "a\n1\n");
    let to = folder.0.join("n".repeat(251) + ".csv");
    assert_eq!(table.export(&Query::default(), &to), Ok(1));
    assert_eq!(fs::read_to_string(&to).unwrap(), "a\n1\n");
}

// Where the copies are

#[cfg(unix)]
#[test]
fn a_folder_that_is_not_only_ours_is_not_used() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let folder = Folder::new();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let theirs = folder.0.join("theirs");
    fs::create_dir(&theirs).unwrap();
    let bait = theirs.join("table-1-1");
    fs::create_dir(&bait).unwrap();
    symlink(&theirs, folder.copies()).unwrap();
    fs::create_dir(folder.0.join("copies-1")).unwrap();
    fs::set_permissions(folder.0.join("copies-1"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(folder.0.join("copies-2"), "a file").unwrap();
    let (table, _) = folder.ready("a.csv", "a\n1\n");
    // Nothing went through the link, nor away.
    assert_eq!(fs::read_dir(&theirs).unwrap().count(), 1);
    assert_eq!(fs::read_dir(folder.0.join("copies-1")).unwrap().count(), 0);
    let own = folder.0.join("copies-3");
    assert_eq!(mode(&own), 0o700);
    let of_table = fs::read_dir(&own)
        .unwrap()
        .flatten()
        .map(|entry| entry.path());
    let of_table: Vec<_> = of_table.filter(|path| path.is_dir()).collect();
    assert_eq!((of_table.len(), mode(&of_table[0])), (1, 0o700));
    drop(table);
}

#[test]
fn a_lock_that_nobody_lets_go_is_not_waited_for() {
    in_time(|| {
        let folder = Folder::new();
        drop(folder.ready("a.csv", "a\n1\n"));
        folder.wait_for_none_left();
        let held = fs::File::options()
            .write(true)
            .open(folder.copies().join("lock"));
        let held = held.unwrap();
        held.lock().unwrap();
        let (table, _) = folder.ready("a.csv", "a\n1\n");
        assert_eq!(table.count(&Query::default()), Ok(1));
        assert!(folder.left().is_empty());
        // What a crash leaves in the other folder goes away too.
        let left = folder.0.join("copies-1").join("table-1-1");
        fs::create_dir(&left).unwrap();
        drop(held);
        let _new = folder.ready("b.csv", "a\n1\n");
        assert!(!left.exists());
        assert_eq!(folder.left().len(), 1);
    });
}

// A file that changes while it is read, and the disk

#[test]
fn a_file_that_changes_while_it_is_read_is_told() {
    in_time(|| {
        let folder = Folder::new();
        let text = cities(100_000);
        type Change = fn(&Path, &str);
        let changes: [(&str, Change); 3] = [
            ("shorter", |path, text| {
                let file = fs::File::options().write(true).open(path).unwrap();
                file.set_len(text.len() as u64 / 2).unwrap();
            }),
            ("written over", |path, text| {
                fs::write(path, text.replace("Lima", "Roma")).unwrap()
            }),
            ("longer", |path, text| {
                fs::write(path, text.repeat(2)).unwrap()
            }),
        ];
        for (name, change) in changes {
            let path = folder.file("large.csv", &text);
            let (tell, told) = mpsc::channel();
            let (changing, own) = (std::cell::Cell::new(true), text.clone());
            let of = path.clone();
            let source = Source::File(path);
            let table = Table::open_in(folder.copies(), LARGE, source, move |progress| {
                let middle = matches!(progress, Progress::Reading(Some(cent)) if cent >= 20);
                if middle && changing.replace(false) {
                    change(&of, &own);
                }
                let _ = tell.send(progress);
            });
            let end = last(&told);
            assert!(
                matches!(&end, Progress::Stopped(meta) if meta.rows > 0),
                "{name}: {end:?}"
            );
            assert!(table.changed(), "{name}");
            table.resume();
            assert!(matches!(last(&told), Progress::Ready(_)), "{name}");
            assert!(!table.changed(), "{name}");
        }
    });
}

#[test]
fn the_former_copy_is_gone_before_the_disk_is_measured() {
    in_time(|| {
        /// No room for two copies.
        fn free(root: &Path) -> Option<u64> {
            let all = fs::read_dir(root).into_iter().flatten().flatten();
            let copies = all.filter(|entry| entry.path().join("table.duckdb").exists());
            Some(if copies.count() == 0 {
                u64::MAX >> 1
            } else {
                0
            })
        }
        let folder = Folder::new();
        let path = folder.file("large.csv", cities(5000));
        let (table, told) = folder.open(Source::File(path), Limits { free, ..LARGE });
        assert_eq!(ready(&told).rows, 5000);
        table.resume();
        assert_eq!(ready(&told).rows, 5000);
        // Nor is it kept by a question that goes on.
        let (begin, began) = mpsc::channel();
        let long = thread::spawn({
            let table = table.clone();
            move || table.long_question(1, &begin)
        });
        began.recv_timeout(LIMIT).expect("it begins");
        table.resume();
        assert_eq!(ready(&told).rows, 5000);
        assert_eq!(long.join().unwrap(), Err(Problem::Superseded));
    });
}

// The orders that are saved

fn orders(table: &Table) -> Vec<String> {
    let sql = "SELECT table_name FROM duckdb_tables() WHERE table_name <> 't' ORDER BY 1";
    let all = table.sql(sql).unwrap().into_iter();
    all.map(|mut row| row.remove(0).unwrap()).collect()
}

#[test]
fn the_order_used_last_is_the_one_that_stays() {
    let folder = Folder::new();
    let (table, _) = folder.ready("a.csv", cities(3000));
    let far = |query: &Query| table.rows(query, 2000, 10).unwrap();
    far(&sorted(0, true));
    far(&sorted(1, true));
    far(&sorted(2, true));
    assert_eq!(orders(&table), ["order_1", "order_2", "order_3"]);
    // Asked again, also by its count, the first is the newest.
    far(&sorted(0, true));
    far(&sorted(3, true));
    assert_eq!(orders(&table), ["order_1", "order_3", "order_4"]);
}

#[test]
fn an_order_that_could_not_be_dropped_is_dropped_later() {
    let folder = Folder::new();
    let (table, _) = folder.ready("a.csv", cities(3000));
    let far = |column, descending| {
        let rows = table.rows(&sorted(column, descending), 2000, 10);
        assert_eq!(rows.map(|rows| rows.len()), Ok(10));
    };
    (0..3).for_each(|column| far(column, true));
    // Somebody else has it in hand: the engine refuses.
    table.sql("BEGIN").unwrap();
    table.sql("DROP TABLE order_1").unwrap();
    far(3, true);
    table.sql("ROLLBACK").unwrap();
    assert!(orders(&table).contains(&"order_1".to_string()));
    far(3, true);
    assert_eq!(orders(&table), ["order_2", "order_3", "order_4"]);
}

// Verifier's

#[test]
fn a_folder_never_has_the_name_of_one_that_is_being_closed() {
    let folder = Folder::new();
    let one = scratch::Scratch::new(&folder.copies()).unwrap();
    let first = one.copy();
    drop(one);
    let two = scratch::Scratch::new(&folder.copies()).unwrap();
    assert_ne!(two.copy(), first);
}

#[cfg(unix)]
#[test]
fn it_never_writes_over_the_file_it_read_though_it_moved() {
    let folder = Folder::new();
    let text = cities(10);
    let (table, _) = folder.ready("a.csv", &text);
    let moved = folder.0.join("moved.csv");
    fs::rename(folder.0.join("a.csv"), &moved).unwrap();
    let done = table.export(&sorted(0, true), &moved);
    assert!(matches!(done, Err(Problem::Other(_))), "{done:?}");
    assert_eq!(fs::read_to_string(&moved).unwrap(), text);
}

#[test]
fn every_bar_of_days_can_be_filtered_by() {
    use gentle_core::table_ask::day_of;
    let folder = Folder::new();
    let text = "day,x\n0001-01-01,1\n2026-01-05,1\n9999-12-31,1\n";
    let (table, _) = folder.ready("a.csv", text);
    let Shape::Bars(bars) = table.summary(&Query::default(), 0).unwrap().shape else {
        panic!("no bars")
    };
    for bar in bars {
        let filter = Filter::Dates {
            column: 0,
            from: Some(day_of(bar.from)),
            to: Some(day_of(bar.to - 1.)),
        };
        assert_eq!(table.count(&only(filter)), Ok(bar.count), "{bar:?}");
    }
}

#[test]
fn it_never_writes_over_the_file_it_read_by_any_way_to_it() {
    let folder = Folder::new();
    let text = cities(10);
    let (table, _) = folder.ready("a.csv", &text);
    let path = folder.0.join("a.csv");
    let (moved, other) = (folder.0.join("moved.csv"), folder.0.join("other.csv"));
    fs::rename(&path, &moved).unwrap();
    // Another one has its name now: neither of them.
    fs::write(&path, "new").unwrap();
    for to in [&moved, &path] {
        let done = table.export(&sorted(0, true), to);
        assert!(matches!(done, Err(Problem::Other(_))), "{to:?}: {done:?}");
    }
    #[cfg(unix)]
    {
        fs::hard_link(&moved, folder.0.join("hard.csv")).unwrap();
        std::os::unix::fs::symlink(&moved, folder.0.join("link.csv")).unwrap();
        for to in ["hard.csv", "link.csv"] {
            assert!(table.export(&sorted(0, true), &folder.0.join(to)).is_err());
        }
    }
    assert_eq!(fs::read_to_string(&moved).unwrap(), text);
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(table.export(&sorted(0, true), &other), Ok(10));
}

#[test]
fn a_file_between_small_and_large_tells_its_first_rows_at_once() {
    let folder = Folder::new();
    let path = folder.file("a.csv", cities(1000));
    let (table, told) = folder.open(
        Source::File(path),
        Limits {
            first: 1000,
            ..SMALL
        },
    );
    let Progress::First { rows, .. } = next(&told) else {
        panic!("no first rows")
    };
    assert_eq!(rows.len(), 200);
    assert_eq!(ready(&told).rows, 1000);
    assert!(!folder.left()[0].join("table.duckdb").exists());
    drop(table);
}

#[test]
fn what_a_crash_left_goes_away_when_the_app_starts() {
    let folder = Folder::new();
    scratch::sweep(&folder.copies());
    assert!(!folder.copies().exists());
    let (table, _) = folder.ready("a.csv", "a\n1\n");
    let left = folder.copies().join("table-1-1");
    fs::create_dir(&left).unwrap();
    fs::write(left.join("lock"), "").unwrap();
    fs::write(left.join("table.duckdb"), "his data").unwrap();
    scratch::sweep(&folder.copies());
    assert_eq!(folder.left().len(), 1);
    assert!(!left.exists());
    drop(table);
}

#[test]
fn what_a_killed_export_left_goes_away_with_the_next_to_its_name() {
    let folder = Folder::new();
    let (table, _) = folder.ready("a.csv", "a\n1\n");
    let to = folder.0.join("out.csv");
    let own = std::process::id();
    let half = |name: &str, process, next| {
        folder
            .0
            .join(export::half_name(&folder.0.join(name), process, next))
    };
    let held = half("out.csv", 1, 7);
    let stay = [
        held.clone(),
        half("other.csv", 1, 0),
        // One of this app's, that may be about to be locked.
        half("out.csv", own, 1 << 40),
        folder.0.join(".gentle-table-mine.tmp"),
        half("out.csv", 1, 0).with_extension("tmp2"),
    ];
    let dead = half("out.csv", 1, 0);
    for path in stay.iter().chain([&dead]) {
        fs::write(path, "his data").unwrap();
    }
    let lock = fs::File::options().write(true).open(&held).unwrap();
    lock.lock().unwrap();
    assert_eq!(table.export(&Query::default(), &to), Ok(1));
    assert!(!dead.exists());
    for path in stay {
        assert!(path.exists(), "{path:?}");
    }
}

#[test]
fn sentences_with_commas_are_one_column() {
    let folder = Folder::new();
    let text = "note\nhello, world\nyes\n\"quoted, too\"\nno\na, b, c\nfine\n";
    let (table, meta) = folder.ready("a.csv", text);
    assert_eq!(
        (names(&meta), meta.rows, meta.unread_total),
        (vec!["note"], 6, 0)
    );
    let found = column(&table, &Query::default(), 0);
    assert_eq!(
        found,
        [
            "hello, world",
            "yes",
            "quoted, too",
            "no",
            "a, b, c",
            "fine"
        ]
    );
    let to = folder.0.join("out.csv");
    assert_eq!(table.export(&Query::default(), &to), Ok(6));
    let written = fs::read_to_string(&to).unwrap();
    assert!(
        written.starts_with("note\n\"hello, world\"\nyes\n"),
        "{written}"
    );
}

#[test]
fn a_very_long_cell_is_a_cell() {
    let folder = Folder::new();
    let long = "line, one\n".repeat(600_000);
    let text = format!("id,note\n1,\"{long}\"\n2,x\n");
    let path = folder.file("a.csv", text);
    for limits in [SMALL, LARGE] {
        let (table, told) = folder.open(Source::File(path.clone()), limits);
        let meta = ready(&told);
        assert_eq!((meta.rows, meta.unread_total), (2, 0));
        let rows = table.rows(&Query::default(), 0, 5).unwrap();
        assert_eq!(rows[0].cells[1].as_deref(), Some(&*long));
    }
}
