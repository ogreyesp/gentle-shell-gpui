//! PostgreSQL. Its wall: the session only reads by default, each question
//! goes in a `BEGIN READ ONLY` that always ends in `ROLLBACK`, the server
//! takes it as one statement (it is prepared first) and it runs inside of a
//! cursor, where nothing but a query of rows can be. What gets through a
//! read-only transaction (functions that act on the server) is the guard's,
//! with what the server tells of its own; what a view or a function of the
//! user's does inside is only stopped by a user that can't write.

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
        model::{
            Catalog, Connection, DbProblem, Engine, Field, ForeignKey, Index, Ran, RowSink,
            TableId, TableInfo, TableKind, Tls,
        },
        values,
    },
    table_query::{Cell, Column, Kind},
};
use postgres::{
    CancelToken, Client, Config, Error, Row, SimpleQueryMessage,
    config::SslMode,
    error::{ErrorPosition, SqlState},
    types::{Kind as Made, Type},
};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio_postgres_rustls::MakeRustlsConnect;

pub(super) struct Postgres {
    client: Mutex<Client>,
    token: CancelToken,
    tls: MakeRustlsConnect,
    stopper: Stopper,
    clean: Cleaner,
    begin: String,
    /// The functions that it says that can act: none when it doesn't tell.
    volatile: guard::Volatile,
    /// How each question ends.
    end: &'static str,
    /// Until then a stop of what ran before may still get to the server.
    echo: Mutex<Option<Instant>>,
}

/// How the values are written, whatever the server's settings are.
const BEGIN: &str = "BEGIN READ ONLY; \
    SET LOCAL standard_conforming_strings = on; SET LOCAL bytea_output = hex; \
    SET LOCAL DateStyle = ISO; SET LOCAL IntervalStyle = postgres; \
    SET LOCAL extra_float_digits = 1";

/// The server looks whether the app is still there while it runs something: if
/// it went without saying so, nothing goes on for nobody. From PostgreSQL 14,
/// and not in every system.
const LOOKS: &str = "; SET LOCAL client_connection_check_interval = 2000";

const END: &str = "ROLLBACK";

/// The same, without the locks that a function of the database's may have left
/// for the session, which are of no transaction. Behind a pooler (PgBouncer)
/// the session is of other programs too, and this would let go of theirs:
/// there a lock left by a function stays until the pooler closes that session.
const END_ALONE: &str = "ROLLBACK; SELECT pg_advisory_unlock_all()";

/// Whether the session began with what this asked for in its first words. A
/// pooler has sessions of its own, and doesn't pass that on.
const DIRECT: &str = "SELECT source = 'client' AND setting = 'on' \
    FROM pg_catalog.pg_settings WHERE name = 'default_transaction_read_only'";

/// The functions that can act, of its own, of its extensions and the ones in
/// C that somebody made without one, and whether each can be called with one
/// argument: with a single one, or with values of its own for the others.
pub(super) const VOLATILE: &str = "SELECT lower(p.proname::text), \
        bool_or(p.pronargs > 0 AND p.pronargs - p.pronargdefaults <= 1) \
    FROM pg_catalog.pg_proc p \
    WHERE p.provolatile = 'v' AND NOT 'internal'::regtype = ANY (p.proargtypes) \
    AND (p.pronamespace = 'pg_catalog'::regnamespace \
        OR p.prolang = (SELECT l.oid FROM pg_catalog.pg_language l WHERE l.lanname = 'c') \
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_depend d \
            WHERE d.classid = 'pg_catalog.pg_proc'::regclass \
            AND d.objid = p.oid AND d.deptype = 'e')) \
    GROUP BY 1";

const CURSOR: &str = "DECLARE gentle_rows NO SCROLL CURSOR FOR ";

/// A stop that takes longer than this to get there is lost.
const LONGEST: Duration = Duration::from_secs(5);

/// The text that is brought at once, more or less.
const ENOUGH: usize = 2 << 20;

impl Postgres {
    pub(super) fn open(to: &Connection, secret: Option<Secret>) -> Result<Self, DbProblem> {
        let clean = Cleaner::new(secret.as_ref());
        let mut config = Config::new();
        // A path is the folder of a socket of this machine.
        let local = to.host.starts_with('/');
        config
            .host(if to.host.is_empty() {
                "localhost"
            } else {
                &to.host
            })
            .port(to.port.unwrap_or(5432))
            .application_name("Gentle Shell")
            .connect_timeout(PATIENCE)
            .keepalives_idle(Duration::from_secs(30))
            .keepalives_interval(Duration::from_secs(10))
            .keepalives_retries(3)
            .ssl_mode(if local || to.tls == Tls::Off {
                SslMode::Disable
            } else {
                SslMode::Require
            });
        if !to.user.is_empty() {
            config.user(&to.user);
        }
        if !to.database.is_empty() {
            config.dbname(&to.database);
        }
        if let Some(secret) = &secret {
            config.password(secret.reveal());
        }
        let tls = if to.tls == Tls::Verify && !local {
            tls::config(Tls::Verify, to.authority.as_deref())?
        } else {
            tls::config(Tls::Require, None)?
        };
        let tls = MakeRustlsConnect::new(tls);
        let mut first = config.clone();
        first.options("-c default_transaction_read_only=on -c standard_conforming_strings=on");
        let client = first.connect(tls.clone()).or_else(|error| {
            // A pooler of connections (PgBouncer) may take no settings: each
            // question is in a transaction that only reads all the same.
            let refused = error.as_db_error().is_some_and(|said| {
                said.message().contains("startup parameter")
                    || said.message().contains("options")
                        && *said.code() == SqlState::PROTOCOL_VIOLATION
            });
            if refused {
                config.connect(tls.clone())
            } else {
                Err(error)
            }
        });
        let mut client = client.map_err(|error| match problem(&clean, &error, "", 0) {
            DbProblem::Query { said, .. } => DbProblem::Unreachable(said),
            DbProblem::Lost(said) => DbProblem::Unreachable(said),
            other => other,
        })?;
        let looks = format!("{BEGIN}{LOOKS}");
        let begin = match client.batch_execute(&looks) {
            Ok(()) => looks,
            Err(_) => BEGIN.into(),
        };
        let _ = client.batch_execute("ROLLBACK");
        let mut open = Self {
            token: client.cancel_token(),
            client: Mutex::new(client),
            tls,
            stopper: Stopper::default(),
            clean,
            begin,
            volatile: guard::Volatile::new(),
            end: END,
            echo: Mutex::default(),
        };
        // Some speak as PostgreSQL and aren't it: the wall has to be there.
        let holds = open.reading(|client, _| {
            client.query_one("SELECT current_setting('transaction_read_only')", &[])
        })?;
        if holds.try_get::<_, &str>(0).ok() != Some("on") {
            return Err(DbProblem::Other(
                "the server has no transactions that only read".into(),
            ));
        }
        let told = open.reading(|client, _| client.query(VOLATILE, &[]));
        open.volatile = match told {
            Ok(rows) => rows
                .iter()
                .filter_map(|row| Some((row.try_get(0).ok()?, row.try_get(1).ok()?)))
                .collect(),
            Err(lost @ DbProblem::Lost(_)) => return Err(lost),
            // The guard has a list of its own.
            Err(_) => guard::Volatile::new(),
        };
        let direct = open.reading(|client, _| client.query_one(DIRECT, &[]));
        match direct {
            Ok(row) if row.try_get(0).unwrap_or(false) => open.end = END_ALONE,
            Err(lost @ DbProblem::Lost(_)) => return Err(lost),
            _ => {}
        }
        Ok(open)
    }

    /// Does it in a transaction that only reads and that leaves nothing.
    fn within<T>(
        &self,
        work: impl FnOnce(&mut Client, &Running<'_>) -> Result<T, DbProblem>,
    ) -> Result<T, DbProblem> {
        let mut client = locked(&self.client);
        if client.is_closed() {
            return Err(DbProblem::Lost("the connection is closed".into()));
        }
        let echo = locked(&self.echo).take();
        while let Some(left) = echo.and_then(|until| until.checked_duration_since(Instant::now()))
            && !client.is_closed()
        {
            // It falls on this, and only on this.
            let left = left.min(LONGEST).as_secs_f32();
            let _ = client.batch_execute(&format!("SELECT pg_sleep({left})"));
        }
        let running = self.stopper.begin();
        let begun = client.batch_execute(&self.begin);
        let done = begun
            .map_err(|error| self.problem(&error))
            .and_then(|()| work(&mut client, &running));
        let asked = running.is_asked();
        let echo = running.echo(done.is_err());
        let longest = Instant::now() + LONGEST;
        *locked(&self.echo) = echo.map(|until| until.min(longest));
        for _ in 0..3 {
            if client.is_closed() || client.batch_execute(self.end).is_ok() {
                break;
            }
        }
        if asked && !matches!(done, Err(DbProblem::Lost(_))) {
            return Err(DbProblem::Cancelled);
        }
        done
    }

    /// The same, for what only fails by itself.
    fn reading<T>(
        &self,
        work: impl FnOnce(&mut Client, &Running<'_>) -> Result<T, Error>,
    ) -> Result<T, DbProblem> {
        self.within(|client, running| work(client, running).map_err(|error| self.problem(&error)))
    }

    fn problem(&self, error: &Error) -> DbProblem {
        problem(&self.clean, error, "", 0)
    }

    fn go(
        &self,
        sql: &str,
        opens: Opens,
        limit: usize,
        sink: &mut dyn RowSink,
    ) -> Result<Ran, DbProblem> {
        self.within(|client, running| {
            let wrong = |error: &Error, before: usize| problem(&self.clean, error, sql, before);
            // The server takes one statement here, and says what it gives.
            let known = client.prepare(sql).map_err(|error| wrong(&error, 0))?;
            if !known.params().is_empty() {
                return Err(guard::Refused {
                    why: guard::Refusal::Parameter,
                    at: None,
                }
                .into());
            }
            if known.columns().is_empty() && opens == Opens::Told {
                return Err(DbProblem::NotReading("it gives no rows".into()));
            }
            let types: Vec<Type> = known
                .columns()
                .iter()
                .map(|column| base(column.type_()).clone())
                .collect();
            let columns = known
                .columns()
                .iter()
                .zip(&types)
                .map(|(column, held)| Column {
                    name: column.name().into(),
                    kind: kind(held),
                })
                .collect();
            drop(known);
            let mut out = Out::new(sink, limit, columns, false);
            if opens == Opens::Told {
                let all = client.simple_query(sql).map_err(|error| wrong(&error, 0))?;
                self.give(&all, &types, &mut out)?;
                return Ok(out.end());
            }
            let cursor = format!("{CURSOR}{sql}");
            client
                .execute_typed(&cursor, &[])
                .map_err(|error| wrong(&error, CURSOR.len()))?;
            let mut each = 100;
            // One more than the limit, to know whether there was.
            let mut left = limit.saturating_add(1);
            while left > 0 && !running.is_asked() {
                let many = each.min(left);
                let all = client
                    .simple_query(&format!("FETCH FORWARD {many} FROM gentle_rows"))
                    .map_err(|error| wrong(&error, 0))?;
                let (rows, text) = self.give(&all, &types, &mut out)?;
                if rows < many {
                    break;
                }
                left -= rows;
                each = (ENOUGH / (text / rows + 1)).clamp(1, 5000);
            }
            Ok(out.end())
        })
    }

    /// The rows of an answer: how many, and how long is their text. Fewer than
    /// there are when no more are wanted.
    fn give(
        &self,
        all: &[SimpleQueryMessage],
        types: &[Type],
        out: &mut Out<'_>,
    ) -> Result<(usize, usize), DbProblem> {
        let (mut rows, mut long) = (0, 0);
        for message in all {
            let SimpleQueryMessage::Row(row) = message else {
                continue;
            };
            let cells = types.iter().enumerate().map(|(at, held)| {
                let text = row.try_get(at)?;
                long += text.map_or(0, str::len);
                Ok(text.map(|text| cell(text, held)))
            });
            let cells: Result<Vec<Cell>, Error> = cells.collect();
            if !out.row(cells.map_err(|error| self.problem(&error))?) {
                return Ok((0, 0));
            }
            rows += 1;
        }
        Ok((rows, long))
    }
}

/// What a type is made of, when it is another with a rule.
fn base(held: &Type) -> &Type {
    match held.kind() {
        Made::Domain(inside) => base(inside),
        _ => held,
    }
}

fn kind(held: &Type) -> Kind {
    match held.kind() {
        Made::Enum(_) => Kind::List,
        _ => values::kind(Engine::Postgres, held.name()),
    }
}

fn cell(text: &str, held: &Type) -> String {
    match *held {
        Type::BOOL => if text == "t" { "true" } else { "false" }.into(),
        Type::BYTEA => {
            let digits = text.strip_prefix("\\x").unwrap_or(text);
            let first: Vec<u8> = digits.as_bytes()[..digits.len().min(2 * values::BYTES)]
                .chunks(2)
                .filter_map(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok())
                .collect();
            let shown = values::bytes(&first);
            match digits.len() / 2 {
                all if all > values::BYTES => format!("{shown}… ({all} bytes)"),
                _ => shown,
            }
        }
        _ => text.into(),
    }
}

/// What went wrong, `before` bytes of ours in front of the user's text.
fn problem(clean: &Cleaner, error: &Error, sql: &str, before: usize) -> DbProblem {
    let Some(said) = error.as_db_error() else {
        if let Some(why) = tls::why(error) {
            return DbProblem::Tls(clean.text(why));
        }
        let text = error.to_string();
        let reason = std::error::Error::source(error).map(ToString::to_string);
        let text = match reason {
            Some(reason) => format!("{text}: {reason}"),
            None => text,
        };
        if text.contains("TLS") {
            return DbProblem::Tls(clean.text(text));
        }
        if text.contains("authentication") || text.contains("password missing") {
            return DbProblem::Refused(clean.text(text));
        }
        let lost = error.is_closed() || text.contains("communicating") || text.contains("connecti");
        return if lost {
            DbProblem::Lost(clean.text(text))
        } else {
            DbProblem::Other(clean.text(text))
        };
    };
    let mut words = said.message().to_string();
    for more in [said.detail(), said.hint()].into_iter().flatten() {
        words.push_str(". ");
        words.push_str(more);
    }
    let words = clean.text(words);
    let code = said.code().code();
    match (&code[..2], code) {
        ("28", _) => DbProblem::Refused(words),
        ("08", _) | (_, "57P01" | "57P02" | "57P03" | "57P05") => DbProblem::Lost(words),
        (_, "25006") => DbProblem::NotReading(words),
        ("3D", _) => DbProblem::Unreachable(words),
        _ => DbProblem::Query {
            said: words,
            at: match said.position() {
                // In letters, from 1.
                Some(ErrorPosition::Original(at)) if !sql.is_empty() => {
                    (*at as usize).checked_sub(1 + before).map(|at| {
                        let place = sql.char_indices().nth(at);
                        place.map_or(sql.len(), |(at, _)| at)
                    })
                }
                _ => None,
            },
        },
    }
}

/// The tables that are asked for: all of the user's, or the one of the two
/// parameters. The parts of a divided one are seen in it.
const WHICH: &str = "c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT c.relispartition \
    AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' \
    AND ($1::text IS NULL OR n.nspname = $1 AND c.relname = $2::text)";

type One<'a> = (Option<&'a str>, Option<&'a str>);

fn tables(client: &mut Client, one: One<'_>) -> Result<(Vec<TableInfo>, bool), Error> {
    let mut ask = |sql: &str| -> Result<Vec<Row>, Error> {
        let sql = sql.replace("{WHICH}", WHICH).replace(
            "{THESE}",
            &format!(
                "(SELECT c.oid FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE {WHICH})"
            ),
        );
        client.query(&sql, &[&one.0, &one.1])
    };
    let mut all = Vec::new();
    let mut places: HashMap<u32, usize> = HashMap::new();
    let mut could_write = false;
    for row in ask(
        "SELECT c.oid, n.nspname::text, c.relname::text, c.relkind::text, \
         (CASE WHEN c.relkind = 'p' THEN (SELECT sum(p.reltuples) FROM pg_inherits i \
             JOIN pg_class p ON p.oid = i.inhrelid \
             WHERE i.inhparent = c.oid AND p.reltuples >= 0) ELSE c.reltuples END)::float8, \
         obj_description(c.oid, 'pg_class'), \
         c.relkind IN ('r', 'p') AND \
         has_table_privilege(c.oid, 'INSERT, UPDATE, DELETE, TRUNCATE') \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE {WHICH} ORDER BY 2, 3",
    )? {
        let kind = match row.try_get::<_, &str>(3)? {
            "v" | "m" => TableKind::View,
            _ => TableKind::Table,
        };
        let rows: Option<f64> = row.try_get(4)?;
        could_write |= row.try_get::<_, bool>(6)?;
        places.insert(row.try_get(0)?, all.len());
        all.push(TableInfo {
            id: TableId {
                schema: row.try_get(1)?,
                name: row.try_get(2)?,
            },
            kind,
            comment: row.try_get(5)?,
            // Less than nothing when nobody counted them; a view has its own
            // only when its rows are kept.
            rows: rows
                .filter(|rows| *rows > 0.0 || kind == TableKind::Table && *rows == 0.0)
                .map(|rows| rows as u64),
            ..TableInfo::default()
        });
    }
    for row in ask(
        "SELECT a.attrelid, a.attname::text, format_type(a.atttypid, a.atttypmod), \
         a.attnotnull, coalesce(pg_get_expr(d.adbin, d.adrelid), CASE a.attidentity \
             WHEN 'a' THEN 'generated always as identity' \
             WHEN 'd' THEN 'generated by default as identity' END), \
         col_description(a.attrelid, a.attnum), \
         CASE WHEN t.typtype = 'd' THEN format_type(t.typbasetype, t.typtypmod) END, \
         CASE WHEN t.typtype = 'e' THEN (SELECT array_agg(e.enumlabel::text ORDER BY \
             e.enumsortorder) FROM pg_enum e WHERE e.enumtypid = t.oid) END \
         FROM pg_attribute a JOIN pg_type t ON t.oid = a.atttypid \
         LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE a.attnum > 0 AND NOT a.attisdropped AND a.attrelid IN {THESE} \
         ORDER BY a.attrelid, a.attnum",
    )? {
        let Some(at) = places.get(&row.try_get(0)?) else {
            continue;
        };
        let written: String = row.try_get(2)?;
        let of: Option<String> = row.try_get(6)?;
        let values: Option<Vec<String>> = row.try_get(7)?;
        let kind = if values.is_some() {
            Kind::List
        } else {
            values::kind(Engine::Postgres, of.as_deref().unwrap_or(&written))
        };
        all[*at].fields.push(Field {
            name: row.try_get(1)?,
            written,
            kind,
            nullable: !row.try_get::<_, bool>(3)?,
            default: row.try_get(4)?,
            comment: row.try_get(5)?,
            values: values.unwrap_or_default(),
            presence: None,
        });
    }
    let names = |of: &str, keys: &str| {
        format!(
            "(SELECT array_agg(a.attname::text ORDER BY k.place) \
             FROM unnest(o.{keys}) WITH ORDINALITY AS k (number, place) \
             JOIN pg_attribute a ON a.attrelid = o.{of} AND a.attnum = k.number)"
        )
    };
    for row in ask(&format!(
        "SELECT o.conrelid, o.conname::text, {}, tn.nspname::text, tc.relname::text, {} \
         FROM pg_constraint o LEFT JOIN pg_class tc ON tc.oid = o.confrelid \
         LEFT JOIN pg_namespace tn ON tn.oid = tc.relnamespace \
         WHERE o.contype IN ('p', 'f') AND o.conrelid IN {{THESE}} ORDER BY o.conrelid, o.conname",
        names("conrelid", "conkey"),
        names("confrelid", "confkey"),
    ))? {
        let Some(at) = places.get(&row.try_get(0)?) else {
            continue;
        };
        let columns: Vec<String> = row.try_get::<_, Option<_>>(2)?.unwrap_or_default();
        match row.try_get::<_, Option<String>>(4)? {
            None => all[*at].primary = columns,
            Some(name) => all[*at].foreign.push(ForeignKey {
                name: row.try_get(1)?,
                columns,
                to: TableId {
                    schema: row.try_get(3)?,
                    name,
                },
                to_columns: row.try_get::<_, Option<_>>(5)?.unwrap_or_default(),
                guessed: false,
            }),
        }
    }
    for row in ask("SELECT i.indrelid, x.relname::text, i.indisunique, \
         ARRAY(SELECT coalesce(a.attname::text, pg_get_indexdef(i.indexrelid, k.place::int, true)) \
             FROM unnest(i.indkey::int2[]) WITH ORDINALITY AS k (number, place) \
             LEFT JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.number \
                 AND k.number <> 0 \
             ORDER BY k.place) \
         FROM pg_index i JOIN pg_class x ON x.oid = i.indexrelid \
         WHERE NOT i.indisprimary AND i.indrelid IN {THESE} ORDER BY i.indrelid, x.relname")?
    {
        if let Some(at) = places.get(&row.try_get(0)?) {
            all[*at].indexes.push(Index {
                name: row.try_get(1)?,
                unique: row.try_get(2)?,
                columns: row.try_get(3)?,
            });
        }
    }
    Ok((all, could_write))
}

impl Database for Postgres {
    fn catalog(&self) -> Result<Catalog, DbProblem> {
        self.reading(|client, _| {
            let known = client.query_one(
                "SELECT version(), (SELECT rolsuper FROM pg_roles WHERE rolname = current_user) \
                 OR has_database_privilege(current_database(), 'CREATE')",
                &[],
            )?;
            let version: String = known.try_get(0)?;
            let (tables, writes) = tables(client, (None, None))?;
            Ok(Catalog {
                engine: Engine::Postgres,
                // `PostgreSQL 17.2 on aarch64-…`, `PostgreSQL 16.1 (Debian …) on …`.
                version: version
                    .split(" on ")
                    .next()
                    .unwrap_or(&version)
                    .split(" (")
                    .next()
                    .unwrap_or(&version)
                    .into(),
                tables,
                could_write: writes || known.try_get::<_, Option<bool>>(1)?.unwrap_or(true),
            })
        })
    }

    fn details(&self, id: &TableId) -> Result<TableInfo, DbProblem> {
        let found = self.reading(|client, _| {
            let one = (Some(&*id.schema), Some(&*id.name));
            let Some(mut table) = tables(client, one)?.0.pop() else {
                return Ok(None);
            };
            if table.kind == TableKind::Table {
                // The last one: if it can't be, or takes long, what the
                // server says about it stays.
                let sql = format!(
                    "SET LOCAL statement_timeout = 3000; \
                     SELECT count(*) FROM (SELECT 1 FROM {} LIMIT {}) AS counted",
                    quoted_table(id, '"'),
                    COUNTED + 1
                );
                for message in client.simple_query(&sql).unwrap_or_default() {
                    if let SimpleQueryMessage::Row(row) = message
                        && let Some(counted) = row.get(0).and_then(|text| text.parse().ok())
                        && counted <= COUNTED
                    {
                        table.rows = Some(counted);
                    }
                }
            }
            Ok(Some(table))
        })?;
        found.ok_or_else(|| no_table(id))
    }

    fn run(&self, text: &str, limit: usize, sink: &mut dyn RowSink) -> Result<Ran, DbProblem> {
        let reading = guard::sql_there(Engine::Postgres, text, &self.volatile)?;
        self.go(reading.sql, reading.opens, limit, sink)
    }

    fn peek(&self, table: &TableId) -> String {
        format!("SELECT * FROM {} LIMIT {PEEK};", quoted_table(table, '"'))
    }

    fn cancel(&self) {
        self.stopper.cancel(|| {
            let _ = self.token.cancel_query(self.tls.clone());
        });
    }

    #[cfg(test)]
    fn run_unguarded(
        &self,
        text: &str,
        limit: usize,
        sink: &mut dyn RowSink,
    ) -> Result<Ran, DbProblem> {
        self.go(text, guard::opens(Engine::Postgres, text), limit, sink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_cut_as_everywhere() {
        let written = |bytes: &[u8]| {
            let digits: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            cell(&format!("\\x{digits}"), &Type::BYTEA)
        };
        for bytes in [&[][..], &[0, 255], &[7; 64], &[9; 65]] {
            assert_eq!(written(bytes), values::bytes(bytes));
        }
        assert_eq!(cell("t", &Type::BOOL), "true");
        assert_eq!(cell("t", &Type::TEXT), "t");
    }
}
