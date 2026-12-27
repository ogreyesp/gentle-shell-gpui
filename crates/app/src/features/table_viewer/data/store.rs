//! The copy of a table inside DuckDB, and the questions that are asked of it.

use super::{locked, scratch::Scratch};
use duckdb::{
    Config, Connection, InterruptHandle, ToSql, params_from_iter,
    types::{ToSqlOutput, ValueRef},
};
use gentle_core::table_query::{
    Bar, Cell, Groups, Measure, Meta, Problem, Query, Row, Shape, Summary, bars,
    csv::Format,
    kinds::How,
    sql::{self, Bound, Condition, Held, Wrong, quote},
};
use std::{
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::Duration,
};

/// The memory a table's engine keeps to, more or less.
const MEMORY: &str = "1GB";
/// The groups of a column with more days than these are its months.
pub(super) const DAYS: u64 = 60;
/// The most repeated values of a summary.
const VALUES: usize = 10;
/// A page that ends before this row is asked for by itself; one further down
/// comes from the whole order, saved.
const NEAR: u64 = 1000;
/// The orders that are kept: the last ones asked for.
const ORDERS: usize = 3;

/// A value for the engine.
pub(super) enum Put<'a> {
    Whole(u64),
    Number(f64),
    Text(Option<&'a str>),
}

impl ToSql for Put<'_> {
    fn to_sql(&self) -> duckdb::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::Borrowed(match self {
            Self::Whole(number) => ValueRef::BigInt(*number as i64),
            Self::Number(number) => ValueRef::Double(*number),
            Self::Text(text) => text.map_or(ValueRef::Null, |text| ValueRef::Text(text.as_bytes())),
        }))
    }
}

fn bound(values: &[Bound]) -> impl Iterator<Item = Put<'_>> {
    values.iter().map(|value| match value {
        Bound::Text(text) => Put::Text(Some(text)),
        Bound::Number(number) => Put::Number(*number),
    })
}

pub(super) fn problem(error: duckdb::Error) -> Problem {
    let text = error.to_string();
    Problem::Other(text.lines().next().unwrap_or_default().into())
}

fn wrong(wrong: Wrong) -> Problem {
    Problem::Other(wrong.to_string())
}

/// An engine with an empty table `t`: the place of each row, its number in the
/// file, and `c0`, `c1`… as the file writes them. It is shut to everything
/// that is outside, and to being opened again, before it holds anything:
/// nothing of the file goes through it but its cells.
pub(super) fn engine(
    scratch: &Scratch,
    on_disk: bool,
    free: Option<u64>,
    width: usize,
) -> duckdb::Result<Connection> {
    let spill = free.unwrap_or(2 << 30) / 2;
    let config = Config::default()
        .max_memory(MEMORY)?
        .enable_autoload_extension(false)?
        .with("autoinstall_known_extensions", "false")?
        .with("allow_community_extensions", "false")?
        .with("allow_persistent_secrets", "false")?
        .with("temp_directory", scratch.spill().to_string_lossy())?
        .with(
            "max_temp_directory_size",
            format!("{}MiB", (spill >> 20).max(1)),
        )?;
    let db = if on_disk {
        Connection::open_with_flags(scratch.copy(), config)?
    } else {
        Connection::open_in_memory_with_flags(config)?
    };
    let columns: String = (0..width).map(|at| format!(", c{at} VARCHAR")).collect();
    db.execute_batch(&format!(
        "PRAGMA disable_checkpoint_on_shutdown; \
         SET enable_external_access = false; \
         SET lock_configuration = true; \
         CREATE TABLE t (place BIGINT, n BIGINT{columns})"
    ))?;
    Ok(db)
}

/// Fields in the order they go away: the engine, and then its files.
pub(super) struct Store {
    rows: Lane,
    count: Lane,
    summary: Lane,
    /// For the questions that nothing stops, each on a copy of it.
    other: Mutex<Connection>,
    /// Only `rows` changes them.
    orders: Mutex<Orders>,
    columns: Vec<Held>,
    meta: Meta,
    format: Option<Format>,
    _scratch: Scratch,
}

#[derive(Default)]
struct Orders {
    saved: Vec<Saved>,
    next: u64,
}

/// The rows a query leaves, in its order.
struct Saved {
    query: Query,
    table: String,
    rows: u64,
}

impl Store {
    pub(super) fn new(
        db: Connection,
        scratch: Scratch,
        meta: Meta,
        how: Vec<How>,
        format: Option<Format>,
    ) -> duckdb::Result<Self> {
        let held = |(at, how)| Held {
            name: format!("c{at}"),
            how,
        };
        Ok(Self {
            rows: Lane::new(&db)?,
            count: Lane::new(&db)?,
            summary: Lane::new(&db)?,
            other: Mutex::new(db),
            orders: Mutex::default(),
            columns: how.into_iter().enumerate().map(held).collect(),
            meta,
            format,
            _scratch: scratch,
        })
    }

    pub(super) fn meta(&self) -> &Meta {
        &self.meta
    }

    pub(super) fn format(&self) -> Option<&Format> {
        self.format.as_ref()
    }

    /// A connection for one question.
    pub(super) fn own(&self) -> Result<Connection, Problem> {
        locked(&self.other).try_clone().map_err(problem)
    }

    pub(super) fn condition(&self, query: &Query) -> Result<Condition, Problem> {
        let condition = sql::condition(query, &self.columns).map_err(wrong)?;
        Ok(condition.unwrap_or_else(|| Condition {
            sql: "true".into(),
            bound: Vec::new(),
        }))
    }

    pub(super) fn order(&self, query: &Query) -> Result<String, Problem> {
        sql::order(query.sort, &self.columns, "place").map_err(wrong)
    }

    /// The cells of a row, after a comma.
    pub(super) fn cells(&self) -> String {
        let name = |held: &Held| format!(", {}", quote(&held.name));
        self.columns.iter().map(name).collect()
    }

    fn column(&self, at: usize) -> Result<&Held, Problem> {
        self.columns.get(at).ok_or_else(|| wrong(Wrong::Column(at)))
    }

    pub(super) fn rows(
        &self,
        query: &Query,
        first: u64,
        count: usize,
    ) -> Result<Vec<Row>, Problem> {
        let condition = self.condition(query)?;
        let order = self.order(query)?;
        let end = first.saturating_add(count as u64).min(i64::MAX as u64);
        let cells = self.cells();
        self.rows.ask(|db| {
            if condition.sql == "true" && query.sort.is_none() {
                let sql = format!(
                    "SELECT n{cells} FROM t WHERE place >= {first} AND place < {end} ORDER BY place"
                );
                return page(db, &sql);
            }
            // Which rows they are, and then their cells: carrying these along
            // while the rows are ordered takes too much in a wide table.
            let which = if end <= NEAR && self.saved(query).is_none() {
                let sql = format!(
                    "SELECT rowid FROM t WHERE {} ORDER BY {order} LIMIT {count} OFFSET {first}",
                    condition.sql
                );
                let mut asked = db.prepare(&sql)?;
                let found = asked.query_map(params_from_iter(bound(&condition.bound)), |row| {
                    row.get::<_, i64>(0)
                })?;
                let found: Vec<i64> = found.collect::<Result<_, _>>()?;
                if found.is_empty() {
                    return Ok(Vec::new());
                }
                let turns = found.iter().enumerate();
                let turns: Vec<_> = turns.map(|(turn, at)| format!("({turn}, {at})")).collect();
                format!("VALUES {}", turns.join(", "))
            } else {
                let table = match self.saved(query) {
                    Some((table, _)) => table,
                    None => self.save(db, query, &condition, &order)?,
                };
                format!("SELECT rowid, r FROM {table} WHERE rowid >= {first} AND rowid < {end}")
            };
            let sql = format!(
                "SELECT n{cells} FROM ({which}) AS o(turn, r) JOIN t ON t.rowid = o.r \
                 ORDER BY o.turn"
            );
            page(db, &sql)
        })
    }

    fn saved(&self, query: &Query) -> Option<(String, u64)> {
        let orders = locked(&self.orders);
        let found = orders.saved.iter().find(|saved| saved.query == *query);
        found.map(|saved| (saved.table.clone(), saved.rows))
    }

    /// Orders the rows once, for every page of them.
    fn save(
        &self,
        db: &Connection,
        query: &Query,
        condition: &Condition,
        order: &str,
    ) -> duckdb::Result<String> {
        let table = {
            let mut orders = locked(&self.orders);
            orders.next += 1;
            format!("order_{}", orders.next)
        };
        db.execute_batch(&format!("CREATE TABLE {table} (r BIGINT)"))?;
        let filled = db.execute(
            &format!(
                "INSERT INTO {table} SELECT rowid FROM t WHERE {} ORDER BY {order}",
                condition.sql
            ),
            params_from_iter(bound(&condition.bound)),
        );
        let rows = match filled {
            Ok(rows) => rows as u64,
            Err(error) => {
                let _ = db.execute_batch(&format!("DROP TABLE {table}"));
                return Err(error);
            }
        };
        let mut orders = locked(&self.orders);
        if orders.saved.len() == ORDERS {
            let oldest = orders.saved.remove(0);
            let _ = db.execute_batch(&format!("DROP TABLE {}", oldest.table));
        }
        orders.saved.push(Saved {
            query: query.clone(),
            table: table.clone(),
            rows,
        });
        Ok(table)
    }

    pub(super) fn count(&self, query: &Query) -> Result<u64, Problem> {
        let condition = self.condition(query)?;
        if condition.sql == "true" {
            return Ok(self.meta.rows);
        }
        if let Some((_, rows)) = self.saved(query) {
            return Ok(rows);
        }
        let sql = format!("SELECT count(*) FROM t WHERE {}", condition.sql);
        self.count.ask(|db| {
            db.query_row(&sql, params_from_iter(bound(&condition.bound)), |row| {
                row.get(0)
            })
        })
    }

    pub(super) fn summary(&self, query: &Query, column: usize) -> Result<Summary, Problem> {
        let held = self.column(column)?;
        let condition = self.condition(query)?;
        let rows = format!("FROM t WHERE {}", condition.sql);
        let (name, value) = (quote(&held.name), held.value());
        self.summary.ask(|db| {
            let own = || params_from_iter(bound(&condition.bound));
            let (total, written, different): (u64, u64, u64) = db.query_row(
                &format!("SELECT count(*), count({name}), count(DISTINCT {name}) {rows}"),
                own(),
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            let mut summary = Summary {
                empty: total - written,
                different,
                least: None,
                most: None,
                average: None,
                shape: Shape::Bars(Vec::new()),
            };
            // A day, as those since 1970: what a bar of days goes by.
            let (spread, average) = match held.how {
                How::Text | How::List => {
                    let sql = format!(
                        "SELECT {name}, count(*) {rows} AND {name} IS NOT NULL \
                         GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT {VALUES}"
                    );
                    summary.shape = Shape::Values(counted(db, &sql, &condition.bound)?);
                    return Ok(summary);
                }
                How::Number(_) => ("v", "avg(v)"),
                How::Date(_) => (
                    "date_diff('day', DATE '1970-01-01', CAST(v AS DATE))",
                    "NULL::DOUBLE",
                ),
            };
            let from = format!("FROM (SELECT {name} AS c, {value} AS v {rows})");
            let sql = format!(
                "SELECT arg_min(c, v), arg_max(c, v), {average}, \
                 CAST(min({spread}) AS DOUBLE), CAST(max({spread}) AS DOUBLE) {from}"
            );
            let ends: (Option<f64>, Option<f64>);
            (summary.least, summary.most, summary.average, ends) =
                db.query_row(&sql, own(), |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        (row.get(3)?, row.get(4)?),
                    ))
                })?;
            let (Some(least), Some(most)) = ends else {
                return Ok(summary);
            };
            let ends = match held.how {
                How::Date(_) => bars::days(least as i64, most as i64),
                _ => bars::numbers(least, most),
            };
            let each =
                vec![format!("count(*) FILTER ({spread} >= ? AND {spread} < ?)"); ends.len()];
            let edges = ends
                .iter()
                .flat_map(|&(from, to)| [from, to].map(Put::Number));
            let bars = db.query_row(
                &format!("SELECT {} {from}", each.join(", ")),
                params_from_iter(edges.chain(bound(&condition.bound))),
                |row| {
                    let bar = |(at, &(from, to)): (usize, &(f64, f64))| {
                        let count = row.get(at)?;
                        Ok(Bar { from, to, count })
                    };
                    ends.iter().enumerate().map(bar).collect()
                },
            )?;
            summary.shape = Shape::Bars(bars);
            Ok(summary)
        })
    }

    pub(super) fn groups(
        &self,
        query: &Query,
        by: usize,
        measure: Measure,
        limit: usize,
    ) -> Result<Groups, Problem> {
        let held = self.column(by)?;
        let condition = self.condition(query)?;
        let rows = format!("FROM t WHERE {}", condition.sql);
        let number = |column: usize| match self.column(column)? {
            held if matches!(held.how, How::Number(_)) => Ok(held.value()),
            _ => Err(wrong(Wrong::Kind(column))),
        };
        // A group without numbers has no average, and adds up to nothing.
        let (much, having) = match measure {
            Measure::Count => ("CAST(count(*) AS DOUBLE)".into(), String::new()),
            Measure::Sum(of) => (format!("coalesce(fsum({}), 0)", number(of)?), String::new()),
            Measure::Average(of) => {
                let value = number(of)?;
                (
                    format!("avg({value})"),
                    format!("HAVING count({value}) > 0"),
                )
            }
        };
        let db = self.own()?;
        let ask = || -> duckdb::Result<Groups> {
            let own = || params_from_iter(bound(&condition.bound));
            let mut group = quote(&held.name);
            if matches!(held.how, How::Date(_)) {
                let value = held.value();
                let sql = format!("SELECT count(DISTINCT CAST({value} AS DATE)) {rows}");
                let days: u64 = db.query_row(&sql, own(), |row| row.get(0))?;
                let way = if days > DAYS { "%Y-%m" } else { "%Y-%m-%d" };
                group = format!("strftime({value}, '{way}')");
            }
            let sql = format!(
                "SELECT g, m, count(*) OVER () \
                 FROM (SELECT {group} AS g, {much} AS m {rows} GROUP BY 1 {having}) \
                 ORDER BY m DESC, g NULLS LAST LIMIT {limit}"
            );
            let mut groups = Groups {
                rows: Vec::new(),
                total: 0,
            };
            let mut asked = db.prepare(&sql)?;
            let mut found = asked.query(own())?;
            while let Some(row) = found.next()? {
                groups.rows.push((row.get(0)?, row.get(1)?));
                groups.total = row.get(2)?;
            }
            Ok(groups)
        };
        ask().map_err(problem)
    }

    pub(super) fn values(&self, column: usize, limit: usize) -> Result<Vec<(Cell, u64)>, Problem> {
        let name = quote(&self.column(column)?.name);
        let sql = format!(
            "SELECT {name}, count(*) FROM t GROUP BY 1 ORDER BY 2 DESC, 1 NULLS LAST LIMIT {limit}"
        );
        counted(&self.own()?, &sql, &[]).map_err(problem)
    }

    #[cfg(test)]
    pub(super) fn typed(&self, sql: &str) -> Result<Vec<Vec<Cell>>, Problem> {
        let db = locked(&self.other);
        let ask = || -> duckdb::Result<Vec<Vec<Cell>>> {
            let mut asked = db.prepare(sql)?;
            let mut found = asked.query([])?;
            let mut all = Vec::new();
            while let Some(row) = found.next()? {
                let width = row.as_ref().column_count();
                all.push((0..width).map(|at| row.get(at)).collect::<Result<_, _>>()?);
            }
            Ok(all)
        };
        ask().map_err(problem)
    }

    #[cfg(test)]
    pub(super) fn endless(
        &self,
        kind: usize,
        began: &std::sync::mpsc::Sender<()>,
    ) -> Result<(), Problem> {
        [&self.rows, &self.count, &self.summary][kind].ask(|db| {
            let _ = began.send(());
            db.query_row(
                "SELECT sum(a.range % 7 * b.range) FROM range(10000000) a, range(10000000) b",
                [],
                |_| Ok(()),
            )
        })
    }
}

/// Rows, each its number and its cells after it.
fn page(db: &Connection, sql: &str) -> duckdb::Result<Vec<Row>> {
    let mut asked = db.prepare(sql)?;
    let found = asked.query_map([], |row| {
        let width = row.as_ref().column_count();
        Ok(Row {
            number: row.get(0)?,
            cells: (1..width).map(|at| row.get(at)).collect::<Result<_, _>>()?,
        })
    })?;
    found.collect()
}

fn counted(db: &Connection, sql: &str, values: &[Bound]) -> duckdb::Result<Vec<(Cell, u64)>> {
    let mut asked = db.prepare(sql)?;
    let found = asked.query_map(params_from_iter(bound(values)), |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    found.collect()
}

/// The connection of one kind of question: a new one stops the one under way.
struct Lane {
    state: Mutex<LaneState>,
    free: Condvar,
    stop: Arc<InterruptHandle>,
}

struct LaneState {
    /// The last question asked.
    newest: u64,
    /// Not here while a question uses it.
    db: Option<Connection>,
}

impl Lane {
    fn new(db: &Connection) -> duckdb::Result<Self> {
        let db = db.try_clone()?;
        Ok(Self {
            stop: db.interrupt_handle(),
            free: Condvar::new(),
            state: Mutex::new(LaneState {
                newest: 0,
                db: Some(db),
            }),
        })
    }

    fn ask<T>(&self, question: impl Fn(&Connection) -> duckdb::Result<T>) -> Result<T, Problem> {
        let mut state = locked(&self.state);
        state.newest += 1;
        let own = state.newest;
        let db = loop {
            if state.newest != own {
                return Err(Problem::Superseded);
            }
            if let Some(db) = state.db.take() {
                break db;
            }
            // The one under way is older: only the newest goes on here. Again
            // and again, for it may be between two of its steps, where nothing
            // hears it.
            self.stop.interrupt();
            let waited = self.free.wait_timeout(state, Duration::from_millis(5));
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        };
        drop(state);
        let taken = Taken {
            lane: self,
            db: Some(db),
        };
        let db = taken.db.as_ref().expect("until it is dropped");
        let mut answer = question(db);
        // A stop that came late for the question before isn't for this one.
        while matches!(&answer, Err(error) if error.to_string().contains("INTERRUPT"))
            && locked(&self.state).newest == own
        {
            answer = question(db);
        }
        drop(taken);
        if locked(&self.state).newest != own {
            return Err(Problem::Superseded);
        }
        answer.map_err(problem)
    }
}

/// Gives the connection back, also when the question panics.
struct Taken<'a> {
    lane: &'a Lane,
    db: Option<Connection>,
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        locked(&self.lane.state).db = self.db.take();
        self.lane.free.notify_all();
    }
}
