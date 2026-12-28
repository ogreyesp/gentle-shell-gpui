//! The connections, in `<data>/database/connections.json`: all of them but
//! the passwords, which are in the keychain (`secrets`).

use gentle_core::db::{model::Connection, places::misplaced};
use serde_json::Value;
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
};

/// Two that save at once don't lose each other's.
static SAVING: Mutex<()> = Mutex::new(());

fn file(data: &Path) -> PathBuf {
    data.join("database").join("connections.json")
}

/// A name for a new connection, that no other one has.
pub fn new_id() -> String {
    use std::hash::{BuildHasher, RandomState};
    // Its keys are of the system's chance: enough to be different.
    let part = || RandomState::new().hash_one(std::time::SystemTime::now());
    format!("{:016x}{:016x}", part(), part())
}

/// What is written, each one as it is: a newer version may have made some that
/// aren't understood here, and they are its own. An error only when it is
/// there and can't be understood at all.
fn load(data: &Path) -> io::Result<Vec<Value>> {
    match fs::read(file(data)) {
        Ok(text) => Ok(serde_json::from_slice(&text)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn is(one: &Value, id: &str) -> bool {
    one.get("id").and_then(Value::as_str) == Some(id)
}

/// What there is of the connections.
#[derive(Default)]
pub struct Read {
    /// In the order they were made.
    pub connections: Vec<Connection>,
    /// How many more there are, that aren't understood.
    pub unknown: usize,
    /// The file can't be read: it stays as it is until something is saved.
    pub broken: bool,
}

pub fn read(data: &Path) -> Read {
    let Ok(all) = load(data) else {
        return Read {
            broken: true,
            ..Read::default()
        };
    };
    let many = all.len();
    let known = all
        .into_iter()
        .filter_map(|one| serde_json::from_value(one).ok());
    let connections: Vec<Connection> = known.collect();
    Read {
        unknown: many - connections.len(),
        connections,
        broken: false,
    }
}

#[cfg(test)]
pub fn connections(data: &Path) -> Vec<Connection> {
    read(data).connections
}

/// Where to put a file that isn't understood, in the place of no other one.
pub(super) fn free(file: &Path) -> io::Result<PathBuf> {
    let first = file.with_extension("json.unreadable");
    let more = (2..).map(|at| file.with_extension(format!("json.unreadable-{at}")));
    let mut names = std::iter::once(first).chain(more);
    let to = names.find(|to| fs::symlink_metadata(to).is_err());
    to.ok_or(io::ErrorKind::AlreadyExists.into())
}

pub(super) fn aside(file: &Path) -> io::Result<PathBuf> {
    let to = free(file)?;
    fs::rename(file, &to)?;
    Ok(to)
}

/// Writes it in the place of the one with its id, or after the others.
pub fn save_connection(data: &Path, connection: &Connection) -> io::Result<()> {
    if connection.id.is_empty() || misplaced(connection).is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a connection has an id, and never a password",
        ));
    }
    let new = serde_json::to_value(connection)?;
    change(data, |all| {
        let there = all.iter_mut().find(|one| is(one, &connection.id));
        match (there, new) {
            // What a newer version said of it, and isn't known here, stays.
            (Some(Value::Object(one)), Value::Object(new)) => one.extend(new),
            (Some(one), new) => *one = new,
            (None, new) => all.push(new),
        }
    })
}

/// Its password stays in the keychain until `secrets::forget`.
pub fn remove_connection(data: &Path, id: &str) -> io::Result<()> {
    change(data, |all| all.retain(|one| !is(one, id)))
}

fn change(data: &Path, what: impl FnOnce(&mut Vec<Value>)) -> io::Result<()> {
    let _saving = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
    let path = file(data);
    let mut all = match load(data) {
        Ok(all) => all,
        // Of a newer version, maybe: it is kept apart, not written over.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            aside(&path)?;
            Vec::new()
        }
        Err(error) => return Err(error),
    };
    what(&mut all);
    write(&path, &serde_json::to_vec_pretty(&all)?)
}

/// Whole or not at all, and only for this user: it says where his databases
/// are.
fn write(path: &Path, text: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let folder = path.parent().unwrap_or(Path::new("."));
    let mut make = fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.create(folder)?;
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let half = folder.join(format!(".connections-{}-{next}.part", std::process::id()));
    let mut options = fs::File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = (|| {
        let mut file = options.open(&half)?;
        file.write_all(text)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&half, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&half);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use gentle_core::db::model::{Engine, Tls};

    struct Data(PathBuf);

    impl Data {
        fn new(name: &str) -> Self {
            let name = format!("gsg-database-store-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }
    }

    impl Drop for Data {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn one(id: &str) -> Connection {
        Connection {
            id: id.into(),
            name: "Shop".into(),
            engine: Some(Engine::Postgres),
            host: "db.example.com".into(),
            port: Some(5433),
            user: "ana".into(),
            database: "shop".into(),
            tls: Tls::Require,
            ..Connection::default()
        }
    }

    #[test]
    fn connections_are_kept_changed_and_removed() {
        let data = Data::new("kept");
        assert!(connections(&data.0).is_empty());
        for id in ["a", "b", "c"] {
            save_connection(&data.0, &one(id)).unwrap();
        }
        let changed = Connection {
            name: "Other".into(),
            ..one("b")
        };
        save_connection(&data.0, &changed).unwrap();
        assert_eq!(connections(&data.0), [one("a"), changed, one("c")]);
        remove_connection(&data.0, "b").unwrap();
        remove_connection(&data.0, "none").unwrap();
        assert_eq!(connections(&data.0), [one("a"), one("c")]);
        let left = fs::read_dir(data.0.join("database")).unwrap().count();
        assert_eq!(left, 1, "nothing half written stays");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(file(&data.0)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_password_never_gets_to_the_file() {
        let data = Data::new("password");
        let address = "postgres://ana:hunter2@host/db";
        for wrong in [
            Connection {
                host: "ana:hunter2@host".into(),
                ..one("a")
            },
            Connection {
                database: address.into(),
                ..one("a")
            },
            Connection {
                name: address.into(),
                ..one("a")
            },
            Connection {
                host: "host=db.example user=ana password=hunter2".into(),
                ..one("a")
            },
            Connection {
                user: "ana:hunter2".into(),
                ..one("a")
            },
            Connection {
                database: "shop?password=hunter2".into(),
                ..one("a")
            },
            Connection {
                authority: Some(address.into()),
                ..one("a")
            },
            Connection {
                auth: "admin&pwd=hunter2".into(),
                ..one("a")
            },
            Connection {
                host: "\\".into(),
                ..one("a")
            },
            one(""),
        ] {
            assert!(save_connection(&data.0, &wrong).is_err(), "{wrong:?}");
        }
        assert!(!file(&data.0).exists());
        let (to, secret) = super::super::secrets::parse_address(address).unwrap();
        assert!(secret.is_some());
        save_connection(&data.0, &to).unwrap();
        let text = fs::read_to_string(file(&data.0)).unwrap();
        assert!(!text.contains("hunter2") && text.contains("ana"), "{text}");
    }

    #[test]
    fn a_file_that_isnt_understood_is_kept_apart() {
        let data = Data::new("unreadable");
        fs::create_dir_all(data.0.join("database")).unwrap();
        // Cut in the middle, too.
        fs::write(file(&data.0), "[").unwrap();
        save_connection(&data.0, &one("b")).unwrap();
        fs::write(file(&data.0), "{ not this").unwrap();
        assert!(connections(&data.0).is_empty());
        save_connection(&data.0, &one("a")).unwrap();
        assert_eq!(connections(&data.0), [one("a")]);
        let kept = |name| fs::read_to_string(data.0.join("database").join(name)).unwrap();
        assert_eq!(kept("connections.json.unreadable"), "[");
        assert_eq!(kept("connections.json.unreadable-2"), "{ not this");
    }

    #[test]
    fn a_second_one_that_isnt_understood_takes_no_other_place() {
        let data = Data::new("twice");
        fs::create_dir_all(data.0.join("database")).unwrap();
        for text in ["one", "two", "three"] {
            fs::write(file(&data.0), text).unwrap();
            save_connection(&data.0, &one("a")).unwrap();
        }
        for (name, text) in [("", "one"), ("-2", "two"), ("-3", "three")] {
            let kept = data
                .0
                .join(format!("database/connections.json.unreadable{name}"));
            assert_eq!(fs::read_to_string(kept).unwrap(), text);
        }
    }

    #[test]
    fn what_a_newer_version_wrote_stays() {
        let data = Data::new("newer");
        fs::create_dir_all(data.0.join("database")).unwrap();
        fs::write(
            file(&data.0),
            r#"[{"id": "a", "engine": "sqlite", "later": {"x": [1]}},
                {"id": "b", "engine": "oracle", "sid": "ORCL"},
                {"id": "c", "engine": "postgres", "tls": "mutual"},
                {"id": "d", "engine": "mysql", "authority": "/ca.pem"}]"#,
        )
        .unwrap();
        // The others don't go with the one that isn't known.
        let ids = |data: &Path| -> Vec<String> {
            connections(data).into_iter().map(|one| one.id).collect()
        };
        assert_eq!(ids(&data.0), ["a", "d"]);
        for id in ["a", "d", "e"] {
            save_connection(&data.0, &one(id)).unwrap();
        }
        remove_connection(&data.0, "e").unwrap();
        assert_eq!(ids(&data.0), ["a", "d"]);
        assert_eq!(connections(&data.0)[0], one("a"));
        let text = fs::read_to_string(file(&data.0)).unwrap();
        let all: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(all[0]["later"]["x"][0], 1, "{text}");
        assert_eq!(all[1]["sid"], "ORCL");
        assert_eq!(all[2]["tls"], "mutual");
        // What isn't there any more doesn't come back.
        assert!(all[3]["authority"].is_null());
    }

    #[test]
    fn what_an_older_version_wrote_is_read() {
        let data = Data::new("older");
        fs::create_dir_all(data.0.join("database")).unwrap();
        fs::write(
            file(&data.0),
            r#"[{"id": "a", "engine": "sqlite", "later": 1}]"#,
        )
        .unwrap();
        let all = connections(&data.0);
        assert_eq!((all.len(), all[0].engine), (1, Some(Engine::Sqlite)));
        assert_eq!(all[0].tls, Tls::Verify);
        assert_ne!(new_id(), new_id());
    }
}
