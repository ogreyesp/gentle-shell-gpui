//! The drivers against real servers, made up for it: `trial/servers.sh` starts
//! them and says the variables that these tests read. Without them they are
//! ignored: `eval "$(…/servers.sh env)"` and then
//! `cargo test -p gentle-shell-gpui trial -- --ignored --nocapture --test-threads 1`.
//! The ones of `chance` make as many texts as `GS_TRIAL_MANY` says.

use super::{
    tests::{Taken, ask, assert_clean, one},
    *,
};
use gentle_core::db::model::{TableKind, Tls};
use std::{process::Command, time::Instant};

mod chance;
mod mongo;
mod mysql;
mod postgres;
mod sqlite;
mod walls;

fn variable(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} isn't said: see trial/servers.sh"))
}

/// The made-up user that can do everything, or the one that only reads.
fn password(user: &str) -> Secret {
    let whose = if user == "reader" { "READER" } else { "ADMIN" };
    Secret::new(variable(&format!("GS_TRIAL_{whose}")))
}

/// The server that this variable says.
fn to(engine: Engine, name: &str, user: &str) -> Connection {
    let at = variable(name);
    let (host, port) = at.rsplit_once(':').unwrap();
    Connection {
        id: "trial".into(),
        engine: Some(engine),
        host: host.into(),
        port: Some(port.parse().unwrap()),
        user: user.into(),
        database: "trial".into(),
        tls: Tls::Off,
        ..Connection::default()
    }
}

fn open(engine: Engine, name: &str, user: &str) -> Arc<dyn Database> {
    let start = Instant::now();
    let to = to(engine, name, user);
    let db = connect(&to, Some(&password(user))).unwrap();
    println!("{name}: connected as {user} in {:?}", start.elapsed());
    db
}

fn id(schema: &str, name: &str) -> TableId {
    TableId {
        schema: schema.into(),
        name: name.into(),
    }
}

fn find<'a>(all: &'a Catalog, schema: &str, name: &str) -> &'a TableInfo {
    let id = id(schema, name);
    let found = all.tables.iter().find(|table| table.id == id);
    found.unwrap_or_else(|| panic!("{schema}.{name} isn't told"))
}

/// All that the app asks by itself of who opens a connection, looks at each
/// table and closes it. The tables of `many…` are all alike.
fn looks_at_all(to: &Connection, secret: &Secret) {
    let db = connect(to, Some(secret)).unwrap();
    for table in db.catalog().unwrap().tables {
        if !table.id.schema.starts_with("many") {
            db.details(&table.id).unwrap();
            ask(&*db, &db.peek(&table.id)).unwrap();
        }
    }
}

/// What the container of this variable writes: `docker <first> <it> <then>`.
fn docker(first: &str, name: &str, then: &[&str]) -> String {
    let it = name.to_lowercase().replace('_', "-");
    let told = Command::new("docker")
        .args([first, &it])
        .args(then)
        .output();
    let told = told.unwrap();
    assert!(told.status.success(), "{told:?}");
    let all = [told.stdout, told.stderr].concat();
    String::from_utf8_lossy(&all).into_owned()
}

fn short(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = text.chars().take(90).collect();
    if cut.len() < text.len() {
        cut + "…"
    } else {
        cut
    }
}

fn how(ended: &Result<Ran, DbProblem>) -> String {
    match ended {
        Ok(ran) => format!("runs ({} rows)", ran.rows),
        Err(DbProblem::NotReading(said)) => format!("refused: {}", short(said)),
        Err(DbProblem::Query { said, .. }) => format!("error: {}", short(said)),
        Err(other) => short(&format!("{other:?}")),
    }
}

/// Tries each way of writing through the guard and without it, and looks at
/// the server after each: `state` is all that there is to change.
fn nothing_writes(db: &dyn Database, ways: &[&str], state: &mut dyn FnMut() -> String) {
    let before = state();
    println!("| way | the guard | the connection alone |\n| --- | --- | --- |");
    for way in ways {
        let guarded = db.run(way, 10, &mut Taken::default());
        let alone = db.run_unguarded(way, 10, &mut Taken::default());
        println!("| `{}` | {} | {} |", short(way), how(&guarded), how(&alone));
        assert!(
            matches!(guarded, Err(DbProblem::NotReading(_))),
            "{way}: {guarded:?}"
        );
        assert_eq!(state(), before, "{way}: something changed");
    }
    println!("{} ways", ways.len());
    assert!(ways.len() >= 40);
}

/// Stops something endless, and gives how long it took.
fn stopped(db: &Arc<dyn Database>, endless: &str) -> Duration {
    let stopping = db.clone();
    let stop = thread::spawn(move || {
        thread::sleep(Duration::from_millis(400));
        let start = Instant::now();
        stopping.cancel();
        start.elapsed()
    });
    let ended = ask(&**db, endless).map(|(_, ran)| ran);
    assert!(
        matches!(ended, Err(DbProblem::Cancelled)),
        "{endless}: {ended:?}"
    );
    let took = stop.join().unwrap();
    println!("stopped in {took:?}: {}", short(endless));
    took
}

/// What anybody can type wrong, or can be wrong there, without the password.
fn what_fails_is_clean(engine: Engine, name: &str) {
    let secret = password("admin");
    let clean = |problem: DbProblem| {
        let said = format!("{problem:?}");
        println!("{said}");
        assert_clean(&said);
        for way in [secret.reveal(), "adm@n", "adm%40n", "wrong-pass"] {
            assert!(!said.contains(way), "{said}");
        }
        problem
    };
    let good = to(engine, name, "admin");
    let wrong = Secret::new("wrong-pass");
    let refused = clean(connect(&good, Some(&wrong)).err().unwrap());
    assert!(matches!(refused, DbProblem::Refused(_)), "{refused:?}");
    let nobody = Connection {
        user: "nobody".into(),
        ..good.clone()
    };
    clean(connect(&nobody, Some(&secret)).err().unwrap());
    let tls = Connection {
        tls: Tls::Verify,
        ..good.clone()
    };
    let refused = clean(connect(&tls, Some(&secret)).err().unwrap());
    assert!(matches!(refused, DbProblem::Tls(_)), "{refused:?}");
    if let Some(problem) = connect(&good, None).err() {
        clean(problem);
    }
}

#[test]
#[ignore = "needs GS_TRIAL_MYSQL_TLS and GS_TRIAL_MONGO_TLS"]
fn the_others_are_who_they_say() {
    let own = Some(variable("GS_TRIAL_AUTHORITY"));
    for (engine, name, user) in [
        (Engine::MySql, "GS_TRIAL_MYSQL_TLS", "admin"),
        (Engine::Mongo, "GS_TRIAL_MONGO_TLS", ""),
    ] {
        let secret = password("admin");
        let try_it = |host: &str, tls, authority: &Option<String>| {
            let to = Connection {
                host: host.into(),
                tls,
                authority: authority.clone(),
                ..to(engine, name, user)
            };
            let opened = connect(&to, Some(&secret));
            if let Err(problem) = &opened {
                println!("{engine:?}, {host}, {tls:?}: {problem:?}");
            }
            opened
        };
        let db = try_it("localhost", Tls::Verify, &own).unwrap();
        db.catalog().unwrap();
        if engine == Engine::MySql {
            // By another connection, that looks at the certificate too.
            stopped(&db, "SELECT sleep(60)");
        }
        try_it("127.0.0.1", Tls::Require, &None).unwrap();
        for (host, authority) in [("127.0.0.1", &own), ("localhost", &None)] {
            let problem = try_it(host, Tls::Verify, authority).err();
            assert!(matches!(problem, Some(DbProblem::Tls(_))), "{problem:?}");
        }
        assert!(try_it("localhost", Tls::Off, &None).is_err());
    }
}
