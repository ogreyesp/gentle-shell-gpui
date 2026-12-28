//! What a database holds, the same for every engine.

use serde::{Deserialize, Serialize};

use crate::table_query::{Cell, Column, Kind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Postgres,
    /// MariaDB too.
    MySql,
    Sqlite,
    Mongo,
}

/// How far the server's identity is looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tls {
    Off,
    /// Encrypted, whoever answers.
    Require,
    #[default]
    Verify,
}

/// Where a database is and who enters. Never its password: that one is in the
/// system's keychain, by [`Self::id`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Connection {
    pub id: String,
    /// What the user calls it.
    pub name: String,
    pub engine: Option<Engine>,
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    /// The database; the file's path for SQLite.
    pub database: String,
    pub tls: Tls,
    /// A file with the authorities to trust.
    pub authority: Option<String>,
    /// The hosts are asked of the DNS (`mongodb+srv://`).
    pub srv: bool,
    /// The database that knows the user (Mongo); `admin` when it is empty.
    pub auth: String,
}

/// A table by its schema (a database for MySQL, empty for SQLite and Mongo)
/// and its name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TableId {
    pub schema: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// With dots for what is inside another one (Mongo).
    pub name: String,
    /// As the database writes it.
    pub written: String,
    pub kind: Kind,
    pub nullable: bool,
    pub default: Option<String>,
    pub comment: Option<String>,
    /// The values it takes, of an enumerated one.
    pub values: Vec<String>,
    /// How many of the sampled documents have it, from 0 to 1 (Mongo).
    pub presence: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Index {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignKey {
    pub name: String,
    pub columns: Vec<String>,
    pub to: TableId,
    pub to_columns: Vec<String>,
    /// Inferred from names and values, not said by the database (Mongo).
    pub guessed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TableKind {
    #[default]
    Table,
    View,
    Collection,
}

/// A table with all that is known of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableInfo {
    pub id: TableId,
    pub kind: TableKind,
    /// Empty in a Mongo catalog until its details are asked for.
    pub fields: Vec<Field>,
    pub primary: Vec<String>,
    pub indexes: Vec<Index>,
    pub foreign: Vec<ForeignKey>,
    pub comment: Option<String>,
    /// About how many; none when the database doesn't know.
    pub rows: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Catalog {
    pub engine: Engine,
    /// The server's own words, such as `PostgreSQL 17.2`.
    pub version: String,
    /// By schema and name.
    pub tables: Vec<TableInfo>,
    /// Whether the user that entered could write if the app let it: said on
    /// screen, with the advice of a user that only reads.
    pub could_write: bool,
}

/// How a query ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ran {
    pub rows: u64,
    /// There were more: only the limit was brought.
    pub cut: bool,
}

/// Why something couldn't be done, with nothing secret in its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DbProblem {
    /// Nobody answers there.
    Unreachable(String),
    /// Wrong user or password.
    Refused(String),
    /// The server isn't who it says, or doesn't speak TLS.
    Tls(String),
    /// It would change something, or it can't be told that it wouldn't.
    NotReading(String),
    /// It is written for the engine's own console. A query to begin with.
    Console(String),
    /// A query of MongoDB that isn't JSON there: how that goes, and where.
    Json {
        so: String,
        at: Option<usize>,
    },
    /// The database's own words, and where in the text, from 0 in bytes.
    Query {
        said: String,
        at: Option<usize>,
    },
    Cancelled,
    /// The connection was lost: it has to be opened again.
    Lost(String),
    /// The keychain can't be used, or has no password for it.
    NoSecret(String),
    Other(String),
}

/// Who takes the rows of a query as they come.
pub trait RowSink {
    /// First, once.
    fn columns(&mut self, columns: &[Column]);
    /// In batches; `false` to stop.
    fn rows(&mut self, rows: Vec<Vec<Cell>>) -> bool;
}
