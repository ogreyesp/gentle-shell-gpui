//! SQLite. Its wall: the file is opened to be read only, `query_only` holds,
//! an authorizer denies whatever reaches other files or changes a setting,
//! and a statement runs only if SQLite itself says that it reads and gives
//! columns.

use super::{
    COUNTED, Database, PEEK, clean::Cleaner, locked, no_table, out::Out, quoted, stop::Stopper,
};
use gentle_core::{
    db::{
        guard::{self, pragma_reads},
        model::{
            Catalog, Connection, DbProblem, Engine, Field, ForeignKey, Index, Ran, RowSink,
            TableId, TableInfo, TableKind,
        },
        values,
    },
    table_query::{Cell, Column},
};
use rusqlite::{
    Connection as Handle, Error, ErrorCode, InterruptHandle, OpenFlags, Row,
    config::DbConfig,
    hooks::{AuthAction, AuthContext, Authorization},
    types::ValueRef,
};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, SystemTime},
};

pub(super) struct Sqlite {
    path: PathBuf,
    file: Mutex<File>,
    /// Of the file that is open now.
    interrupt: Mutex<InterruptHandle>,
    stopper: Stopper,
}

struct File {
    db: Handle,
    /// The file as it was, when it was opened as one that nobody writes.
    still: Option<Stamp>,
}

type Stamp = (u64, Option<SystemTime>);

impl Sqlite {
    pub(super) fn open(to: &Connection) -> Result<Self, DbProblem> {
        let path = PathBuf::from(&to.database);
        // The file itself, not a link to it: its log is beside it.
        let path = fs::canonicalize(&path).map_or(path, plain);
        let there = fs::metadata(&path);
        // Asked first: SQLite says little, and would wait for a pipe.
        if !there.is_ok_and(|file| file.is_file()) {
            return Err(DbProblem::Unreachable("there is no file there".into()));
        }
        let file = File::open(&path).map_err(|error| match problem(error) {
            DbProblem::Query { said, .. } => DbProblem::Unreachable(said),
            other => other,
        })?;
        Ok(Self {
            path,
            interrupt: Mutex::new(file.db.get_interrupt_handle()),
            file: Mutex::new(file),
            stopper: Stopper::default(),
        })
    }

    /// The open file, opened again if somebody began to write it.
    fn file(&self) -> Result<MutexGuard<'_, File>, DbProblem> {
        let mut file = locked(&self.file);
        if file.still.is_some() && file.still != still(&self.path) {
            *file = File::open(&self.path).map_err(problem)?;
            *locked(&self.interrupt) = file.db.get_interrupt_handle();
        }
        Ok(file)
    }

    fn go(&self, sql: &str, limit: usize, sink: &mut dyn RowSink) -> Result<Ran, DbProblem> {
        let file = self.file()?;
        let db = &file.db;
        let running = self.stopper.begin();
        let mut ask = || -> Result<Ran, DbProblem> {
            let mut asked = db.prepare(sql).map_err(problem)?;
            // It says that `PRAGMA journal_mode` writes, also when it only tells:
            // the authorizer let no value go by.
            let tells = || {
                let told = guard::sql(Engine::Sqlite, sql);
                told.is_ok_and(|reading| reading.opens == guard::Opens::Told)
            };
            if !(asked.readonly() || tells()) || asked.column_count() == 0 {
                return Err(DbProblem::NotReading("it isn't a reading statement".into()));
            }
            if asked.parameter_count() > 0 {
                return Err(guard::Refused {
                    why: guard::Refusal::Parameter,
                    at: None,
                }
                .into());
            }
            let columns: Vec<Column> = asked
                .columns()
                .map(|column| Column {
                    name: column.name().into(),
                    kind: values::kind(Engine::Sqlite, column.decl_type().unwrap_or_default()),
                })
                .collect();
            let width = columns.len();
            let mut out = Out::new(sink, limit, columns, true);
            let mut rows = asked.raw_query();
            while let Some(row) = rows.next().map_err(problem)? {
                let cells = (0..width).map(|at| cell(row, at)).collect::<Result<_, _>>();
                if running.is_asked() || !out.row(cells.map_err(problem)?) {
                    break;
                }
            }
            Ok(out.end())
        };
        let done = ask();
        if running.is_asked() {
            return Err(DbProblem::Cancelled);
        }
        done
    }
}

impl File {
    fn open(path: &Path) -> rusqlite::Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let still = still(path);
        let address = still.is_some().then(|| address(path)).flatten();
        let mut db = match &address {
            Some(address) => Handle::open_with_flags(address, flags | OpenFlags::SQLITE_OPEN_URI)?,
            None => Handle::open_with_flags(path, flags)?,
        };
        db.busy_timeout(Duration::from_secs(3))?;
        // What a sort needs stays in memory: no file of its own.
        db.execute_batch(
            "PRAGMA temp_store = MEMORY; PRAGMA trusted_schema = OFF; PRAGMA query_only = ON",
        )?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        db.authorizer(Some(allowed))?;
        // Whether it is a database is known when it is read.
        db.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
        Ok(Self {
            db,
            still: still.filter(|_| address.is_some()),
        })
    }
}

/// As it is written everywhere: Windows gives the long form, `\\?\C:\…`.
fn plain(path: PathBuf) -> PathBuf {
    let long = path.to_str().and_then(|path| path.strip_prefix(r"\\?\"));
    match long.filter(|rest| rest.as_bytes().get(1) == Some(&b':')) {
        Some(short) => short.into(),
        None => path,
    }
}

/// A file with a log (WAL) leaves two more beside it when it is read, and they
/// stay if who reads can't write. When there is no log nobody has it open: it
/// is read as one that doesn't change, until it does.
fn still(path: &Path) -> Option<Stamp> {
    let mut start = [0; 20];
    fs::File::open(path).ok()?.read_exact(&mut start).ok()?;
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    if start[18] != 2 || fs::symlink_metadata(&log).is_ok() {
        return None;
    }
    let file = fs::metadata(path).ok()?;
    Some((file.len(), file.modified().ok()))
}

/// The file as one that doesn't change. Not of a path that an address can't
/// say.
fn address(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    let path = if cfg!(windows) {
        if path.starts_with(r"\\") {
            return None;
        }
        format!("/{}", path.replace('\\', "/"))
    } else {
        path.into()
    };
    let mut address = String::from("file:");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.:".contains(&byte) {
            address.push(byte.into());
        } else {
            address.push_str(&format!("%{byte:02X}"));
        }
    }
    address.push_str("?immutable=1");
    Some(address)
}

impl Database for Sqlite {
    fn catalog(&self) -> Result<Catalog, DbProblem> {
        let file = self.file()?;
        let db = &file.db;
        let running = self.stopper.begin();
        let read = || -> rusqlite::Result<Vec<TableInfo>> {
            let rows = counts(db);
            let mut tables = Vec::new();
            for (name, kind) in names(db, None)? {
                let mut table = table(db, &name, kind)?;
                table.rows = rows.get(&name).copied();
                tables.push(table);
            }
            let to = tables.clone();
            aim(&mut tables, &to);
            Ok(tables)
        };
        let read = read();
        if running.is_asked() {
            return Err(DbProblem::Cancelled);
        }
        Ok(Catalog {
            engine: Engine::Sqlite,
            version: format!("SQLite {}", rusqlite::version()),
            tables: read.map_err(problem)?,
            // Nobody enters a file: there is no other user to advise.
            could_write: false,
        })
    }

    fn details(&self, id: &TableId) -> Result<TableInfo, DbProblem> {
        let file = self.file()?;
        let db = &file.db;
        let running = self.stopper.begin();
        let read = || -> rusqlite::Result<Option<TableInfo>> {
            let Some((name, kind)) = names(db, Some(&id.name))?.pop() else {
                return Ok(None);
            };
            let mut table = table(db, &name, kind)?;
            let mut to = Vec::new();
            for key in &table.foreign {
                let named = "SELECT name FROM sqlite_schema \
                             WHERE type = 'table' AND name = ?1 COLLATE NOCASE";
                let named = db.query_row(named, [&key.to.name], |row| row.get(0));
                let named: String = named.unwrap_or_else(|_| key.to.name.clone());
                to.push(self::table(db, &named, TableKind::Table)?);
            }
            aim(std::slice::from_mut(&mut table), &to);
            table.rows = counts(db).get(&name).copied();
            if kind == TableKind::Table {
                let sql = format!(
                    "SELECT count(*) FROM (SELECT 1 FROM {} LIMIT {})",
                    quoted(&name, '"'),
                    COUNTED + 1
                );
                let counted: i64 = db.query_row(&sql, [], |row| row.get(0))?;
                if counted as u64 <= COUNTED {
                    table.rows = Some(counted as u64);
                }
            }
            Ok(Some(table))
        };
        let read = read();
        if running.is_asked() {
            return Err(DbProblem::Cancelled);
        }
        read.map_err(problem)?.ok_or_else(|| no_table(id))
    }

    fn run(&self, text: &str, limit: usize, sink: &mut dyn RowSink) -> Result<Ran, DbProblem> {
        let reading = guard::sql(Engine::Sqlite, text)?;
        self.go(reading.sql, limit, sink)
    }

    fn peek(&self, table: &TableId) -> String {
        format!("SELECT * FROM {} LIMIT {PEEK};", quoted(&table.name, '"'))
    }

    fn cancel(&self) {
        self.stopper.cancel(|| locked(&self.interrupt).interrupt());
    }

    #[cfg(test)]
    fn run_unguarded(
        &self,
        text: &str,
        limit: usize,
        sink: &mut dyn RowSink,
    ) -> Result<Ran, DbProblem> {
        self.go(text, limit, sink)
    }
}

/// What a statement may do, asked by SQLite while it reads the statement.
fn allowed(asked: AuthContext<'_>) -> Authorization {
    let good = match asked.action {
        AuthAction::Select | AuthAction::Recursive | AuthAction::Read { .. } => true,
        AuthAction::Function { function_name } => {
            !function_name.eq_ignore_ascii_case("load_extension")
                && !function_name.eq_ignore_ascii_case("fts3_tokenizer")
        }
        AuthAction::Pragma {
            pragma_name,
            pragma_value,
        } => {
            // The second is what the searches of texts (FTS5) ask by themselves.
            pragma_reads(pragma_name, pragma_value)
                || pragma_name.eq_ignore_ascii_case("data_version") && pragma_value.is_none()
        }
        // A table of places (R-tree) prepares its writings when it is opened,
        // also to be read: the file and `query_only` stop them if they run.
        AuthAction::Insert { table_name }
        | AuthAction::Delete { table_name }
        | AuthAction::Update { table_name, .. } => ["_node", "_rowid", "_parent"]
            .iter()
            .any(|own| table_name.ends_with(own)),
        _ => false,
    };
    if good {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

fn problem(error: Error) -> DbProblem {
    let clean = Cleaner::default();
    let code = error.sqlite_error_code();
    match (code, error) {
        (Some(ErrorCode::OperationInterrupted), _) => DbProblem::Cancelled,
        (Some(ErrorCode::AuthorizationForStatementDenied | ErrorCode::ReadOnly), error) => {
            DbProblem::NotReading(clean.text(said(error)))
        }
        (
            Some(ErrorCode::CannotOpen | ErrorCode::NotADatabase | ErrorCode::PermissionDenied),
            error,
        ) => DbProblem::Unreachable(clean.text(said(error))),
        (Some(ErrorCode::SystemIoFailure), error) => DbProblem::Lost(clean.text(said(error))),
        (_, Error::MultipleStatement) => DbProblem::NotReading(guard::Refusal::Several.to_string()),
        (_, Error::SqlInputError { msg, offset, .. }) => DbProblem::Query {
            said: clean.text(msg),
            at: usize::try_from(offset).ok(),
        },
        (_, error) => DbProblem::Query {
            said: clean.text(said(error)),
            at: None,
        },
    }
}

/// Its message, without the statement it repeats.
fn said(error: Error) -> String {
    match error {
        Error::SqlInputError { msg, .. } | Error::SqliteFailure(_, Some(msg)) => msg,
        error => error.to_string(),
    }
}

fn cell(row: &Row<'_>, at: usize) -> rusqlite::Result<Cell> {
    Ok(match row.get_ref(at)? {
        ValueRef::Null => None,
        ValueRef::Integer(number) => Some(number.to_string()),
        ValueRef::Real(number) => Some(values::float(number)),
        ValueRef::Text(text) => Some(String::from_utf8_lossy(text).into_owned()),
        ValueRef::Blob(bytes) => Some(values::bytes(bytes)),
    })
}

/// The tables and the views, without SQLite's own nor what its virtual tables
/// keep inside.
fn names(db: &Handle, one: Option<&str>) -> rusqlite::Result<Vec<(String, TableKind)>> {
    let mut asked = db.prepare(
        "SELECT name, type FROM pragma_table_list \
         WHERE schema = 'main' AND type IN ('table', 'view', 'virtual') \
         AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
         AND (?1 IS NULL OR name = ?1) ORDER BY name",
    )?;
    let found = asked.query_map([one], |row| {
        let kind: String = row.get(1)?;
        let kind = if kind == "view" {
            TableKind::View
        } else {
            TableKind::Table
        };
        Ok((row.get(0)?, kind))
    })?;
    found.collect()
}

/// What `ANALYZE` left written, if somebody ran it.
fn counts(db: &Handle) -> HashMap<String, u64> {
    let read = || -> rusqlite::Result<HashMap<String, u64>> {
        let mut asked =
            db.prepare("SELECT tbl, max(CAST(stat AS INTEGER)) FROM sqlite_stat1 GROUP BY tbl")?;
        let found = asked.query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))?;
        found.collect()
    };
    read().unwrap_or_default()
}

fn id(name: impl Into<String>) -> TableId {
    TableId {
        schema: String::new(),
        name: name.into(),
    }
}

fn table(db: &Handle, name: &str, kind: TableKind) -> rusqlite::Result<TableInfo> {
    let mut table = TableInfo {
        id: id(name),
        kind,
        ..TableInfo::default()
    };
    let mut primary: Vec<(i64, String)> = Vec::new();
    let mut read = || -> rusqlite::Result<()> {
        let mut asked = db.prepare(
            "SELECT name, type, \"notnull\", dflt_value, pk FROM pragma_table_xinfo(?1) \
             WHERE hidden <> 1 ORDER BY cid",
        )?;
        let mut rows = asked.query([name])?;
        while let Some(row) = rows.next()? {
            let (column, written): (String, String) = (row.get(0)?, row.get(1)?);
            let (needed, place): (bool, i64) = (row.get(2)?, row.get(4)?);
            if place > 0 {
                primary.push((place, column.clone()));
            }
            table.fields.push(Field {
                name: column,
                kind: values::kind(Engine::Sqlite, &written),
                written,
                nullable: !needed && place == 0,
                default: row.get(3)?,
                comment: None,
                values: Vec::new(),
                presence: None,
            });
        }
        Ok(())
    };
    match read() {
        // A view of a table that is gone is there, with nothing to tell.
        Err(error)
            if kind == TableKind::View
                && error.sqlite_error_code() != Some(ErrorCode::OperationInterrupted) =>
        {
            return Ok(table);
        }
        read => read?,
    }
    primary.sort();
    table.primary = primary.into_iter().map(|(_, name)| name).collect();
    let mut asked = db.prepare(
        "SELECT l.name, l.\"unique\", i.name FROM pragma_index_list(?1) l, \
         pragma_index_info(l.name) i WHERE l.origin <> 'pk' ORDER BY l.seq DESC, i.seqno",
    )?;
    let mut rows = asked.query([name])?;
    while let Some(row) = rows.next()? {
        let index: String = row.get(0)?;
        // One without a name is an expression.
        let column = row
            .get::<_, Option<String>>(2)?
            .unwrap_or_else(|| "(expression)".into());
        match table.indexes.last_mut().filter(|last| last.name == index) {
            Some(last) => last.columns.push(column),
            None => table.indexes.push(Index {
                name: index,
                columns: vec![column],
                unique: row.get(1)?,
            }),
        }
    }
    let mut asked = db.prepare(
        "SELECT id, \"table\", \"from\", \"to\" FROM pragma_foreign_key_list(?1) ORDER BY id DESC, seq",
    )?;
    let mut rows = asked.query([name])?;
    let mut before = None;
    while let Some(row) = rows.next()? {
        let number: i64 = row.get(0)?;
        if before != Some(number) {
            before = Some(number);
            table.foreign.push(ForeignKey {
                // They have no name that it tells.
                name: String::new(),
                columns: Vec::new(),
                to: id(row.get::<_, String>(1)?),
                to_columns: Vec::new(),
                guessed: false,
            });
        }
        if let Some(key) = table.foreign.last_mut() {
            key.columns.push(row.get(2)?);
            key.to_columns.extend(row.get::<_, Option<String>>(3)?);
        }
    }
    Ok(table)
}

/// A key is written to a table in any capitals, and without columns when it
/// is to its primary key.
fn aim(tables: &mut [TableInfo], to: &[TableInfo]) {
    let there: HashMap<String, (&str, &[String])> = to
        .iter()
        .map(|table| {
            let name = &table.id.name;
            (name.to_lowercase(), (&**name, &*table.primary))
        })
        .collect();
    for key in tables.iter_mut().flat_map(|table| &mut table.foreign) {
        if let Some((name, primary)) = there.get(&key.to.name.to_lowercase()) {
            key.to.name = (*name).into();
            if key.to_columns.is_empty() {
                key.to_columns = primary.to_vec();
            }
        }
    }
}
