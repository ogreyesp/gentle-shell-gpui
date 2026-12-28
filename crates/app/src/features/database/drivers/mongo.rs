//! MongoDB, which has no sessions that only read. Its wall: this file makes
//! no command but the ones that look (`find`, `aggregate`, `count`,
//! `listCollections`, `listIndexes`, and who one is), and the user's pipeline
//! goes inside of a `$unionWith`, where the server itself takes no stage that
//! writes. A `find` can't write.

use super::{
    Database, PATIENCE, PEEK, Secret, clean::Cleaner, locked, no_table, out::Out, stop::Stopper,
    tls,
};
use gentle_core::{
    db::{
        guard::{self, Ask, Asked},
        model::{
            Catalog, Connection, DbProblem, Engine, Field, ForeignKey, Index, Ran, RowSink,
            TableId, TableInfo, TableKind, Tls,
        },
        values,
    },
    table_query::{Cell, Column, Kind},
};
use mongodb::{
    bson::{Bson, Document, doc, spec::BinarySubtype},
    error::{Error, ErrorKind},
    options::{
        ClientOptions, Credential, ReadPreference, SelectionCriteria, ServerAddress, Tls as Secure,
        TlsOptions,
    },
    sync::{Client, ClientSession, Collection},
};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Mutex,
    time::Duration,
};

pub(super) struct Mongo {
    client: Client,
    name: String,
    version: String,
    /// One question at a time, as in the others.
    turn: Mutex<()>,
    /// The session of what runs now: by it the server stops it.
    session: Mutex<Option<Document>>,
    stopper: Stopper,
    clean: Cleaner,
    _bundle: Option<tls::Bundle>,
}

/// The documents that tell what a collection holds.
const SAMPLE: i64 = 300;
/// More paths than these aren't fields: they are names used as values.
const PATHS: usize = 400;
/// The text of the rows that are held until all are known.
const HELD: usize = 128 << 20;

impl Mongo {
    pub(super) fn open(to: &Connection, secret: Option<Secret>) -> Result<Self, DbProblem> {
        let clean = Cleaner::new(secret.as_ref());
        let wrong = |error: Error| match problem(&clean, &error) {
            DbProblem::Query { said, .. } | DbProblem::Lost(said) => DbProblem::Unreachable(said),
            other => other,
        };
        let host = if to.host.is_empty() {
            "localhost"
        } else {
            &to.host
        };
        let mut options = if to.srv {
            // Only the name: who enters goes apart, never in an address.
            let address = format!("mongodb+srv://{host}/");
            ClientOptions::parse(address).run().map_err(wrong)?
        } else {
            // Several of the same set, with commas.
            let hosts = host
                .split(',')
                .map(str::trim)
                .filter(|host| !host.is_empty());
            let hosts: Vec<ServerAddress> = hosts
                .map(|host| {
                    let (host, port) = match host.rsplit_once(':') {
                        Some((name, port)) if !name.contains(':') || name.ends_with(']') => {
                            (name, port.parse().ok())
                        }
                        _ => (host, None),
                    };
                    ServerAddress::Tcp {
                        host: host.trim_matches(['[', ']']).into(),
                        port: port.or(to.port),
                    }
                })
                .collect();
            let alone = hosts.len() == 1;
            let mut options = ClientOptions::default();
            options.hosts = hosts;
            // One host is asked as it is, whatever set it says that it is of:
            // the names of the others may not be known from here.
            options.direct_connection = Some(alone);
            options
        };
        options.app_name = Some("Gentle Shell".into());
        options.connect_timeout = Some(PATIENCE / 2);
        options.server_selection_timeout = Some(PATIENCE / 2 + Duration::from_secs(1));
        options.max_pool_size = Some(4);
        options.selection_criteria = Some(SelectionCriteria::ReadPreference(
            ReadPreference::PrimaryPreferred {
                options: Default::default(),
            },
        ));
        let bundle = match to.tls {
            Tls::Verify => Some(tls::Bundle::new(to.authority.as_deref())?),
            _ => None,
        };
        options.tls = Some(match to.tls {
            Tls::Off => Secure::Disabled,
            _ => {
                let mut tls = TlsOptions::default();
                tls.allow_invalid_certificates = Some(to.tls == Tls::Require);
                tls.ca_file_path = bundle.as_ref().map(|bundle| bundle.path().clone());
                Secure::Enabled(tls)
            }
        });
        if !to.user.is_empty() {
            let source = if to.auth.is_empty() {
                "admin"
            } else {
                &to.auth
            };
            let mut credential = Credential::default();
            credential.username = Some(to.user.clone());
            credential.password = secret.as_ref().map(|secret| secret.reveal().into());
            credential.source = Some(source.into());
            options.credential = Some(credential);
        }
        let client = Client::with_options(options).map_err(wrong)?;
        let ask = |name: &str, command: Document| -> Result<Document, DbProblem> {
            client
                .database(name)
                .run_command(command)
                .run()
                .map_err(wrong)
        };
        let version = ask("admin", doc! { "buildInfo": 1 })?;
        let version = version.get_str("version").unwrap_or_default().to_string();
        let name = if to.database.is_empty() {
            "test"
        } else {
            &to.database
        };
        // An old server tells its version to anybody; this, only to who enters.
        let mut asked = doc! { "listCollections": 1, "nameOnly": true };
        asked.insert("authorizedCollections", true);
        ask(name, asked)?;
        Ok(Self {
            client,
            name: name.into(),
            version,
            turn: Mutex::default(),
            session: Mutex::default(),
            stopper: Stopper::default(),
            clean,
            _bundle: bundle,
        })
    }

    /// Asks something in a session of its own, by which it is stopped.
    fn within<T>(
        &self,
        work: impl FnOnce(&mongodb::sync::Database, &mut ClientSession) -> Result<T, Error>,
    ) -> Result<T, DbProblem> {
        let _turn = locked(&self.turn);
        let wrong = |error: Error| problem(&self.clean, &error);
        let mut session = self.client.start_session().run().map_err(wrong)?;
        *locked(&self.session) = Some(session.id().clone());
        let running = self.stopper.begin();
        let done = work(&self.client.database(&self.name), &mut session);
        let asked = running.is_asked();
        drop(running);
        *locked(&self.session) = None;
        if asked {
            return Err(DbProblem::Cancelled);
        }
        done.map_err(wrong)
    }

    fn go(&self, ask: Ask, limit: usize, sink: &mut dyn RowSink) -> Result<Ran, DbProblem> {
        let wrong = |said: String| DbProblem::Query { said, at: None };
        // One more than the limit, to know whether there was.
        let most = i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1);
        #[allow(clippy::large_enum_variant)] // One at a time.
        enum Ready {
            Find(Document, Document, Document, u64, i64),
            Pipeline(Vec<Document>),
        }
        let ready = match ask.what {
            Asked::Find {
                filter,
                projection,
                sort,
                skip,
                limit,
            } => Ready::Find(
                document(filter).map_err(wrong)?,
                document(projection).map_err(wrong)?,
                document(sort).map_err(wrong)?,
                skip,
                limit.map_or(most, |own| most.min(own as i64)),
            ),
            Asked::Pipeline(stages) => {
                let inside: Result<Vec<Bson>, _> = stages.into_iter().map(Bson::try_from).collect();
                let inside = inside.map_err(|error| wrong(error.to_string()))?;
                let mut outside = Vec::new();
                if !inside.is_empty() {
                    // Nothing of the collection by itself, and all of the
                    // user's: a pipeline inside of another can't write.
                    outside.push(doc! { "$match": { "$expr": false } });
                    outside.push(doc! {
                        "$unionWith": { "coll": &ask.collection, "pipeline": inside }
                    });
                }
                outside.push(doc! { "$limit": most });
                Ready::Pipeline(outside)
            }
        };
        let (all, cut) = self.within(|db, session| {
            let from: Collection<Document> = db.collection(&ask.collection);
            let mut cursor = match ready {
                Ready::Find(filter, projection, sort, skip, limit) => from
                    .find(filter)
                    .projection(projection)
                    .sort(sort)
                    .skip(skip)
                    .limit(limit)
                    .session(&mut *session)
                    .run()?,
                Ready::Pipeline(stages) => from.aggregate(stages).session(&mut *session).run()?,
            };
            let (mut all, mut cut, mut held) = (Vec::new(), false, 0);
            while let Some(row) = cursor.next(session) {
                if all.len() == limit || held > HELD {
                    cut = true;
                    break;
                }
                let row: Vec<(String, Bson)> = row?.into_iter().collect();
                let row: Vec<(String, u8, Cell)> = row
                    .into_iter()
                    .map(|(name, value)| (name, weigh(&value), cell(value)))
                    .collect();
                let cells = row.iter().filter_map(|(_, _, cell)| cell.as_ref());
                held += cells.map(String::len).sum::<usize>();
                all.push(row);
            }
            Ok((all, cut))
        })?;
        // Each document has its own fields: the columns are known at the end.
        let mut places: HashMap<String, usize> = HashMap::new();
        let mut columns: Vec<(String, u8)> = Vec::new();
        for (name, held, _) in all.iter().flatten() {
            let at = *places.entry(name.clone()).or_insert_with(|| {
                columns.push((name.clone(), 0));
                columns.len() - 1
            });
            columns[at].1 |= held;
        }
        let width = columns.len();
        let columns = columns
            .into_iter()
            .map(|(name, held)| Column {
                name,
                kind: kind(held),
            })
            .collect();
        let mut out = Out::new(sink, limit, columns, false);
        for row in all {
            let mut cells: Vec<Cell> = vec![None; width];
            for (name, _, cell) in row {
                cells[places[&name]] = cell;
            }
            if !out.row(cells) {
                break;
            }
        }
        let ran = out.end();
        Ok(Ran {
            cut: cut || ran.cut,
            ..ran
        })
    }

    /// The names of what there is, and whether each is a view.
    fn names(
        db: &mongodb::sync::Database,
        session: &mut ClientSession,
    ) -> Result<Vec<(String, TableKind)>, Error> {
        let mut found = Vec::new();
        let mut all = db.list_collections().session(&mut *session).run()?;
        while let Some(one) = all.next(session) {
            let one = one?;
            if one.name.starts_with("system.") {
                continue;
            }
            let view = matches!(one.collection_type, mongodb::results::CollectionType::View);
            found.push((
                one.name,
                if view {
                    TableKind::View
                } else {
                    TableKind::Collection
                },
            ));
        }
        found.sort_by(|(one, _), (other, _)| one.cmp(other));
        Ok(found)
    }
}

fn id(name: impl Into<String>) -> TableId {
    TableId {
        schema: String::new(),
        name: name.into(),
    }
}

fn document(map: Map<String, Value>) -> Result<Document, String> {
    Document::try_from(map).map_err(|error| error.to_string())
}

impl Database for Mongo {
    fn catalog(&self) -> Result<Catalog, DbProblem> {
        let (names, could_write) = self.within(|db, session| {
            let names = Self::names(db, session)?;
            let who = doc! { "connectionStatus": 1, "showPrivileges": true };
            let who = db.run_command(who).session(session).run()?;
            Ok((names, could_write(&who, &self.name)))
        })?;
        Ok(Catalog {
            engine: Engine::Mongo,
            version: format!("MongoDB {}", self.version),
            tables: names
                .into_iter()
                .map(|(name, kind)| TableInfo {
                    id: id(name),
                    kind,
                    ..TableInfo::default()
                })
                .collect(),
            could_write,
        })
    }

    fn details(&self, table: &TableId) -> Result<TableInfo, DbProblem> {
        let found = self.within(|db, session| {
            let names = Self::names(db, session)?;
            let Some((_, kind)) = names.iter().find(|(name, _)| *name == table.name) else {
                return Ok(None);
            };
            let from: Collection<Document> = db.collection(&table.name);
            let mut info = TableInfo {
                id: id(&table.name),
                kind: *kind,
                primary: vec!["_id".into()],
                ..TableInfo::default()
            };
            let mut asked = vec![doc! { "$sample": { "size": SAMPLE } }];
            if *kind == TableKind::View {
                info.primary.clear();
                asked = vec![doc! { "$limit": SAMPLE }];
            } else {
                info.rows = Some(from.estimated_document_count().run()?);
                let mut indexes = from.list_indexes().session(&mut *session).run()?;
                while let Some(index) = indexes.next(session) {
                    let index = index?;
                    let options = index.options.unwrap_or_default();
                    let name = options.name.unwrap_or_default();
                    if name != "_id_" {
                        info.indexes.push(Index {
                            name,
                            columns: index.keys.keys().cloned().collect(),
                            unique: options.unique.unwrap_or(false),
                        });
                    }
                }
            }
            let mut sample = Vec::new();
            let mut cursor = from.aggregate(asked).session(&mut *session).run()?;
            while let Some(one) = cursor.next(session) {
                sample.push(one?);
            }
            info.fields = fields(&sample);
            for (field, to) in guesses(&info.fields, &names, &table.name) {
                let mut values = Vec::new();
                for one in &sample {
                    values_at(&Bson::Document(one.clone()), &field, &mut values);
                }
                values.truncate(20);
                let there = db
                    .collection::<Document>(&to)
                    .count_documents(doc! { "_id": { "$in": &values } })
                    .session(&mut *session)
                    .run()?;
                // The same value may come more than once.
                let different: HashSet<String> = values.iter().map(ToString::to_string).collect();
                if there > 0 && there * 2 >= different.len() as u64 {
                    info.foreign.push(ForeignKey {
                        name: String::new(),
                        columns: vec![field],
                        to: id(to),
                        to_columns: vec!["_id".into()],
                        guessed: true,
                    });
                }
            }
            Ok(Some(info))
        })?;
        found.ok_or_else(|| no_table(table))
    }

    fn run(&self, text: &str, limit: usize, sink: &mut dyn RowSink) -> Result<Ran, DbProblem> {
        self.go(guard::ask(text)?, limit, sink)
    }

    fn peek(&self, table: &TableId) -> String {
        let name = Value::from(&*table.name);
        format!("{{\n  \"collection\": {name},\n  \"filter\": {{}},\n  \"limit\": {PEEK}\n}}")
    }

    fn cancel(&self) {
        self.stopper.cancel(|| {
            let Some(session) = locked(&self.session).clone() else {
                return;
            };
            let kill = doc! { "killSessions": [session] };
            let _ = self.client.database("admin").run_command(kill).run();
        });
    }

    #[cfg(test)]
    fn run_unguarded(
        &self,
        text: &str,
        limit: usize,
        sink: &mut dyn RowSink,
    ) -> Result<Ran, DbProblem> {
        let wrong = |said: &str| DbProblem::Query {
            said: said.into(),
            at: None,
        };
        let mut whole: Map<String, Value> =
            serde_json::from_str(text).map_err(|error| wrong(&error.to_string()))?;
        let mut object = |key: &str| match whole.remove(key) {
            Some(Value::Object(value)) => value,
            _ => Map::new(),
        };
        let what = Asked::Find {
            filter: object("filter"),
            projection: object("projection"),
            sort: object("sort"),
            skip: 0,
            limit: None,
        };
        let what = match whole.remove("pipeline") {
            Some(Value::Array(stages)) => Asked::Pipeline(stages),
            _ => what,
        };
        let Some(Value::String(collection)) = whole.remove("collection") else {
            return Err(wrong("there is no collection"));
        };
        self.go(Ask { collection, what }, limit, sink)
    }
}

/// Whether one of the things that this user may do there writes.
fn could_write(who: &Document, name: &str) -> bool {
    let info = who.get_document("authInfo").ok();
    // Nobody entered: whoever comes can do everything.
    let users = info.and_then(|info| info.get_array("authenticatedUsers").ok());
    if users.is_none_or(Vec::is_empty) {
        return true;
    }
    let all = info.and_then(|info| info.get_array("authenticatedUserPrivileges").ok());
    let Some(all) = all else { return true };
    all.iter().filter_map(Bson::as_document).any(|one| {
        let here = one.get_document("resource").is_ok_and(|resource| {
            resource
                .get_str("db")
                .map_or(true, |db| db.is_empty() || db == name)
        });
        let writes = one.get_array("actions").is_ok_and(|actions| {
            let mut actions = actions.iter().filter_map(Bson::as_str);
            actions.any(|action| {
                ["insert", "update", "remove", "dropCollection", "anyAction"].contains(&action)
            })
        });
        here && writes
    })
}

// What kinds of values a column holds, as bits.
const NUMBER: u8 = 1;
const DATE: u8 = 2;
const YES: u8 = 4;
const OTHER: u8 = 8;

fn weigh(value: &Bson) -> u8 {
    match value {
        Bson::Null | Bson::Undefined => 0,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => NUMBER,
        Bson::DateTime(_) => DATE,
        Bson::Boolean(_) => YES,
        _ => OTHER,
    }
}

fn kind(held: u8) -> Kind {
    match held {
        NUMBER => Kind::Number,
        DATE => Kind::Date,
        YES => Kind::List,
        _ => Kind::Text,
    }
}

fn cell(value: Bson) -> Cell {
    Some(match value {
        Bson::Null | Bson::Undefined => return None,
        Bson::String(text) | Bson::Symbol(text) => text,
        Bson::Boolean(yes) => yes.to_string(),
        Bson::Int32(number) => number.to_string(),
        Bson::Int64(number) => number.to_string(),
        Bson::Double(number) => values::float(number),
        Bson::Decimal128(number) => number.to_string(),
        Bson::ObjectId(id) => id.to_hex(),
        Bson::DateTime(at) => at
            .try_to_rfc3339_string()
            .unwrap_or_else(|_| at.timestamp_millis().to_string()),
        Bson::Binary(binary) => match binary.to_uuid() {
            Ok(id) if binary.subtype == BinarySubtype::Uuid => id.to_string(),
            _ => values::bytes(&binary.bytes),
        },
        // Whole, as the text it can be asked with.
        other => other.into_relaxed_extjson().to_string(),
    })
}

fn type_name(value: &Bson) -> &'static str {
    match value {
        Bson::Double(_) => "double",
        Bson::String(_) => "string",
        Bson::Array(_) => "array",
        Bson::Document(_) => "object",
        Bson::Boolean(_) => "bool",
        Bson::Null => "null",
        Bson::RegularExpression(_) => "regex",
        Bson::JavaScriptCode(_) | Bson::JavaScriptCodeWithScope(_) => "javascript",
        Bson::Int32(_) => "int",
        Bson::Int64(_) => "long",
        Bson::Timestamp(_) => "timestamp",
        Bson::Binary(_) => "binData",
        Bson::ObjectId(_) => "objectId",
        Bson::DateTime(_) => "date",
        Bson::Symbol(_) => "symbol",
        Bson::Decimal128(_) => "decimal",
        Bson::Undefined => "undefined",
        Bson::MaxKey => "maxKey",
        Bson::MinKey => "minKey",
        Bson::DbPointer(_) => "dbPointer",
    }
}

/// What the documents of a sample show: each path, in how many of them it is
/// and the types it has, first the most common.
fn fields(sample: &[Document]) -> Vec<Field> {
    #[derive(Default)]
    struct Seen {
        order: usize,
        documents: usize,
        last: Option<usize>,
        held: u8,
        types: BTreeMap<&'static str, usize>,
    }
    fn look(of: usize, path: &str, value: &Bson, seen: &mut HashMap<String, Seen>, count: bool) {
        let next = seen.len();
        if next >= PATHS && !seen.contains_key(path) {
            return;
        }
        let one = seen.entry(path.into()).or_insert_with(|| Seen {
            order: next,
            ..Seen::default()
        });
        if one.last != Some(of) {
            one.last = Some(of);
            one.documents += 1;
        }
        if count {
            one.held |= weigh(value);
            *one.types.entry(type_name(value)).or_default() += 1;
        }
        let inside = |document: &Document, seen: &mut HashMap<String, Seen>| {
            for (name, value) in document {
                look(of, &format!("{path}.{name}"), value, seen, true);
            }
        };
        match value {
            Bson::Document(document) => inside(document, seen),
            // What is inside of a list is of its path, as it is asked for.
            Bson::Array(all) => all.iter().take(20).for_each(|one| {
                if let Bson::Document(document) = one {
                    inside(document, seen);
                }
            }),
            _ => {}
        }
    }
    let mut seen: HashMap<String, Seen> = HashMap::new();
    for (of, document) in sample.iter().enumerate() {
        for (name, value) in document {
            look(of, name, value, &mut seen, true);
        }
    }
    let mut all: Vec<(String, Seen)> = seen.into_iter().collect();
    all.sort_by_key(|(_, one)| one.order);
    // The inside of each after it, though it was seen later.
    let order: HashMap<String, usize> = all
        .iter()
        .map(|(name, one)| (name.clone(), one.order))
        .collect();
    all.sort_by_cached_key(|(name, _)| {
        let parts = name.char_indices().filter(|(_, letter)| *letter == '.');
        let ends = parts.map(|(at, _)| at).chain([name.len()]);
        ends.map(|end| order.get(&name[..end]).copied().unwrap_or(usize::MAX))
            .collect::<Vec<_>>()
    });
    all.into_iter()
        .map(|(name, one)| {
            let mut types: Vec<_> = one
                .types
                .iter()
                .filter(|(name, _)| **name != "null")
                .collect();
            types.sort_by_key(|(_, times)| std::cmp::Reverse(**times));
            let names: Vec<&str> = types.iter().map(|(name, _)| **name).collect();
            Field {
                name,
                written: if names.is_empty() {
                    "null".into()
                } else {
                    names.join(" | ")
                },
                kind: kind(one.held),
                nullable: one.documents < sample.len() || one.types.contains_key("null"),
                default: None,
                comment: None,
                values: Vec::new(),
                presence: Some(one.documents as f32 / sample.len().max(1) as f32),
            }
        })
        .collect()
}

/// The fields that are named as another collection: `customer_id`,
/// `customerId` or `customer` is of `customers`. Their values say the rest.
fn guesses(fields: &[Field], names: &[(String, TableKind)], own: &str) -> Vec<(String, String)> {
    let plain = |text: &str| -> String {
        let letters = text.chars().filter(|letter| letter.is_alphanumeric());
        letters.collect::<String>().to_lowercase()
    };
    let there: HashMap<String, &str> = names
        .iter()
        .filter(|(_, kind)| *kind == TableKind::Collection)
        .map(|(name, _)| (plain(name), &**name))
        .collect();
    let mut found = Vec::new();
    for field in fields {
        let simple = !field.written.contains("object ") && field.written != "object";
        let last = field.name.rsplit('.').next().unwrap_or_default();
        if last == "_id" || !simple {
            continue;
        }
        let stem = ["_ids", "_id", "Ids", "Id", "ID", "_ref", "Ref"]
            .iter()
            .find_map(|end| last.strip_suffix(end))
            .unwrap_or(last);
        let named = stem != last;
        // Without an ending it has to hold what identifies a document.
        if !named && !["objectId", "array"].contains(&&*field.written) {
            continue;
        }
        let stem = plain(stem);
        if stem.is_empty() {
            continue;
        }
        let mut ways = vec![stem.clone(), format!("{stem}s"), format!("{stem}es")];
        if let Some(short) = stem.strip_suffix('y') {
            ways.push(format!("{short}ies"));
        }
        if ["parent", "boss", "manager"].contains(&&*stem) {
            ways.push(plain(own));
        }
        if let Some(to) = ways.iter().find_map(|way| there.get(way)) {
            found.push((field.name.clone(), (*to).into()));
        }
    }
    found
}

/// The values of a path, through its lists.
fn values_at(value: &Bson, path: &str, found: &mut Vec<Bson>) {
    match value {
        Bson::Array(all) => all.iter().for_each(|one| values_at(one, path, found)),
        Bson::Document(document) if !path.is_empty() => {
            let (name, rest) = path.split_once('.').unwrap_or((path, ""));
            if let Some(value) = document.get(name) {
                values_at(value, rest, found);
            }
        }
        Bson::Null | Bson::Document(_) => {}
        value if path.is_empty() => found.push(value.clone()),
        _ => {}
    }
}

fn problem(clean: &Cleaner, error: &Error) -> DbProblem {
    if let Some(why) = tls::why(error) {
        return DbProblem::Tls(clean.text(why));
    }
    match &*error.kind {
        ErrorKind::Authentication { message, .. } => DbProblem::Refused(clean.text(message)),
        ErrorKind::Command(said) => {
            let words = clean.text(&said.message);
            match said.code {
                13 | 18 => DbProblem::Refused(words),
                91 | 11600 => DbProblem::Lost(words),
                11601 => DbProblem::Cancelled,
                _ => DbProblem::Query {
                    said: words,
                    at: None,
                },
            }
        }
        ErrorKind::ServerSelection { message, .. } => {
            // With all that it knows of each server: the reason is inside.
            let why = message.split("Error: ").nth(1).unwrap_or(message);
            let why = why.split(", labels: ").next().unwrap_or(why);
            let why = why.strip_prefix("Kind: ").unwrap_or(why);
            let why = why.trim_end_matches([' ', '}', ']', ',']);
            let words = clean.text(why);
            let small = words.to_lowercase();
            if small.contains("certificate") || small.contains("tls") {
                DbProblem::Tls(words)
            } else if small.contains("authentication") {
                DbProblem::Refused(words)
            } else {
                DbProblem::Lost(words)
            }
        }
        ErrorKind::InvalidTlsConfig { message, .. } => DbProblem::Tls(clean.text(message)),
        ErrorKind::DnsResolve { message, .. } => DbProblem::Lost(clean.text(message)),
        ErrorKind::Io(io) => DbProblem::Lost(clean.text(io)),
        ErrorKind::ConnectionPoolCleared { message, .. } => DbProblem::Lost(clean.text(message)),
        _ => DbProblem::Other(clean.text(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_shows_its_fields_with_what_is_inside_of_them() {
        let sample = [
            doc! { "_id": 1, "name": "a", "at": { "city": "x" }, "lines": [{ "sku": "a", "n": 1 }] },
            doc! { "_id": 2, "name": null, "n": 1.5, "lines": [{ "sku": "b" }, { "n": 2_i64 }] },
            doc! { "_id": 3, "n": 7, "at": { "city": "y", "zip": 8 } },
            doc! { "_id": 4, "n": 7, "name": 5 },
        ];
        let found = fields(&sample);
        let seen: Vec<_> = found
            .iter()
            .map(|field| (&*field.name, &*field.written, field.presence.unwrap()))
            .collect();
        assert_eq!(
            seen,
            [
                ("_id", "int", 1.0),
                ("name", "int | string", 0.75),
                ("at", "object", 0.5),
                ("at.city", "string", 0.5),
                ("at.zip", "int", 0.25),
                ("lines", "array", 0.5),
                ("lines.sku", "string", 0.5),
                ("lines.n", "int | long", 0.5),
                ("n", "int | double", 0.75),
            ]
        );
        assert!(!found[0].nullable && found[1].nullable);
        assert_eq!(found[8].kind, Kind::Number);
        assert_eq!(found[1].kind, Kind::Text);
        assert!(fields(&[]).is_empty());
    }

    #[test]
    fn a_name_guesses_its_collection() {
        let names: Vec<_> = ["customers", "category", "orders", "companies"]
            .map(|name| (name.to_string(), TableKind::Collection))
            .into();
        let sample = [doc! {
            "_id": 1, "customer_id": 1, "categoryId": 2, "name": "x", "company": mongodb::bson::oid::ObjectId::new(),
            "lines": [{ "order_ids": [1, 2] }], "customers": "text", "parent_id": 1, "nothing_id": 1,
        }];
        let found = guesses(&fields(&sample), &names, "orders");
        let found: Vec<_> = found.iter().map(|(a, b)| (&**a, &**b)).collect();
        assert_eq!(
            found,
            [
                ("customer_id", "customers"),
                ("categoryId", "category"),
                ("company", "companies"),
                ("lines.order_ids", "orders"),
                ("parent_id", "orders"),
            ]
        );
        let mut values = Vec::new();
        values_at(
            &Bson::Document(sample[0].clone()),
            "lines.order_ids",
            &mut values,
        );
        assert_eq!(values, [Bson::Int32(1), Bson::Int32(2)]);
    }

    #[test]
    fn who_can_only_read_is_known() {
        let who = |action: &str, db: &str| {
            doc! { "authInfo": {
                "authenticatedUsers": [{ "user": "a" }],
                "authenticatedUserPrivileges": [
                    { "resource": { "db": db, "collection": "" }, "actions": ["find", action] },
                ],
            } }
        };
        assert!(!could_write(&who("listIndexes", "shop"), "shop"));
        assert!(could_write(&who("insert", "shop"), "shop"));
        assert!(could_write(&who("insert", ""), "shop"));
        assert!(!could_write(&who("insert", "other"), "shop"));
        assert!(could_write(
            &doc! { "authInfo": { "authenticatedUsers": [] } },
            "shop"
        ));
    }
}
