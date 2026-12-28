//! The passwords: in the system's keychain and nowhere else, by the id of
//! their connection. Without a keychain (a Linux without its service) they are
//! asked for each time, never written in a file.
//!
//! All of it blocks, and the system may ask the user on screen: it is called
//! off the thread that draws.

use super::{drivers::Secret, store};
use gentle_core::db::{
    model::{Connection, DbProblem, Engine, Tls},
    places::misplaced,
};
use keyring::{Entry, Error};

/// Whose they are in the keychain. A test never touches the user's.
const SERVICE: &str = if cfg!(test) {
    "gentle-shell-gpui-test"
} else {
    "Gentle Shell databases"
};

fn entry(id: &str) -> Result<Entry, DbProblem> {
    if id.is_empty() {
        return Err(DbProblem::NoSecret("the connection has no id".into()));
    }
    Entry::new(SERVICE, id).map_err(problem)
}

/// What the keychain says, which never has a password in it.
fn problem(error: Error) -> DbProblem {
    DbProblem::NoSecret(match error {
        // What it read isn't said.
        Error::BadEncoding(_) | Error::BadDataFormat(..) => "it isn't a password".into(),
        error => error.to_string(),
    })
}

/// Keeps it, in the place of the one there was.
pub fn keep(id: &str, secret: &Secret) -> Result<(), DbProblem> {
    entry(id)?.set_password(secret.reveal()).map_err(problem)
}

/// None when there is none for it.
pub fn read(id: &str) -> Result<Option<Secret>, DbProblem> {
    match entry(id)?.get_password() {
        Ok(secret) => Ok(Some(Secret::new(secret))),
        Err(Error::NoEntry) => Ok(None),
        Err(error) => Err(problem(error)),
    }
}

/// Whether there was one or not.
pub fn forget(id: &str) -> Result<(), DbProblem> {
    match entry(id)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(error) => Err(problem(error)),
    }
}

/// A connection, and its password apart.
pub type Parsed = (Connection, Option<Secret>);

/// Why a text gives no connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoAddress {
    /// It is none of a database.
    Other,
    /// It can be read in more than one way: a piece of its password would be
    /// kept, and seen, as another thing.
    Ambiguous,
}

/// A pasted address as a new connection, with an id of its own, and its
/// password apart. What it says and isn't known is left out, never kept.
pub fn parse_address(text: &str) -> Result<Parsed, NoAddress> {
    let (to, secret) = take_apart(text)?;
    match misplaced(&to) {
        None => Ok((to, secret)),
        Some(_) => Err(NoAddress::Ambiguous),
    }
}

fn take_apart(text: &str) -> Result<Parsed, NoAddress> {
    let text = text.trim().trim_matches(['"', '\'']);
    let text = text.strip_prefix("jdbc:").unwrap_or(text);
    let Some((scheme, rest)) = text.split_once(':') else {
        return file(text);
    };
    let small = scheme.to_ascii_lowercase();
    // `postgresql+psycopg2`, as some programs write it.
    let base = small.split('+').next().unwrap_or_default();
    let engine = match base {
        "postgres" | "postgresql" => Engine::Postgres,
        "mysql" | "mariadb" => Engine::MySql,
        "mongodb" => Engine::Mongo,
        "sqlite" | "sqlite3" => {
            let path = rest.strip_prefix("//").unwrap_or(rest);
            let path = path.split('?').next().unwrap_or_default();
            // `///C:/…`: the first is of the address.
            let windows = path.as_bytes().get(2) == Some(&b':') && path.starts_with('/');
            return of_file(&decoded(&path[usize::from(windows)..]));
        }
        _ => return file(text),
    };
    let rest = rest.strip_prefix("//").ok_or(NoAddress::Other)?;
    let (enters, rest) = split_user(rest);
    let (place, query) = rest.split_once('?').unwrap_or((rest, ""));
    // After an `@` there may be the server, with all that is before it of the
    // password; not where a value says who enters.
    let torn = |one: &str| {
        let (key, value) = one.split_once('=').unwrap_or((one, ""));
        let who = [
            "user",
            "username",
            "password",
            "application_name",
            "appname",
        ];
        let own = who.iter().any(|who| key.eq_ignore_ascii_case(who));
        key.contains('@') || value.contains('@') && !own
    };
    if query.split('&').any(torn) {
        return Err(NoAddress::Ambiguous);
    }
    let query = query.split('#').next().unwrap_or_default();
    let (hosts, database) = place.split_once('/').unwrap_or((place, ""));
    let (mut user, mut secret) = match enters {
        Some(enters) => match enters.split_once(':') {
            Some((user, secret)) => (decoded(user), Some(decoded(secret))),
            None => (decoded(enters), None),
        },
        None => (String::new(), None),
    };
    let mut to = Connection {
        id: store::new_id(),
        engine: Some(engine),
        database: decoded(database.trim_end_matches('/')),
        srv: small == "mongodb+srv",
        ..Connection::default()
    };
    let hosts = decoded(hosts);
    (to.host, to.port) = if hosts.contains(',') {
        // Several of one set: each with its own port.
        (hosts, None)
    } else {
        split_port(&hosts).ok_or(NoAddress::Ambiguous)?
    };
    let (mut tls, mut insecure) = (None, false);
    for (key, value) in query.split('&').filter_map(|one| one.split_once('=')) {
        let value = decoded(value);
        let is = |yes: &str| value.eq_ignore_ascii_case(yes);
        match &*key.to_ascii_lowercase() {
            "user" | "username" => user = value,
            "password" => secret = Some(value),
            "host" if to.host.is_empty() => to.host = value,
            "port" if to.port.is_none() => to.port = value.parse().ok(),
            "dbname" if to.database.is_empty() => to.database = value,
            "authsource" => to.auth = value,
            "sslrootcert" | "ssl-ca" | "tlscafile" | "sslca" => to.authority = Some(value),
            "sslmode" | "ssl-mode" | "ssl" | "tls" | "usessl" => {
                tls = Some(match &*value.to_ascii_lowercase().replace('_', "-") {
                    "disable" | "disabled" | "false" | "0" => Tls::Off,
                    "allow" | "prefer" | "preferred" | "require" | "required" | "skip-verify" => {
                        Tls::Require
                    }
                    _ => Tls::Verify,
                });
            }
            "tlsinsecure" | "tlsallowinvalidcertificates" => insecure |= is("true"),
            _ => {}
        }
    }
    if engine == Engine::Mongo && to.auth.is_empty() && !to.srv {
        // Where an address says that the user is known; behind `+srv` (Atlas)
        // it is `admin`, whatever the database.
        to.auth.clone_from(&to.database);
    }
    // What an address doesn't say is taken for the safe one, but on this same
    // machine, where there is seldom a certificate.
    to.tls = tls.unwrap_or(if is_here(&to.host) {
        Tls::Off
    } else {
        Tls::Verify
    });
    if insecure && to.tls == Tls::Verify {
        to.tls = Tls::Require;
    } else if to.authority.is_some() && to.tls == Tls::Require {
        // Why else would there be one.
        to.tls = Tls::Verify;
    }
    to.user = user;
    to.name = match (&*to.database, &*to.host) {
        ("", host) => host.into(),
        (database, "") => database.into(),
        (database, host) => format!("{database} · {host}"),
    };
    let secret = secret.filter(|secret| !secret.is_empty());
    Ok((to, secret.map(Secret::new)))
}

/// Who enters, and the rest. A password may have written, as they are, letters
/// that an address keeps for itself.
fn split_user(rest: &str) -> (Option<&str>, &str) {
    // The last one: no database is called with an `@`, and a password cut in
    // two would end in the name of one.
    let query = rest.find('?').unwrap_or(rest.len());
    if let Some(at) = rest[..query].rfind('@') {
        return (Some(&rest[..at]), &rest[at + 1..]);
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    // `user:pa?ss@host`: what follows its `:` is no port.
    let odd = rest[..end].split_once(':').is_some_and(|(_, port)| {
        !port.is_empty() && !port.bytes().all(|byte| byte.is_ascii_digit())
    });
    match rest.rfind('@').filter(|_| odd) {
        Some(at) => (Some(&rest[..at]), &rest[at + 1..]),
        None => (None, rest),
    }
}

/// None when what follows its `:` is no port: it may be a password.
fn split_port(host: &str) -> Option<(String, Option<u16>)> {
    let (name, port) = match host.strip_prefix('[').and_then(|host| host.split_once(']')) {
        Some((inside, port)) => (inside, port.strip_prefix(':').unwrap_or(port)),
        None => match host.rsplit_once(':') {
            Some((name, port)) if !name.contains(':') => (name, port),
            _ => (host, ""),
        },
    };
    let port = match port {
        "" => None,
        port => Some(port.parse().ok()?),
    };
    Some((name.into(), port))
}

fn is_here(host: &str) -> bool {
    host.is_empty()
        || host.starts_with('/')
        || host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// The path of a file, by its ending.
fn file(text: &str) -> Result<Parsed, NoAddress> {
    let small = text.to_ascii_lowercase();
    let known = [".db", ".db3", ".sqlite", ".sqlite3"];
    let own = known.iter().any(|end| small.ends_with(end)) && !small.contains("://");
    match own {
        true => of_file(text),
        false => Err(NoAddress::Other),
    }
}

fn of_file(path: &str) -> Result<Parsed, NoAddress> {
    if path.is_empty() || path == ":memory:" {
        return Err(NoAddress::Other);
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let to = Connection {
        id: store::new_id(),
        name: name.into(),
        engine: Some(Engine::Sqlite),
        database: path.into(),
        ..Connection::default()
    };
    Ok((to, None))
}

/// `%20` and the like, as the bytes they are.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let two = (bytes[at] == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .filter(|two| two.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .and_then(|two| u8::from_str_radix(two, 16).ok());
        out.push(two.unwrap_or(bytes[at]));
        at += if two.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).unwrap_or_else(|_| text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> (Connection, Option<String>) {
        let (to, secret) = parse_address(text).unwrap_or_else(|why| panic!("{text}: {why:?}"));
        (to, secret.map(|secret| secret.reveal().to_string()))
    }

    fn why(text: &str) -> Option<NoAddress> {
        parse_address(text).err()
    }

    #[test]
    fn an_address_is_taken_apart() {
        let (to, secret) =
            parsed("postgres://ana:p%40ss%3A1@db.example.com:6543/shop?sslmode=verify-full&x=1");
        assert_eq!(to.engine, Some(Engine::Postgres));
        assert_eq!((&*to.host, to.port), ("db.example.com", Some(6543)));
        assert_eq!((&*to.user, &*to.database), ("ana", "shop"));
        assert_eq!((to.tls, &*to.name), (Tls::Verify, "shop · db.example.com"));
        assert_eq!(secret.as_deref(), Some("p@ss:1"));
        assert!(!to.id.is_empty() && to.id != parsed("mysql://h/a").0.id);

        let (to, secret) = parsed(" mysql+pymysql://root@127.0.0.1/a%20b ");
        assert_eq!((to.engine, to.port), (Some(Engine::MySql), None));
        assert_eq!((&*to.user, &*to.database), ("root", "a b"));
        assert_eq!((to.tls, secret), (Tls::Off, None));
        let (to, _) = parsed("jdbc:postgresql://[::1]:5433/x");
        assert_eq!((&*to.host, to.port, to.tls), ("::1", Some(5433), Tls::Off));
        let (to, secret) = parsed("postgresql:///x?host=/tmp&user=eva&password=a%2Fb");
        assert_eq!((&*to.host, &*to.user, to.tls), ("/tmp", "eva", Tls::Off));
        assert_eq!(secret.as_deref(), Some("a/b"));
    }

    #[test]
    fn how_far_the_server_is_looked_at_is_what_the_address_says() {
        for (query, tls) in [
            ("", Tls::Verify),
            ("?sslmode=disable", Tls::Off),
            ("?sslmode=require", Tls::Require),
            ("?sslmode=require&sslrootcert=/ca.pem", Tls::Verify),
            ("?sslmode=verify-ca", Tls::Verify),
            ("?ssl-mode=VERIFY_IDENTITY", Tls::Verify),
            ("?useSSL=false", Tls::Off),
        ] {
            let (to, _) = parsed(&format!("mysql://a@b.c/d{query}"));
            assert_eq!(to.tls, tls, "{query}");
        }
    }

    #[test]
    fn the_addresses_of_mongo_say_more() {
        let (to, secret) =
            parsed("mongodb+srv://ana:x@cluster0.abc.mongodb.net/shop?retryWrites=true");
        assert!(to.srv && to.engine == Some(Engine::Mongo));
        assert_eq!(
            (&*to.host, to.port, to.tls),
            ("cluster0.abc.mongodb.net", None, Tls::Verify)
        );
        assert_eq!((&*to.auth, secret.as_deref()), ("", Some("x")));
        assert_eq!(parsed("mongodb://ana:x@db.example.com/shop").0.auth, "shop");
        let (to, _) =
            parsed("mongodb://a:b@h1:27017,h2:27018/s?authSource=admin&tls=true&replicaSet=r");
        assert_eq!((&*to.host, to.port), ("h1:27017,h2:27018", None));
        assert_eq!((&*to.auth, to.tls, to.srv), ("admin", Tls::Verify, false));
        let (to, _) = parsed("mongodb://h/?tls=true&tlsAllowInvalidCertificates=true");
        assert_eq!(to.tls, Tls::Require);
    }

    #[test]
    fn a_password_written_as_it_is_never_stays_in_the_connection() {
        for password in ["p@ss", "pa/ss", "p?s#s", "a:b@c/d", "100%", "ñ%zz"] {
            let (to, secret) = parsed(&format!("postgres://ana:{password}@host.x/db"));
            assert_eq!(secret.as_deref(), Some(password));
            assert_eq!((&*to.host, &*to.database), ("host.x", "db"), "{password}");
            assert!(!format!("{to:?}").contains(password), "{password}");
        }
    }

    /// Where it can't be told what is the password and what the server, a
    /// piece of it would be kept as another thing.
    #[test]
    fn an_address_that_can_be_read_in_two_ways_is_none() {
        for text in [
            r"postgres://ana:*@\?&%@host.x",
            "postgres://ana:p@ss?x@host.x/db",
            "postgres://ana:123?x@host.x/db",
            "postgres://ana:hunter2",
            "postgres://ana%3Ahunter2%40host.x/db",
            "postgres://ana%3Ahunter2@host.x/db",
            "postgres://host.x/db?user=ana%3Ahunter2",
            "postgres://ana:hunter2@host.x/db%3Fpassword=hunter2",
            "mysql://ana:hun@ter 2/x@host x/db",
            "mongodb://h1:27017,ana:hunter2/db",
            "mongodb://h1/db?authSource=pwd%3Dhunter2",
        ] {
            assert_eq!(why(text), Some(NoAddress::Ambiguous), "{text}");
        }
        for text in [
            "postgres://host.x/db?user=ana@server",
            "postgres://ana@host.x/db?application_name=me@home&password=x",
            "postgres://ana%40server:a%3Fb@host.x/db",
        ] {
            assert_eq!(why(text), None, "{text}");
        }
    }

    #[test]
    fn a_file_is_known_by_its_address_or_its_ending() {
        for (text, path) in [
            ("sqlite:///tmp/a%20b.db", "/tmp/a b.db"),
            ("sqlite:///C:/data/x.db", "C:/data/x.db"),
            ("sqlite:x/y", "x/y"),
            ("/home/ana/shop.sqlite3", "/home/ana/shop.sqlite3"),
            (r"C:\data\shop.db", r"C:\data\shop.db"),
        ] {
            let (to, secret) = parsed(text);
            assert_eq!((to.engine, &*to.database), (Some(Engine::Sqlite), path));
            assert!(secret.is_none());
        }
        for other in [
            "",
            "hello",
            "https://a.b/c.db",
            "sqlite::memory:",
            "redis://a",
            "postgres:x",
        ] {
            assert_eq!(why(other), Some(NoAddress::Other), "{other}");
        }
    }

    #[test]
    #[ignore = "it touches the system's keychain, with an entry of its own"]
    fn the_keychain_keeps_reads_and_forgets() {
        let id = store::new_id();
        assert!(read(&id).unwrap().is_none());
        keep(&id, &Secret::new("one ñ 🔑")).unwrap();
        keep(&id, &Secret::new("two ñ 🔑")).unwrap();
        let held = read(&id).unwrap().map(|secret| secret.reveal().to_string());
        forget(&id).unwrap();
        forget(&id).unwrap();
        assert_eq!(held.as_deref(), Some("two ñ 🔑"));
        assert!(read(&id).unwrap().is_none());
    }
}
