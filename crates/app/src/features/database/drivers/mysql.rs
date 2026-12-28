//! MySQL and MariaDB. Its wall: the session only reads, each question goes in
//! a `START TRANSACTION READ ONLY` that always ends in `ROLLBACK`, the server
//! takes it as one statement (it is prepared first) and it runs only if the
//! server says that it gives columns. What gets through a read-only
//! transaction (`INTO OUTFILE`, functions that act on the server) is the
//! guard's.

use super::{
    COUNTED, Database, PATIENCE, PEEK, Secret,
    clean::Cleaner,
    locked, no_table,
    out::Out,
    quoted_table,
    stop::{Running, Stopper},
    tls,
};
use gentle_core::{
    db::{
        guard::{self, Opens},
        lex,
        model::{
            Catalog, Connection, DbProblem, Engine, Field, ForeignKey, Index, Ran, RowSink,
            TableId, TableInfo, TableKind, Tls,
        },
        values,
    },
    table_query::{Cell, Column, Kind},
};
use mysql::{
    Column as Told, Conn, DriverError, Error, Opts, OptsBuilder, SslOpts, Value,
    consts::{ColumnFlags, ColumnType},
    prelude::Queryable,
};
use std::{
    collections::HashMap,
    error::Error as _,
    net::SocketAddr,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) struct MySql {
    conn: Mutex<Conn>,
    /// To open another one, which stops what runs in this.
    opts: Opts,
    id: u32,
    stopper: Stopper,
    clean: Cleaner,
    /// The only database that is looked at; empty when it is all of them.
    only: String,
    /// Puts the session as each question needs it, whatever the one before
    /// left: a limit of rows would cut what the catalog brings too, and a
    /// function of the database's can set anything.
    fresh: String,
    lost: AtomicBool,
    /// For the connections that stop this one.
    _bundle: Option<tls::Bundle>,
}

/// Ways of writing that would make a text of what the guard takes for a name,
/// or the other way round.
const ODD: [&str; 8] = [
    "ANSI_QUOTES",
    "NO_BACKSLASH_ESCAPES",
    "ANSI",
    "DB2",
    "MAXDB",
    "MSSQL",
    "ORACLE",
    "POSTGRESQL",
];

/// The rows that are left unread for nothing: more of them, and the server is
/// told to stop.
const REST: usize = 100;

impl MySql {
    pub(super) fn open(to: &Connection, secret: Option<Secret>) -> Result<Self, DbProblem> {
        let clean = Cleaner::new(secret.as_ref());
        let verify = to.tls == Tls::Verify;
        let bundle = match verify {
            true => Some(tls::Bundle::new(to.authority.as_deref())?),
            false => None,
        };
        let ssl = (to.tls != Tls::Off).then(|| {
            let any = SslOpts::default().with_danger_accept_invalid_certs(!verify);
            any.with_root_cert_path(bundle.as_ref().map(|bundle| bundle.path().clone()))
        });
        let text = |text: &str| (!text.is_empty()).then(|| text.to_string());
        let opts = OptsBuilder::new()
            .ip_or_hostname(text(&to.host).or_else(|| Some("localhost".into())))
            .tcp_port(to.port.unwrap_or(3306))
            .user(text(&to.user))
            .pass(secret.as_ref().map(Secret::reveal))
            .db_name(text(&to.database))
            // What the user says, not a socket that the server says.
            .prefer_socket(false)
            .tcp_connect_timeout(Some(PATIENCE))
            .tcp_keepalive_time_ms(Some(30_000))
            // With none, those of the driver's own questions are never closed.
            .stmt_cache_size(1)
            .ssl_opts(ssl);
        // The driver tries only the first address of a name, and `localhost`
        // is of IPv6 first, where a server often isn't. Told where to go out
        // from, it tries all the ones of that kind.
        let four: Opts = opts
            .clone()
            .bind_address(Some(SocketAddr::from(([0, 0, 0, 0], 0))))
            .into();
        let any: Opts = opts.into();
        let mut opts = four;
        let mut open = || -> Result<(Conn, String), Error> {
            let mut conn = match Conn::new(opts.clone()) {
                Err(Error::DriverError(DriverError::CouldNotConnect(_)) | Error::IoError(_)) => {
                    opts = any.clone();
                    Conn::new(opts.clone())?
                }
                conn => conn?,
            };
            conn.query_drop("SET NAMES utf8mb4")?;
            let mode: Option<String> = conn.query_first("SELECT @@sql_mode")?;
            let mode = mode.unwrap_or_default();
            let mode: Vec<&str> = mode.split(',').filter(|mode| !ODD.contains(mode)).collect();
            let mode = mode.join(",");
            conn.exec_drop("SET SESSION sql_mode = ?", (&mode,))?;
            conn.query_drop("SET SESSION TRANSACTION READ ONLY")?;
            // The rows of each table as they are now, and nothing written of
            // them. MariaDB doesn't have it.
            let _ = conn.query_drop("SET SESSION information_schema_stats_expiry = 0");
            Ok((conn, mode))
        };
        let (mut conn, mode) = open().map_err(|error| match problem(&clean, &error, "") {
            DbProblem::Query { said, .. } | DbProblem::Lost(said) => DbProblem::Unreachable(said),
            other => other,
        })?;
        // Its name isn't the same in all of them.
        let holds = ["@@transaction_read_only", "@@tx_read_only"]
            .iter()
            .find_map(|name| {
                let holds = conn.query_first::<u8, _>(format!("SELECT {name}"));
                Some((name.trim_start_matches('@'), holds.ok()?))
            });
        let Some((only_reads, Some(1))) = holds else {
            return Err(DbProblem::Other(
                "the server has no sessions that only read".into(),
            ));
        };
        let whole = format!(
            "SET NAMES utf8mb4, SESSION sql_select_limit = {}, SESSION {only_reads} = 1, \
             SESSION sql_mode = '{mode}'",
            u64::MAX
        );
        // One in the middle (a proxy) may take only the simple ones.
        let fresh = match conn.query_drop(&whole) {
            Ok(()) => whole,
            Err(_) => "SET SESSION sql_select_limit = DEFAULT".into(),
        };
        let id = conn.connection_id();
        Ok(Self {
            conn: Mutex::new(conn),
            opts,
            id,
            stopper: Stopper::default(),
            clean,
            only: to.database.clone(),
            fresh,
            lost: AtomicBool::new(false),
            _bundle: bundle,
        })
    }

    /// Does it in a transaction that only reads and that leaves nothing.
    fn within<T>(
        &self,
        work: impl FnOnce(&mut Conn, &Running<'_>) -> Result<T, DbProblem>,
    ) -> Result<T, DbProblem> {
        let mut conn = locked(&self.conn);
        if self.lost.load(Ordering::Relaxed) {
            return Err(DbProblem::Lost("the connection is closed".into()));
        }
        let running = self.stopper.begin();
        let begun = conn
            .query_drop(&self.fresh)
            .and_then(|()| conn.query_drop("START TRANSACTION READ ONLY"));
        let done = begun
            .map_err(|error| self.problem(&error))
            .and_then(|()| work(&mut conn, &running));
        let asked = running.is_asked();
        drop(running);
        if matches!(done, Err(DbProblem::Lost(_))) {
            self.lost.store(true, Ordering::Relaxed);
            return done;
        }
        // A stop that comes late falls on this, and only on this.
        let ended = (0..3).any(|_| conn.query_drop("ROLLBACK").is_ok());
        if !ended {
            self.lost.store(true, Ordering::Relaxed);
        }
        if asked {
            return Err(DbProblem::Cancelled);
        }
        done
    }

    /// The same, for what only fails by itself.
    fn reading<T>(&self, work: impl FnOnce(&mut Conn) -> Result<T, Error>) -> Result<T, DbProblem> {
        self.within(|conn, _| work(conn).map_err(|error| self.problem(&error)))
    }

    fn problem(&self, error: &Error) -> DbProblem {
        problem(&self.clean, error, "")
    }

    /// Tells the server, by another connection, to stop what this one runs.
    fn stop(&self) {
        if let Ok(mut other) = Conn::new(self.opts.clone()) {
            let _ = other.query_drop(format!("KILL QUERY {}", self.id));
        }
    }

    fn go(
        &self,
        sql: &str,
        opens: Opens,
        limit: usize,
        sink: &mut dyn RowSink,
    ) -> Result<Ran, DbProblem> {
        self.within(|conn, running| {
            let wrong = |error: Error| problem(&self.clean, &error, sql);
            // The server ends by itself after the rows that are wanted, and
            // one more, unless the statement says its own limit.
            let most = (limit as u64).saturating_add(1);
            conn.query_drop(format!("SET SESSION sql_select_limit = {most}"))
                .map_err(wrong)?;
            // It takes one statement here, and says what it gives.
            let known = conn.prep(lex::apart(sql)).map_err(wrong)?;
            if known.num_params() > 0 {
                return Err(guard::Refused {
                    why: guard::Refusal::Parameter,
                    at: None,
                }
                .into());
            }
            // Of some `SHOW` it doesn't know before it runs.
            if known.num_columns() == 0 && opens == Opens::Rows {
                return Err(DbProblem::NotReading("it gives no rows".into()));
            }
            let mut rows = conn.exec_iter(&known, ()).map_err(wrong)?;
            let told: Vec<Told> = rows.columns().as_ref().to_vec();
            let columns = told
                .iter()
                .map(|column| Column {
                    name: column.name_str().into_owned(),
                    kind: kind(column),
                })
                .collect();
            let mut out = Out::new(sink, limit, columns, false);
            let mut more = false;
            for row in rows.by_ref() {
                let cells = row.map_err(wrong)?.unwrap();
                let cells = told.iter().zip(cells);
                if running.is_asked()
                    || !out.row(cells.map(|(told, held)| cell(held, told)).collect())
                {
                    more = true;
                    break;
                }
            }
            // What is left has to be read to ask anything else.
            if more && rows.by_ref().take(REST).count() == REST {
                self.stop();
                rows.by_ref().for_each(drop);
            }
            drop(rows);
            let _ = conn.close(known);
            Ok(out.end())
        })
    }

    /// The tables that are asked for: all of the user's, or one.
    fn tables(&self, conn: &mut Conn, one: Option<&TableId>) -> Result<Vec<TableInfo>, Error> {
        let mut which =
            String::from("{S} NOT IN ('mysql', 'information_schema', 'performance_schema', 'sys')");
        let mut bound: Vec<String> = Vec::new();
        if let Some(one) = one {
            which = "{S} = ? AND {T} = ?".into();
            bound.extend([one.schema.clone(), one.name.clone()]);
        } else if !self.only.is_empty() {
            which = "{S} = ?".into();
            bound.push(self.only.clone());
        }
        let mut ask = |sql: &str, schema: &str, name: &str| {
            let which = which.replace("{S}", schema).replace("{T}", name);
            conn.exec::<mysql::Row, _, _>(sql.replace("{WHICH}", &which), bound.clone())
        };
        fn text(row: &mysql::Row, at: usize) -> String {
            maybe(row, at).unwrap_or_default()
        }
        fn maybe(row: &mysql::Row, at: usize) -> Option<String> {
            match row.as_ref(at)? {
                Value::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
                Value::Int(number) => Some(number.to_string()),
                Value::UInt(number) => Some(number.to_string()),
                _ => None,
            }
        }
        let mut all = Vec::new();
        let mut places: HashMap<TableId, usize> = HashMap::new();
        for row in ask(
            "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE, TABLE_ROWS, TABLE_COMMENT \
             FROM information_schema.TABLES WHERE {WHICH} AND TABLE_TYPE <> 'SEQUENCE' \
             ORDER BY TABLE_SCHEMA, TABLE_NAME",
            "TABLE_SCHEMA",
            "TABLE_NAME",
        )? {
            let view = text(&row, 2).contains("VIEW");
            let id = TableId {
                schema: text(&row, 0),
                name: text(&row, 1),
            };
            places.insert(id.clone(), all.len());
            all.push(TableInfo {
                id,
                kind: if view {
                    TableKind::View
                } else {
                    TableKind::Table
                },
                // Of a view it is the word `VIEW`, or why it can't be opened.
                comment: maybe(&row, 4).filter(|said| !said.is_empty() && !view),
                rows: maybe(&row, 3)
                    .and_then(|rows| rows.parse().ok())
                    .filter(|_| !view),
                ..TableInfo::default()
            });
        }
        let place = |row: &mysql::Row| {
            let id = TableId {
                schema: text(row, 0),
                name: text(row, 1),
            };
            places.get(&id).copied()
        };
        for row in ask(
            "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, \
             COLUMN_DEFAULT, EXTRA, COLUMN_COMMENT FROM information_schema.COLUMNS \
             WHERE {WHICH} ORDER BY TABLE_SCHEMA, TABLE_NAME, ORDINAL_POSITION",
            "TABLE_SCHEMA",
            "TABLE_NAME",
        )? {
            let Some(at) = place(&row) else { continue };
            let written = text(&row, 3);
            let nullable = text(&row, 4) == "YES";
            let extra = text(&row, 6);
            let default = maybe(&row, 5)
                // How MariaDB says that there is none.
                .filter(|default| !(nullable && default == "NULL"))
                .or_else(|| {
                    let own = extra.contains("auto_increment") || extra.contains("GENERATED");
                    own.then(|| extra.clone())
                });
            all[at].fields.push(Field {
                name: text(&row, 2),
                kind: values::kind(Engine::MySql, &written),
                values: listed(&written),
                written,
                nullable,
                default,
                comment: maybe(&row, 7).filter(|said| !said.is_empty()),
                presence: None,
            });
        }
        for row in ask(
            "SELECT TABLE_SCHEMA, TABLE_NAME, INDEX_NAME, NON_UNIQUE, COLUMN_NAME \
             FROM information_schema.STATISTICS WHERE {WHICH} \
             ORDER BY TABLE_SCHEMA, TABLE_NAME, INDEX_NAME, SEQ_IN_INDEX",
            "TABLE_SCHEMA",
            "TABLE_NAME",
        )? {
            let Some(at) = place(&row) else { continue };
            let name = text(&row, 2);
            // One without a name is an expression.
            let column = maybe(&row, 4).unwrap_or_else(|| "(expression)".into());
            let table = &mut all[at];
            if name == "PRIMARY" {
                table.primary.push(column);
                continue;
            }
            match table.indexes.last_mut().filter(|last| last.name == name) {
                Some(last) => last.columns.push(column),
                None => table.indexes.push(Index {
                    name,
                    columns: vec![column],
                    unique: text(&row, 3) == "0",
                }),
            }
        }
        for row in ask(
            "SELECT TABLE_SCHEMA, TABLE_NAME, CONSTRAINT_NAME, COLUMN_NAME, \
             REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
             FROM information_schema.KEY_COLUMN_USAGE \
             WHERE {WHICH} AND REFERENCED_TABLE_NAME IS NOT NULL \
             ORDER BY TABLE_SCHEMA, TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION",
            "TABLE_SCHEMA",
            "TABLE_NAME",
        )? {
            let Some(at) = place(&row) else { continue };
            let name = text(&row, 2);
            let foreign = &mut all[at].foreign;
            if foreign.last().is_none_or(|last| last.name != name) {
                foreign.push(ForeignKey {
                    name,
                    columns: Vec::new(),
                    to: TableId {
                        schema: text(&row, 4),
                        name: text(&row, 5),
                    },
                    to_columns: Vec::new(),
                    guessed: false,
                });
            }
            if let Some(key) = foreign.last_mut() {
                key.columns.push(text(&row, 3));
                key.to_columns.push(text(&row, 6));
            }
        }
        Ok(all)
    }
}

/// Whether what a user was given lets it write.
fn could_write(conn: &mut Conn, maria: bool) -> Result<bool, Error> {
    let mut grants: Vec<String> = conn.query("SHOW GRANTS")?;
    // What a role gives is told apart in MySQL, and among them in MariaDB,
    // where that question is an error and no role is a `NULL`.
    if !maria && grants.iter().any(|grant| !grant.contains(" ON ")) {
        let role: Option<String> = conn
            .query_first("SELECT CURRENT_ROLE()")
            .unwrap_or_default();
        if let Some(role) = role.filter(|role| role != "NONE") {
            let more = conn.query(format!("SHOW GRANTS FOR CURRENT_USER() USING {role}"));
            grants.extend(more.unwrap_or_default());
        }
    }
    Ok(grants.iter().any(|grant| writes(grant)))
}

/// Whether a `GRANT …, … ON … TO …` has more than looking.
fn writes(grant: &str) -> bool {
    const LOOKS: [&str; 9] = [
        "USAGE",
        "SELECT",
        "SHOW VIEW",
        "SHOW DATABASES",
        "PROCESS",
        "REPLICATION CLIENT",
        "BINLOG MONITOR",
        "EXECUTE",
        "SHOW CREATE ROUTINE",
    ];
    let Some((given, _)) = grant
        .strip_prefix("GRANT ")
        .and_then(|grant| grant.split_once(" ON "))
    else {
        return false;
    };
    // The columns of a privilege are between parentheses, with commas too.
    let mut deep = 0;
    let given: String = given
        .chars()
        .filter(|letter| {
            deep += i32::from(*letter == '(');
            let out = deep == 0;
            deep -= i32::from(*letter == ')');
            out
        })
        .collect();
    given.split(',').any(|one| !LOOKS.contains(&one.trim()))
}

/// The values of an `enum('a','b')` or a `set(…)`.
fn listed(written: &str) -> Vec<String> {
    let inside = ["enum(", "set("]
        .iter()
        .find_map(|with| written.strip_prefix(with)?.strip_suffix(')'));
    let Some(inside) = inside else {
        return Vec::new();
    };
    let mut all = Vec::new();
    let mut rest = inside.chars().peekable();
    while rest.any(|letter| letter == '\'') {
        let mut one = String::new();
        while let Some(letter) = rest.next() {
            if letter == '\'' && rest.next_if_eq(&'\'').is_none() {
                break;
            }
            one.push(letter);
        }
        all.push(one);
    }
    all
}

fn kind(column: &Told) -> Kind {
    use ColumnType::*;
    if column.flags().contains(ColumnFlags::ENUM_FLAG) {
        return Kind::List;
    }
    match column.column_type() {
        MYSQL_TYPE_TINY
        | MYSQL_TYPE_SHORT
        | MYSQL_TYPE_LONG
        | MYSQL_TYPE_LONGLONG
        | MYSQL_TYPE_INT24
        | MYSQL_TYPE_DECIMAL
        | MYSQL_TYPE_NEWDECIMAL
        | MYSQL_TYPE_FLOAT
        | MYSQL_TYPE_DOUBLE
        | MYSQL_TYPE_YEAR
        | MYSQL_TYPE_BIT => Kind::Number,
        MYSQL_TYPE_DATE
        | MYSQL_TYPE_NEWDATE
        | MYSQL_TYPE_DATETIME
        | MYSQL_TYPE_DATETIME2
        | MYSQL_TYPE_TIMESTAMP
        | MYSQL_TYPE_TIMESTAMP2 => Kind::Date,
        MYSQL_TYPE_ENUM => Kind::List,
        _ => Kind::Text,
    }
}

/// The set of letters that is of bytes.
const BINARY: u16 = 63;

fn cell(held: Value, told: &Told) -> Cell {
    use ColumnType::*;
    let is = told.column_type();
    // As many decimals as its type has; none when they are the ones there are.
    let fraction = |micros: u32| match told.decimals() {
        0 => String::new(),
        many @ 1..=6 => format!(".{micros:06}")[..1 + usize::from(many)].into(),
        _ if micros == 0 => String::new(),
        _ => format!(".{micros:06}"),
    };
    Some(match held {
        Value::NULL => return None,
        Value::Int(number) if !told.flags().contains(ColumnFlags::ZEROFILL_FLAG) => {
            number.to_string()
        }
        Value::Int(number) => format!("{number:0long$}", long = told.column_length() as usize),
        Value::UInt(number) => number.to_string(),
        Value::Float(number) => values::small_float(number),
        Value::Double(number) => values::float(number),
        Value::Date(year, month, day, hour, minute, second, micros) => {
            let day = format!("{year:04}-{month:02}-{day:02}");
            if matches!(is, MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE) {
                day
            } else {
                format!(
                    "{day} {hour:02}:{minute:02}:{second:02}{}",
                    fraction(micros)
                )
            }
        }
        Value::Time(less, days, hours, minutes, seconds, micros) => {
            let sign = if less { "-" } else { "" };
            let hours = days * 24 + u32::from(hours);
            format!(
                "{sign}{hours:02}:{minutes:02}:{seconds:02}{}",
                fraction(micros)
            )
        }
        Value::Bytes(bytes) if is == MYSQL_TYPE_BIT && bytes.len() <= 8 => bytes
            .iter()
            .fold(0u64, |all, byte| all << 8 | u64::from(*byte))
            .to_string(),
        Value::Bytes(bytes) => {
            let binary = told.character_set() == BINARY
                && matches!(
                    is,
                    MYSQL_TYPE_STRING
                        | MYSQL_TYPE_VAR_STRING
                        | MYSQL_TYPE_VARCHAR
                        | MYSQL_TYPE_BLOB
                        | MYSQL_TYPE_TINY_BLOB
                        | MYSQL_TYPE_MEDIUM_BLOB
                        | MYSQL_TYPE_LONG_BLOB
                        | MYSQL_TYPE_GEOMETRY
                        | MYSQL_TYPE_VECTOR
                );
            if binary || is == MYSQL_TYPE_GEOMETRY {
                values::bytes(&bytes)
            } else {
                String::from_utf8_lossy(&bytes).into_owned()
            }
        }
    })
}

fn problem(clean: &Cleaner, error: &Error, sql: &str) -> DbProblem {
    let words = clean.text(match error {
        Error::MySqlError(said) => said.message.clone(),
        Error::DriverError(said) => said.to_string(),
        Error::IoError(said) => said.to_string(),
        Error::TlsError(said) => said.to_string(),
        Error::CodecError(said) => match said.source() {
            Some(inside) => inside.to_string(),
            None => said.to_string(),
        },
        other => other.to_string(),
    });
    match error {
        Error::MySqlError(said) => match said.code {
            1045 | 1130 | 1131 | 1132 | 1133 | 1251 | 1396 | 1698 | 3118 | 4151 => {
                DbProblem::Refused(words)
            }
            1044 | 1049 => DbProblem::Unreachable(words),
            1792 => DbProblem::NotReading(words),
            1053 | 1077 | 1079 | 1152 | 1158..=1161 | 1184 | 1927 | 2006 | 2013 | 4031 => {
                DbProblem::Lost(words)
            }
            code => DbProblem::Query {
                at: place(code, &said.message, sql),
                said: words,
            },
        },
        Error::TlsError(_) | Error::DriverError(DriverError::TlsNotSupported) => {
            DbProblem::Tls(words)
        }
        Error::IoError(_) | Error::CodecError(_) => {
            let why = match error {
                Error::IoError(io) => tls::why(io),
                Error::CodecError(codec) => tls::why(codec),
                _ => None,
            };
            match why {
                Some(why) => DbProblem::Tls(clean.text(why)),
                None => DbProblem::Lost(words),
            }
        }
        Error::DriverError(
            DriverError::UnknownAuthPlugin(_)
            | DriverError::OldMysqlPasswordDisabled
            | DriverError::CleartextPluginDisabled,
        ) => DbProblem::Refused(words),
        // Only this statement, which never got to the server.
        Error::DriverError(
            DriverError::MixedParams
            | DriverError::Params(_)
            | DriverError::MismatchedStmtParams(..),
        ) => DbProblem::Query {
            said: words,
            at: None,
        },
        // The two ends don't understand each other any more.
        Error::DriverError(_) => DbProblem::Lost(words),
        _ => DbProblem::Other(words),
    }
}

/// Where it is wrong. The server says it in words: the text from there on and
/// its line, or the name that it doesn't know.
fn place(code: u16, said: &str, sql: &str) -> Option<usize> {
    if code == 1064 {
        let (near, line) = said.split_once(" near '")?.1.rsplit_once("' at line ")?;
        let line: usize = line.trim().parse().ok()?;
        let from: usize = sql
            .split_inclusive('\n')
            .take(line.checked_sub(1)?)
            .map(str::len)
            .sum();
        if near.is_empty() {
            return Some(sql.len());
        }
        return sql.get(from..)?.find(near).map(|at| from + at);
    }
    if ![1054, 1146, 1305].contains(&code) {
        return None;
    }
    let name = said.split('\'').nth(1)?.rsplit('.').next()?.to_lowercase();
    let all = lex::tokens(Engine::MySql, sql).ok()?;
    let mut found = all
        .iter()
        .filter(|token| token.name().is_some_and(|own| own == name));
    let first = found.next()?;
    found.next().is_none().then_some(first.at)
}

impl Database for MySql {
    fn catalog(&self) -> Result<Catalog, DbProblem> {
        self.reading(|conn| {
            let version: Option<String> = conn.query_first("SELECT VERSION()")?;
            let version = version.unwrap_or_default();
            let number = version.split('-').next().unwrap_or_default();
            let maria = version.to_lowercase().contains("mariadb");
            Ok(Catalog {
                engine: Engine::MySql,
                version: format!("{} {number}", if maria { "MariaDB" } else { "MySQL" }),
                tables: self.tables(conn, None)?,
                could_write: could_write(conn, maria).unwrap_or(true),
            })
        })
    }

    fn details(&self, id: &TableId) -> Result<TableInfo, DbProblem> {
        let found = self.reading(|conn| {
            let Some(mut table) = self.tables(conn, Some(id))?.pop() else {
                return Ok(None);
            };
            if table.kind == TableKind::Table {
                let counted: Result<Option<u64>, _> = conn.query_first(format!(
                    "SELECT /*+ MAX_EXECUTION_TIME(3000) */ count(*) \
                     FROM (SELECT 1 FROM {} LIMIT {}) AS counted",
                    quoted_table(id, '`'),
                    COUNTED + 1
                ));
                if let Ok(Some(counted)) = counted
                    && counted <= COUNTED
                {
                    table.rows = Some(counted);
                }
            }
            Ok(Some(table))
        })?;
        found.ok_or_else(|| no_table(id))
    }

    fn run(&self, text: &str, limit: usize, sink: &mut dyn RowSink) -> Result<Ran, DbProblem> {
        let reading = guard::sql(Engine::MySql, text)?;
        self.go(reading.sql, reading.opens, limit, sink)
    }

    fn peek(&self, table: &TableId) -> String {
        format!("SELECT * FROM {} LIMIT {PEEK};", quoted_table(table, '`'))
    }

    fn cancel(&self) {
        self.stopper.cancel(|| self.stop());
    }

    #[cfg(test)]
    fn run_unguarded(
        &self,
        text: &str,
        limit: usize,
        sink: &mut dyn RowSink,
    ) -> Result<Ran, DbProblem> {
        self.go(text, guard::opens(Engine::MySql, text), limit, sink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_says_whether_it_lets_write() {
        for reads in [
            "GRANT USAGE ON *.* TO `a`@`%`",
            "GRANT SELECT, SHOW VIEW ON `shop`.* TO `a`@`%`",
            "GRANT SELECT (`a`, `b`) ON `shop`.`t` TO `a`@`%`",
            "GRANT `role`@`%` TO `a`@`%`",
        ] {
            assert!(!writes(reads), "{reads}");
        }
        for writing in [
            "GRANT ALL PRIVILEGES ON *.* TO `a`@`%` WITH GRANT OPTION",
            "GRANT SELECT, INSERT ON `shop`.* TO `a`@`%`",
            "GRANT SELECT (`a`), UPDATE (`b`) ON `shop`.`t` TO `a`@`%`",
        ] {
            assert!(writes(writing), "{writing}");
        }
    }

    #[test]
    fn the_values_of_a_list_lose_their_quotes() {
        assert_eq!(listed("enum('a','it''s, b','')"), ["a", "it's, b", ""]);
        assert_eq!(listed("set('ñ')"), ["ñ"]);
        assert!(listed("varchar(20)").is_empty());
    }

    #[test]
    fn the_place_of_an_error_is_found_in_the_text() {
        let sql = "SELECT 1,\n 'ñ' FRM t";
        let said = "You have an error; check the manual to use near 'FRM t' at line 2";
        assert_eq!(place(1064, said, sql), sql.find("FRM"));
        let end = "check the manual to use near '' at line 1";
        assert_eq!(place(1064, end, "SELECT 1 +"), Some(10));
        let unknown = "Unknown column 'b' in 'field list'";
        assert_eq!(place(1054, unknown, "SELECT a, `b` FROM c"), Some(10));
        // Twice: it isn't known which.
        assert_eq!(place(1054, unknown, "SELECT b, b"), None);
        assert_eq!(
            place(1146, "Table 'x.t' doesn't exist", "SELECT 1 FROM x.t"),
            Some(16)
        );
    }
}
