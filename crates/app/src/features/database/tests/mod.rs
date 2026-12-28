//! The databases drawn in a headless window and driven by clicks and keys as
//! a person would, over one that exists only here ([`Fake`]). Its connections
//! have a real thread each, so what comes from there is waited for.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use gentle_core::db::model::{
    Catalog, Connection, DbProblem, Engine, Field, ForeignKey, Index, Ran, RowSink, TableId,
    TableInfo, TableKind,
};
use gentle_core::table_query::{Column, Kind};
use gpui_kit::{
    AppContext as _, Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, px, size,
};

use super::drivers::{Database, Secret};
use super::secrets::NoAddress;
use super::view::Doors;
use super::{DatabaseEvent, DatabaseView, store};
use crate::shared::language;

mod closing;
mod connections;
mod layout;
mod query;
mod structure;
mod tree;

/// What nobody may ever see.
pub(crate) const PASSWORD: &str = "hunter2-secreta";

pub(crate) fn id(schema: &str, name: &str) -> TableId {
    TableId {
        schema: schema.into(),
        name: name.into(),
    }
}

fn field(name: &str, written: &str, kind: Kind) -> Field {
    Field {
        name: name.into(),
        written: written.into(),
        kind,
        nullable: false,
        default: None,
        comment: None,
        values: Vec::new(),
        presence: None,
    }
}

/// A shop: customers, their orders, a view, and another schema.
pub(crate) fn shop() -> Catalog {
    let customers = TableInfo {
        id: id("public", "clientes"),
        fields: vec![
            field("id", "bigint", Kind::Number),
            Field {
                nullable: true,
                comment: Some("Como lo escribe".into()),
                ..field("nombre", "text", Kind::Text)
            },
            Field {
                default: Some("'ES'".into()),
                values: vec!["ES".into(), "PT".into()],
                ..field("pais", "pais_t", Kind::List)
            },
        ],
        primary: vec!["id".into()],
        indexes: vec![Index {
            name: "clientes_nombre".into(),
            columns: vec!["nombre".into(), "pais".into()],
            unique: true,
        }],
        rows: Some(1_200),
        comment: Some("Quien compra".into()),
        ..Default::default()
    };
    let orders = TableInfo {
        id: id("public", "pedidos"),
        fields: vec![
            field("id", "bigint", Kind::Number),
            field("cliente_id", "bigint", Kind::Number),
            field("total", "numeric(10,2)", Kind::Number),
        ],
        primary: vec!["id".into()],
        foreign: vec![ForeignKey {
            name: "pedidos_cliente".into(),
            columns: vec!["cliente_id".into()],
            to: id("public", "clientes"),
            to_columns: vec!["id".into()],
            guessed: false,
        }],
        rows: Some(3_400_000),
        ..Default::default()
    };
    let view = TableInfo {
        id: id("public", "resumen"),
        kind: TableKind::View,
        fields: vec![field("mes", "date", Kind::Date)],
        ..Default::default()
    };
    let other = TableInfo {
        id: id("ventas", "Líneas"),
        fields: vec![field("pedido", "bigint", Kind::Number)],
        ..Default::default()
    };
    Catalog {
        engine: Engine::Postgres,
        version: "PostgreSQL 17.2".into(),
        tables: vec![customers, orders, view, other],
        could_write: false,
    }
}

/// A database that exists only here, its server and the system's keychain.
pub(crate) struct Fake {
    pub catalog: Mutex<Catalog>,
    /// With which password each time.
    pub connects: Mutex<Vec<(Connection, Option<String>)>>,
    /// What the server wants, when it wants one.
    pub password: Mutex<Option<String>>,
    /// Why the next connection isn't made.
    pub shut: Mutex<Option<DbProblem>>,
    pub keychain: Mutex<BTreeMap<String, String>>,
    /// The system has no keychain.
    pub no_keychain: Mutex<bool>,
    /// The texts that ran.
    pub ran: Mutex<Vec<String>>,
    pub limits: Mutex<Vec<usize>>,
    /// Why the next one gives nothing.
    pub fails: Mutex<Option<DbProblem>>,
    /// Whether what runs waits, and who wakes it.
    held: Mutex<bool>,
    /// The tables wait too.
    held_catalog: Mutex<bool>,
    reading: AtomicUsize,
    /// What it takes to hear that it has to stop.
    pub slow: Mutex<Duration>,
    /// It has more than what it gives.
    pub too_much: Mutex<bool>,
    wake: Condvar,
    stops: AtomicUsize,
    /// How many are open now, and how many run something.
    pub open: AtomicUsize,
    pub runs: AtomicUsize,
    /// The rows there are.
    pub rows: AtomicU64,
    /// Those that spoke with it.
    pub threads: Mutex<HashSet<ThreadId>>,
}

struct Opened(Arc<Fake>);

impl Fake {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            catalog: Mutex::new(shop()),
            connects: Mutex::default(),
            password: Mutex::default(),
            shut: Mutex::default(),
            keychain: Mutex::default(),
            no_keychain: Mutex::default(),
            ran: Mutex::default(),
            limits: Mutex::default(),
            fails: Mutex::default(),
            held: Mutex::default(),
            held_catalog: Mutex::default(),
            reading: AtomicUsize::new(0),
            slow: Mutex::default(),
            too_much: Mutex::default(),
            wake: Condvar::new(),
            stops: AtomicUsize::new(0),
            open: AtomicUsize::new(0),
            runs: AtomicUsize::new(0),
            rows: AtomicU64::new(3),
            threads: Mutex::default(),
        })
    }

    pub fn doors(self: &Arc<Self>) -> Doors {
        let own = || self.clone();
        let (connects, keeps, reads, forgets) = (own(), own(), own(), own());
        let none = || DbProblem::NoSecret("no secret service".into());
        Doors {
            connect: Arc::new(move |to, secret| {
                let secret = secret.map(|secret| secret.reveal().to_string());
                let mut connects_now = connects.connects.lock().unwrap();
                connects_now.push((to.clone(), secret.clone()));
                drop(connects_now);
                if let Some(problem) = connects.shut.lock().unwrap().take() {
                    return Err(problem);
                }
                let wanted = connects.password.lock().unwrap().clone();
                if wanted.is_some() && wanted != secret {
                    let said = "password authentication failed for user \"ana\"";
                    return Err(DbProblem::Refused(said.into()));
                }
                connects.open.fetch_add(1, Ordering::SeqCst);
                Ok(Arc::new(Opened(connects.clone())))
            }),
            address: Arc::new(|text| {
                let parts = || {
                    let (_, rest) = text.split_once("postgres://")?;
                    let (user, rest) = rest.split_once(':')?;
                    let (password, rest) = rest.split_once('@')?;
                    let (host, database) = rest.split_once('/')?;
                    Some((user, password, host, database))
                };
                let (user, password, host, database) = parts().ok_or(NoAddress::Other)?;
                if password.contains('?') {
                    return Err(NoAddress::Ambiguous);
                }
                let to = Connection {
                    engine: Some(Engine::Postgres),
                    host: host.into(),
                    port: Some(6_543),
                    user: user.into(),
                    database: database.into(),
                    ..Default::default()
                };
                Ok((to, Some(Secret::new(password))))
            }),
            keep: Arc::new(move |id, secret| {
                if *keeps.no_keychain.lock().unwrap() {
                    return Err(none());
                }
                let mut all = keeps.keychain.lock().unwrap();
                all.insert(id.into(), secret.reveal().into());
                Ok(())
            }),
            read: Arc::new(move |id| {
                if *reads.no_keychain.lock().unwrap() {
                    return Err(none());
                }
                Ok(reads.keychain.lock().unwrap().get(id).map(Secret::new))
            }),
            forget: Arc::new(move |id| {
                forgets.keychain.lock().unwrap().remove(id);
                Ok(())
            }),
        }
    }

    /// What runs from now on waits until it is let go, or stopped.
    pub fn hold(&self) {
        *self.held.lock().unwrap() = true;
    }

    /// The tables, when they are asked for, wait until they are let go.
    pub fn hold_catalog(&self) {
        *self.held_catalog.lock().unwrap() = true;
    }

    pub fn is_reading(&self) -> bool {
        self.reading.load(Ordering::SeqCst) > 0
    }

    pub fn stops(&self) -> usize {
        self.stops.load(Ordering::SeqCst)
    }

    pub fn let_go(&self) {
        *self.held_catalog.lock().unwrap() = false;
        *self.held.lock().unwrap() = false;
        self.wake.notify_all();
    }

    pub fn ran(&self) -> Vec<String> {
        self.ran.lock().unwrap().clone()
    }

    pub fn is_open(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }

    fn heard(&self) -> Result<(), DbProblem> {
        let own = std::thread::current().id();
        self.threads.lock().unwrap().insert(own);
        self.fails.lock().unwrap().take().map_or(Ok(()), Err)
    }
}

impl Database for Opened {
    fn catalog(&self) -> Result<Catalog, DbProblem> {
        self.0.heard()?;
        let mut held = self.0.held_catalog.lock().unwrap();
        while *held {
            self.0.reading.store(1, Ordering::SeqCst);
            held = self.0.wake.wait(held).unwrap();
        }
        drop(held);
        Ok(self.0.catalog.lock().unwrap().clone())
    }

    fn details(&self, table: &TableId) -> Result<TableInfo, DbProblem> {
        self.0.heard()?;
        let catalog = self.0.catalog.lock().unwrap();
        let found = catalog.tables.iter().find(|one| one.id == *table);
        found
            .cloned()
            .ok_or_else(|| DbProblem::Other("no such table".into()))
    }

    fn run(&self, text: &str, limit: usize, sink: &mut dyn RowSink) -> Result<Ran, DbProblem> {
        let fake = &self.0;
        fake.ran.lock().unwrap().push(text.into());
        fake.limits.lock().unwrap().push(limit);
        let before = fake.stops.load(Ordering::SeqCst);
        let mut held = fake.held.lock().unwrap();
        while *held {
            fake.runs.store(1, Ordering::SeqCst);
            if fake.stops.load(Ordering::SeqCst) > before {
                fake.runs.store(0, Ordering::SeqCst);
                return Err(DbProblem::Cancelled);
            }
            held = fake.wake.wait(held).unwrap();
        }
        drop(held);
        fake.heard()?;
        let columns = [("id", Kind::Number), ("nombre", Kind::Text)];
        sink.columns(&columns.map(|(name, kind)| Column {
            name: name.into(),
            kind,
        }));
        let total = fake.rows.load(Ordering::SeqCst);
        let rows = total.min(limit as u64);
        let one = |at: u64| vec![Some(at.to_string()), Some(format!("Fila {at}"))];
        sink.rows((1..=rows).map(one).collect());
        Ok(Ran {
            rows,
            cut: total > rows || *fake.too_much.lock().unwrap(),
        })
    }

    fn peek(&self, table: &TableId) -> String {
        format!("PEEK {}.{}", table.schema, table.name)
    }

    fn cancel(&self) {
        let slow = *self.0.slow.lock().unwrap();
        std::thread::sleep(slow);
        let _held = self.0.held.lock().unwrap();
        self.0.stops.fetch_add(1, Ordering::SeqCst);
        self.0.wake.notify_all();
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The user's connections, saved: a shop of PostgreSQL.
pub(crate) fn saved() -> Connection {
    Connection {
        id: "c-1".into(),
        name: "Tienda".into(),
        engine: Some(Engine::Postgres),
        host: "db.empresa.example".into(),
        port: Some(5_432),
        user: "ana".into(),
        database: "tienda".into(),
        ..Default::default()
    }
}

/// Leave `connection` saved in the app's folder.
pub(crate) fn with_connection(data: &std::path::Path, connection: &Connection) {
    store::save_connection(data, connection).unwrap();
}

struct Screen {
    fake: Arc<Fake>,
    view: Entity<DatabaseView>,
    heard: Arc<Mutex<Vec<DatabaseEvent>>>,
    dir: Arc<crate::TestDir>,
    cx: VisualTestContext,
}

/// With one connection saved, and nothing open.
fn screen(cx: &mut TestAppContext) -> Screen {
    let dir = Arc::new(crate::TestDir::new());
    with_connection(&dir.0, &saved());
    screen_in(Fake::new(), dir, cx)
}

/// The same, and connected to it.
fn connected(cx: &mut TestAppContext) -> Screen {
    let mut s = screen(cx);
    s.click("database-connect-c-1");
    s.until("its tables", |s| s.shows("database-row-0"));
    s
}

fn screen_in(fake: Arc<Fake>, dir: Arc<crate::TestDir>, cx: &mut TestAppContext) -> Screen {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        crate::shared::themes::init(cx);
        cx.set_reduce_motion(true);
        language::use_for_test("es", cx);
    });
    let (doors, data) = (fake.doors(), dir.0.clone());
    let opening = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, move |_, cx| {
            cx.new(|cx| DatabaseView::with(doors, Some(data), cx))
        })
    });
    let (window, view) = cx.foreground_executor().block_test(opening).unwrap();
    let mut cx = VisualTestContext::from_window(window, cx);
    let heard: Arc<Mutex<Vec<DatabaseEvent>>> = Arc::default();
    let hears = heard.clone();
    cx.update(|window, cx| {
        window.activate_window();
        cx.subscribe(&view, move |_, event: &DatabaseEvent, _| {
            hears.lock().unwrap().push(event.clone())
        })
        .detach();
    });
    let mut screen = Screen {
        fake,
        view,
        heard,
        dir,
        cx,
    };
    screen.width(1300.);
    screen
}

/// Close its window: with nobody else holding it, the screen goes.
fn gone(view: Entity<DatabaseView>, cx: &mut VisualTestContext) {
    cx.update(|window, _| window.remove_window());
    let left = view.downgrade();
    drop(view);
    // What nobody holds goes as the app does the next thing.
    cx.cx.update(|_| {});
    cx.run_until_parked();
    left.assert_released();
}

/// A name that lives as long as the tests: `debug_bounds` asks for it.
fn name(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

impl Screen {
    fn settle(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            self.cx.update(|window, cx| {
                window.refresh();
                // Cleared, as a real frame: what it drew holds the screen.
                window.draw(cx).clear(cx);
            });
        }
        self.cx.run_until_parked();
    }

    /// Until `done`: a connection answers from its own thread, and the rows
    /// come from the engine's.
    fn until(&mut self, said: &str, done: impl Fn(&mut Self) -> bool) {
        let limit = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < limit, "never: {said}");
            std::thread::sleep(Duration::from_millis(5));
            self.wait(60);
        }
    }

    fn wait(&mut self, millis: u64) {
        let time = Duration::from_millis(millis);
        self.cx.executor().advance_clock(time);
        self.settle();
    }

    fn width(&mut self, width: f32) {
        self.cx.simulate_resize(size(px(width), px(900.)));
        self.settle();
    }

    fn zoom(&mut self, percent: u16) {
        let cx = &mut self.cx;
        cx.update(|_, cx| crate::shared::themes::set_interface_size(percent, cx));
        self.settle();
    }

    fn bounds(&mut self, what: &str) -> Option<Bounds<Pixels>> {
        self.settle();
        self.cx.debug_bounds(name(what))
    }

    fn at(&mut self, what: &str) -> Bounds<Pixels> {
        self.bounds(what)
            .unwrap_or_else(|| panic!("{what} isn't drawn"))
    }

    fn shows(&mut self, what: &str) -> bool {
        self.bounds(what).is_some()
    }

    fn click(&mut self, what: &str) {
        let at = self.at(what).center();
        self.cx.simulate_click(at, Modifiers::none());
        self.settle();
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.settle();
    }

    fn write(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.settle();
    }

    /// Write `text` in the field called `what`.
    fn fill(&mut self, what: &str, text: &str) {
        self.click(&format!("database-field-{what}"));
        self.keys("secondary-a");
        self.write(text);
    }

    fn tree(&mut self) -> serde_json::Value {
        self.settle();
        self.cx.simulate_accessibility_activation();
        self.settle();
        let tree = self.cx.update(|window, _| window.debug_a11y_tree_json());
        serde_json::from_str(&tree.expect("a tree")).unwrap()
    }

    /// The nodes a screen reader gets with the id `id`.
    fn nodes(&mut self, id: &str) -> Vec<serde_json::Value> {
        let tree = self.tree();
        let nodes = tree["nodes"].as_object().expect("nodes").values();
        let named = |node: &&serde_json::Value| {
            let own = node["element_id"].as_str();
            own.is_some_and(|own| own == format!("Name({id:?})"))
        };
        nodes.filter(named).cloned().collect()
    }

    /// What `id` is called, its spaces plain.
    fn says(&mut self, id: &str) -> String {
        let nodes = self.nodes(id);
        let label = nodes.iter().find_map(|node| node["aria"]["label"].as_str());
        label.unwrap_or_default().replace('\u{a0}', " ")
    }

    fn heard(&self) -> Vec<DatabaseEvent> {
        std::mem::take(&mut self.heard.lock().unwrap())
    }

    /// Everything in the files of the app's folder.
    fn files(&self) -> String {
        fn all(folder: &std::path::Path, text: &mut String) {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                match entry.path() {
                    path if path.is_dir() => all(&path, text),
                    path => text.push_str(&String::from_utf8_lossy(&std::fs::read(path).unwrap())),
                }
            }
        }
        let mut text = String::new();
        all(&self.dir.0, &mut text);
        text
    }

    /// Put this in the shown query, in the place of what it has.
    fn query(&mut self, text: &str) {
        self.click("database-editor");
        self.keys("secondary-a backspace");
        self.write(text);
        self.keys("escape");
    }

    /// A query of its own, with `text` in it.
    fn new_query(&mut self, text: &str) {
        self.click("database-query-new");
        self.query(text);
    }

    /// The first column of the rows of the result.
    fn cells(&mut self) -> Vec<String> {
        let mut cells = Vec::new();
        for at in 0..8 {
            if self.shows(&format!("table-cell-{at}-0")) {
                cells.push(self.says(&format!("table-cell-{at}-0")));
            }
        }
        cells
    }

    /// The same databases once the app was closed and opened again.
    fn again(self, cx: &mut TestAppContext) -> Screen {
        let Screen {
            fake,
            view,
            dir,
            cx: mut own,
            ..
        } = self;
        gone(view, &mut own);
        screen_in(fake, dir, cx)
    }
}
