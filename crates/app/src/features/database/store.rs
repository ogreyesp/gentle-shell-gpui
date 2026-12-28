//! The connections, in `<data>/database/connections.json`: all of them but
//! the passwords, which are in the keychain (`secrets`).

use gentle_core::db::model::Connection;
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

/// What is written; an error only when it is there and can't be understood.
fn load(data: &Path) -> io::Result<Vec<Connection>> {
    match fs::read(file(data)) {
        Ok(text) => Ok(serde_json::from_slice(&text)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// In the order they were made; none when there is no file, or none that can
/// be understood.
pub fn connections(data: &Path) -> Vec<Connection> {
    load(data).unwrap_or_default()
}

/// Writes it in the place of the one with its id, or after the others.
pub fn save_connection(data: &Path, connection: &Connection) -> io::Result<()> {
    if connection.id.is_empty() || holds_password(connection) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a connection has an id, and never a password",
        ));
    }
    change(data, |all| {
        match all.iter_mut().find(|one| one.id == connection.id) {
            Some(one) => one.clone_from(connection),
            None => all.push(connection.clone()),
        }
    })
}

/// Its password stays in the keychain until `secrets::forget`.
pub fn remove_connection(data: &Path, id: &str) -> io::Result<()> {
    change(data, |all| all.retain(|one| one.id != id))
}

/// A whole address in one of its parts would bring its password to the file.
fn holds_password(connection: &Connection) -> bool {
    connection.host.contains('@')
        || [&connection.name, &connection.user, &connection.database]
            .iter()
            .any(|part| part.contains("://"))
}

fn change(data: &Path, what: impl FnOnce(&mut Vec<Connection>)) -> io::Result<()> {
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
            fs::rename(&path, path.with_extension("json.unreadable"))?;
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
        let kept = fs::read_to_string(data.0.join("database/connections.json.unreadable"));
        assert_eq!(kept.unwrap(), "{ not this");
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
