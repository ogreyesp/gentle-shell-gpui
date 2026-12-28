//! What the parts of a connection can't have: a password out of its place, or
//! a whole address. They are written in a file and drawn as they are, so what
//! can't be told apart is refused.

use super::model::{Connection, Engine};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Name,
    Host,
    User,
    Database,
    Authority,
    /// The database that knows the user, which only an address says.
    Auth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrong {
    /// It has a password in it: it isn't said again, nor left in sight.
    Password,
    /// A whole address, or a piece of one.
    Address,
    /// A user with a colon: what follows may be a password.
    Colon,
    /// What no server is called.
    Host,
}

/// The first part that isn't as it should, and why.
pub fn misplaced(to: &Connection) -> Option<(Part, Wrong)> {
    let parts = [
        (Part::Name, &*to.name),
        (Part::Host, &*to.host),
        (Part::User, &*to.user),
        (Part::Database, &*to.database),
        (Part::Authority, to.authority.as_deref().unwrap_or_default()),
        (Part::Auth, &*to.auth),
    ];
    parts.into_iter().find_map(|(part, text)| {
        let file = to.engine == Some(Engine::Sqlite) && part == Part::Database;
        wrong(part, text, file).map(|wrong| (part, wrong))
    })
}

/// What is wrong with the text of a part; `file` when it is a path.
fn wrong(part: Part, text: &str, file: bool) -> Option<Wrong> {
    if has_password(text) {
        return Some(Wrong::Password);
    }
    if text.contains("://") {
        return Some(Wrong::Address);
    }
    match part {
        Part::Host if !is_host(text) => Some(Wrong::Host),
        Part::User if text.contains(':') => Some(Wrong::Colon),
        // `shop?sslmode=require`: the end of an address.
        Part::Database | Part::Auth if !file => {
            let query = text
                .split_once('?')
                .is_some_and(|(_, rest)| rest.contains('='));
            query.then_some(Wrong::Address)
        }
        _ => None,
    }
}

/// Whether a password is in it, by how it is written: `password=…`, `pwd: …`,
/// or `user:…@server`.
pub fn has_password(text: &str) -> bool {
    let small = text
        .to_lowercase()
        .replace("%3d", "=")
        .replace("%3a", ":")
        .replace("%40", "@");
    let named = [
        "password",
        "passwd",
        "passphrase",
        "pwd",
        "pass",
        "contraseña",
    ];
    let named = named.iter().any(|word| {
        small.match_indices(word).any(|(at, _)| {
            let rest = small[at + word.len()..].trim_start_matches([' ', '\t', '"', '\'']);
            rest.starts_with(['=', ':'])
        })
    });
    // Between a `:` and an `@`, in one word.
    let entered = small.split_whitespace().any(|word| {
        let colon = word
            .rfind('@')
            .and_then(|at| word[..at].find(':').map(|colon| (colon, at)));
        colon.is_some_and(|(colon, at)| at > colon + 1)
    });
    named || entered
}

/// A name, a number or the folder of a socket; several with commas.
fn is_host(text: &str) -> bool {
    if text.starts_with('/') {
        return !text.contains(['=', '?', '@', '\\']) && !text.chars().any(char::is_control);
    }
    text.split(',').all(|one| {
        let one = one.trim();
        // One of IPv6, with its brackets when it has a port.
        let inside = one.strip_prefix('[').and_then(|one| one.split_once(']'));
        let (name, port) = match inside {
            Some((name, port)) => (
                name,
                port.strip_prefix(':').or((port.is_empty()).then_some("0")),
            ),
            None if one.matches(':').count() == 1 => {
                let (name, port) = one.split_once(':').unwrap_or((one, ""));
                (name, Some(port))
            }
            None => (one, Some("0")),
        };
        let six = name.contains(':') || inside.is_some();
        let good = match six {
            // `fe80::1%en0` says by where it goes out.
            true => name
                .split('%')
                .next()
                .is_some_and(|one| one.parse::<std::net::Ipv6Addr>().is_ok()),
            false => name
                .chars()
                .all(|one| one.is_alphanumeric() || "-_.".contains(one)),
        };
        good && port.is_some_and(|port| port.parse::<u16>().is_ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type Of = fn(&mut Connection) -> &mut String;

    fn shop() -> Connection {
        Connection {
            name: "Shop: the good one".into(),
            engine: Some(Engine::Postgres),
            host: "db-1.example.com".into(),
            user: "ana@server".into(),
            database: "shop".into(),
            ..Connection::default()
        }
    }

    #[test]
    fn a_password_is_found_in_any_part() {
        for text in [
            "host=db.example user=ana password=hunter2",
            "HOST=db PWD = hunter2",
            "Server=db;Uid=ana;Pwd=hunter2;",
            "shop?password=hunter2",
            "shop?password%3Dhunter2",
            "ana:hunter2@db.example/shop",
            "ana%3Ahunter2%40db.example",
            "postgres://ana:hunter2@db.example",
            "ana:hun@ter2@db",
            "password: hunter2",
            "contraseña = hunter2",
        ] {
            let ways: [(Part, Of); 6] = [
                (Part::Name, |to| &mut to.name),
                (Part::Host, |to| &mut to.host),
                (Part::User, |to| &mut to.user),
                (Part::Database, |to| &mut to.database),
                (Part::Authority, |to| to.authority.get_or_insert_default()),
                (Part::Auth, |to| &mut to.auth),
            ];
            for (part, of) in ways {
                let mut to = shop();
                *of(&mut to) = text.into();
                assert_eq!(misplaced(&to), Some((part, Wrong::Password)), "{text}");
            }
        }
        let file = |database: &str| Connection {
            engine: Some(Engine::Sqlite),
            database: database.into(),
            ..Connection::default()
        };
        assert!(misplaced(&file("/tmp/a?b=c/my shop.db")).is_none());
        assert!(misplaced(&file("/tmp/a.db?password=x")).is_some());
    }

    #[test]
    fn a_server_is_a_name_or_a_number() {
        for host in [
            "",
            "localhost",
            "10.0.0.1",
            "::1",
            "[::1]",
            "fe80::1%en0",
            "h1:27017,h2:27018",
            "h1, h2",
            "[::1]:27017",
            "bücher.example",
            "my_db",
            "/var/run/my postgres",
        ] {
            let to = Connection {
                host: host.into(),
                ..shop()
            };
            assert_eq!(misplaced(&to), None, "{host}");
        }
        for host in [
            "\\",
            "host db",
            "host=db",
            "ana:hunter2",
            "ana@db",
            "db/shop",
            "db?x",
            "db#x",
            "h1,ana:hunter2",
            "[::1]hunter2",
            "db:",
            "a\nb",
            "/tmp?x",
            "%",
        ] {
            let to = Connection {
                host: host.into(),
                ..shop()
            };
            assert_eq!(misplaced(&to), Some((Part::Host, Wrong::Host)), "{host:?}");
        }
    }

    #[test]
    fn what_may_be_a_piece_of_an_address_is_refused() {
        let user = Connection {
            user: "ana:hunter2".into(),
            ..shop()
        };
        assert_eq!(misplaced(&user), Some((Part::User, Wrong::Colon)));
        let database = Connection {
            database: "shop?sslmode=require".into(),
            ..shop()
        };
        assert_eq!(misplaced(&database), Some((Part::Database, Wrong::Address)));
        let name = Connection {
            name: "mysql://db/shop".into(),
            ..shop()
        };
        assert_eq!(misplaced(&name), Some((Part::Name, Wrong::Address)));
        assert_eq!(misplaced(&shop()), None);
        for good in [
            "Mi tienda (10:30)",
            "shop@home",
            "The passport: scans",
            "a?",
        ] {
            assert_eq!(
                misplaced(&Connection {
                    name: good.into(),
                    ..shop()
                }),
                None,
                "{good}"
            );
        }
    }
}
