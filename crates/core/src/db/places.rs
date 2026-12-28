//! What the parts of a connection can't have: a password out of its place, or
//! a whole address. They are written in a file and drawn as they are, so what
//! can't be told apart is refused. The text of a query is written too, without
//! the passwords that it has for sure ([`hidden`]).

use super::{
    lex::{self, Kind, Token},
    model::{Connection, Engine},
};
use std::ops::Range;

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
        let file =
            to.engine == Some(Engine::Sqlite) && part == Part::Database || part == Part::Authority;
        wrong(part, text, file).map(|wrong| (part, wrong))
    })
}

/// What is wrong with the text of a part; `file` when it is a path.
fn wrong(part: Part, text: &str, file: bool) -> Option<Wrong> {
    // `ana/hunter2@server`, as some programs write who enters.
    let entered = || {
        let who = text.rsplit_once('@').map(|(who, _)| who);
        part == Part::User && who.is_some_and(|who| who.contains('/'))
    };
    if has_password(text) || !file && seems_password(text) || entered() {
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

/// The words that say that a password follows, and the ones that say other
/// things too: those, only whole (`Compass: north`).
const NAMED: [&str; 5] = ["password", "passwd", "passphrase", "pwd", "contraseña"];
const MAYBE: [&str; 3] = ["pass", "pw", "clave"];

/// Where each of these words ends in a text of small letters, when it is one
/// by itself.
fn whole<'a>(small: &'a str, words: &'a [&str]) -> impl Iterator<Item = &'a str> {
    let edge = |other: Option<char>| other.is_none_or(|other| !other.is_alphanumeric());
    words.iter().flat_map(move |word| {
        small.match_indices(word).filter_map(move |(at, _)| {
            let rest = &small[at + word.len()..];
            let alone = edge(small[..at].chars().next_back()) && edge(rest.chars().next());
            alone.then_some(rest)
        })
    })
}

/// Whether one may be, by a single word that follows: `pass: hunter2`, `pw
/// hunter2`. While it is still being written it isn't known.
fn seems_password(text: &str) -> bool {
    let small = text.to_lowercase();
    let one = |rest: &str| -> Option<String> {
        let mut words = rest.split_whitespace();
        words
            .next()
            .filter(|_| words.next().is_none())
            .map(Into::into)
    };
    let said = whole(&small, &MAYBE)
        .filter_map(|rest| rest.trim_start().strip_prefix(':'))
        .any(|rest| one(rest).is_some());
    // Without a sign between them, only what isn't a word of any language.
    let odd = |word: String| !word.chars().all(char::is_alphabetic);
    let all = [&NAMED[..], &MAYBE].concat();
    said || whole(&small, &all)
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .any(|rest| one(rest).is_some_and(odd))
}

/// Whether a password is in it for sure, by how it is written: `password=…`,
/// `pwd: …`, or `user:…@server`.
pub fn has_password(text: &str) -> bool {
    let small = text
        .to_lowercase()
        .replace("%3d", "=")
        .replace("%3a", ":")
        .replace("%40", "@");
    let sign = |rest: &str| {
        let rest = rest.trim_start_matches([' ', '\t', '"', '\'']);
        rest.chars().next().unwrap_or(' ')
    };
    let named = NAMED.iter().any(|word| {
        let mut found = small.match_indices(word);
        found.any(|(at, _)| matches!(sign(&small[at + word.len()..]), '=' | ':'))
    });
    let named = named || whole(&small, &MAYBE).any(|rest| sign(rest) == '=');
    // Between a `:` and an `@`, in one word.
    let entered = small.split_whitespace().any(|word| {
        let colon = word
            .rfind('@')
            .and_then(|at| word[..at].find(':').map(|colon| (colon, at)));
        colon.is_some_and(|(colon, at)| at > colon + 1)
    });
    named || entered
}

/// A server and the port written with it: `db.example.com:5433`, `[::1]:5433`.
pub fn split_port(host: &str) -> Option<(&str, u16)> {
    let (name, port) = host.trim().rsplit_once(':')?;
    let inside = name
        .strip_prefix('[')
        .and_then(|name| name.strip_suffix(']'));
    let name = inside.unwrap_or(name);
    let one = !name.is_empty() && !name.contains(',') && (inside.is_some() || !name.contains(':'));
    let port = port.parse().ok().filter(|port| *port > 0);
    port.filter(|_| one).map(|port| (name, port))
}

/// What takes the place of a password.
const HIDDEN: &str = "•••";

/// The text of a query as it may be in a file: without what is a password for
/// sure. The one of an address (`postgres://user:…@server`), of the words of a
/// connection inside of a text (`'host=… password=…'`), or given to a user of
/// the server (`PASSWORD '…'`, `IDENTIFIED BY '…'`). What a query compares
/// (`WHERE password = 'x'`) is only data. In doubt it stays: an ordinary query
/// with a piece hidden comes back broken.
pub fn hidden(text: &str) -> String {
    let (mut out, mut from) = (String::with_capacity(text.len()), 0);
    for range in passwords(text) {
        out.push_str(&text[from..range.start]);
        out.push_str(HIDDEN);
        from = range.end;
    }
    out + &text[from..]
}

/// A text that was hidden, with the passwords that `own`, another version of
/// the same query, has in its places. None when they can't be the same ones.
pub fn shown_again(hidden_text: &str, own: &str) -> Option<String> {
    let pieces: Vec<&str> = hidden_text.split(HIDDEN).collect();
    let passwords = passwords(own);
    if pieces.len() != passwords.len() + 1 {
        return None;
    }
    let mut out = String::from(pieces[0]);
    for (password, piece) in passwords.into_iter().zip(&pieces[1..]) {
        out.push_str(&own[password]);
        out.push_str(piece);
    }
    // Never one that would be written in sight.
    (hidden(&out) == hidden_text).then_some(out)
}

/// Where each one is, in order and apart from each other.
fn passwords(text: &str) -> Vec<Range<usize>> {
    let tokens = lex::tokens(Engine::Postgres, text).unwrap_or_default();
    let mut found: Vec<Range<usize>> = addresses(text, &tokens);
    let words: Vec<_> = tokens
        .iter()
        .filter(|token| token.kind != Kind::Comment)
        .collect();
    // One that doesn't end, or that is no statement but those words alone.
    if words.is_empty() || words.get(1).is_some_and(|mark| mark.is_mark("=")) {
        found.extend(settings(text, 0));
    }
    let is = |at: usize, word: &str| words.get(at).is_some_and(|token| token.is(word));
    let sets = is(0, "SET") && is(1, "PASSWORD");
    // Where `password 'x'` or `identified AS 'x'` is a column and its name.
    let asks = is(0, "SELECT") || is(0, "WITH");
    for (at, token) in words.iter().enumerate() {
        if !matches!(token.kind, Kind::Text | Kind::Name) {
            continue;
        }
        found.extend(settings(token.text, token.at));
        let given = at.checked_sub(1).is_some_and(|before| {
            let back = |by: usize, word: &str| before >= by && is(before - by, word);
            // `IDENTIFIED WITH plugin AS '…'`
            let with = back(3, "IDENTIFIED") && (back(2, "WITH") || back(2, "VIA"));
            is(before, "PASSWORD")
                || is(before, "BY") && (with || back(1, "IDENTIFIED"))
                || with && (is(before, "AS") || is(before, "USING"))
        });
        let given = given && !asks;
        if token.kind == Kind::Text && token.text.len() > 2 && (given || sets) {
            found.push(token.at + 1..token.end() - 1);
        }
    }
    found.retain(|range| !range.is_empty());
    found.sort_by_key(|range| (range.start, range.end));
    let mut apart: Vec<Range<usize>> = Vec::with_capacity(found.len());
    for range in found {
        match apart.last_mut() {
            Some(last) if range.start < last.end => last.end = last.end.max(range.end),
            _ => apart.push(range),
        }
    }
    apart
}

/// The addresses whose password may have a blank, or no server after it yet:
/// `chat://room:general` is of anything else.
const DATABASES: [&str; 8] = [
    "postgres",
    "postgresql",
    "mysql",
    "mariadb",
    "mongodb",
    "mongodb+srv",
    "redis",
    "rediss",
];

/// Between the `:` and the `@` of each address, and what its end says. Only
/// before its first `/`, `?` or `#`: a password written with one as it is
/// stays in sight, and so do the hours and the mails of any other address.
fn addresses(text: &str, tokens: &[Token<'_>]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices("://") {
        let from = at + 3;
        let scheme = text[..at].trim_end_matches(|one: char| one.is_alphanumeric() || one == '+');
        let name = text[scheme.len()..at].to_lowercase();
        // `^https?://` is a pattern.
        if name.is_empty() {
            continue;
        }
        // It ends with the text it is in, or with the quotes that it has
        // inside of one, or else with its line.
        let there = tokens
            .partition_point(|token| token.at <= at)
            .checked_sub(1);
        let quoted = there
            .map(|there| &tokens[there])
            .filter(|token| matches!(token.kind, Kind::Text | Kind::Name) && at < token.end());
        let end = match quoted.map(inside) {
            Some(inside) if inside.start == scheme.len() => inside.end,
            inside => {
                let quote = scheme.chars().next_back();
                let quote = quote.filter(|quote| "'\"`".contains(*quote));
                let end = text[from..].find(quote.unwrap_or('\n'));
                let end = end.map_or(text.len(), |end| from + end);
                inside.map_or(end, |inside| inside.end.min(end))
            }
        };
        let line = &text[from..end.max(from)];
        let line = line.split('\n').next().unwrap_or_default();
        let known = DATABASES.contains(&&*name);
        let ends = |one: char| "/?#".contains(one) || !known && one.is_whitespace();
        let enters = line.split(ends).next().unwrap_or_default();
        let word = enters.find(char::is_whitespace).unwrap_or(enters.len());
        if let Some(colon) = enters.find(':').filter(|colon| *colon < word) {
            let user = &enters[..colon];
            let port = enters[colon + 1..word].split(',').next();
            let port = port.is_some_and(|port| port.bytes().all(|byte| byte.is_ascii_digit()));
            let server = enters.rfind('@').filter(|at| *at > colon);
            // `user:hunter2`, without its server yet; not `server:5432/shop`.
            let end = server.or((known && !port).then_some(word));
            // `server@…:5432`, or `[::1]:5432`.
            let good = !user.contains(['@', '[', '(', '*']) && !has_wildcard(user);
            let end = end.filter(|end| good && !is_pattern(&enters[colon + 1..*end]));
            found.extend(end.map(|end| from + colon + 1..from + end));
        }
        if let Some(query) = line.find('?') {
            found.extend(values(&line[query..], from + query));
        }
    }
    found
}

/// What a text or a name has inside of its quotes, or of its `$tag$`.
fn inside(token: &Token<'_>) -> Range<usize> {
    let tag = token.text.strip_prefix('$').and_then(|rest| rest.find('$'));
    let quotes = tag.map_or(1, |tag| tag + 2);
    token.at + quotes..token.end() - quotes
}

/// A `%` that isn't a letter of an address (`%40`).
fn has_wildcard(text: &str) -> bool {
    let hex = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_hexdigit);
    let bytes = text.as_bytes();
    let mut all = bytes.iter().enumerate();
    all.any(|(at, byte)| *byte == b'%' && !(hex(bytes.get(at + 1)) && hex(bytes.get(at + 2))))
}

/// Whether it is what a `LIKE` or a regular expression looks for, and no
/// password: `%`, `[^@]+`, `(\w+)`, `.*`.
fn is_pattern(text: &str) -> bool {
    let first: String = text.chars().take(3).collect();
    text.ends_with('%')
        || first.starts_with('%') && has_wildcard(&first)
        || ["[", "(", ".*", ".+"]
            .iter()
            .any(|with| text.starts_with(with))
}

/// The passwords among the words of a connection: `host=a user=b password=c`.
fn settings(text: &str, at: usize) -> Vec<Range<usize>> {
    let small = text.to_lowercase();
    let others = [
        "host=",
        "hostaddr=",
        "server=",
        "user=",
        "uid=",
        "dbname=",
        "database=",
        "port=",
        "service=",
    ];
    let plain = small.replace([' ', '\t'], "");
    match others.iter().any(|other| plain.contains(other)) {
        true => values(text, at),
        false => Vec::new(),
    }
}

/// What is after each `password=`, up to a blank, a separator or its quotes.
fn values(text: &str, at: usize) -> Vec<Range<usize>> {
    // The places of the small letters are the ones of the text.
    let small = text.to_ascii_lowercase();
    let mut found = Vec::new();
    for word in ["password", "passwd", "pwd"] {
        for (place, _) in small.match_indices(word) {
            let rest = &text[place + word.len()..];
            let Some(value) = rest.trim_start().strip_prefix('=') else {
                continue;
            };
            // Quotes inside of quotes are written twice, or with a `\`.
            let value = value.trim_start();
            let inside = value.trim_start_matches(['\'', '"', '\\']);
            let end = match inside.len() < value.len() {
                true => inside.find(['\'', '"']),
                false => inside.find(|one: char| one.is_whitespace() || "'\";&".contains(one)),
            };
            let from = text.len() - inside.len();
            let end = from + end.unwrap_or(inside.len());
            if from < end && !is_pattern(&text[from..end]) {
                found.push(at + from..at + end);
            }
        }
    }
    found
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
    fn a_word_that_says_other_things_too_has_to_be_whole() {
        let name = |name: &str| {
            misplaced(&Connection {
                name: name.into(),
                ..shop()
            })
        };
        for good in [
            "Compass: north",
            "Bypass: the river",
            "Pass: the good one",
            "Enclave: norte",
            "Password manager",
            "Passwords 2",
            "The pass",
            "Mi clave primaria 2",
        ] {
            assert_eq!(name(good), None, "{good}");
            assert!(!has_password(good), "{good}");
        }
        for bad in [
            "pass: hunter2",
            "Pass:secret",
            "pw hunter2",
            "shop, pwd hunter2",
            "password h!",
            "clave: hunter2",
            "pass=hunter2",
            "PGPASSWORD=hunter2",
            "MYSQL_PWD=hunter2",
            "la clave = hunter2",
        ] {
            assert_eq!(name(bad), Some((Part::Name, Wrong::Password)), "{bad}");
        }
        let user = |user: &str| {
            misplaced(&Connection {
                user: user.into(),
                ..shop()
            })
        };
        let password = Some((Part::User, Wrong::Password));
        assert_eq!(user("ana/hunter2@casa"), password);
        assert_eq!(user("DOMAIN/ana"), None);
        // A file is called as it is.
        let file = Connection {
            engine: Some(Engine::Sqlite),
            database: "/tmp/a@b/pw 2024.db".into(),
            ..Connection::default()
        };
        assert_eq!(misplaced(&file), None);
    }

    #[test]
    fn a_port_is_told_from_its_server() {
        for (host, is) in [
            ("db.example.com:5433", Some(("db.example.com", 5433))),
            (" 10.0.0.1:1 ", Some(("10.0.0.1", 1))),
            ("[::1]:5433", Some(("::1", 5433))),
            ("::1", None),
            ("fe80::1:5433", None),
            ("db", None),
            ("db:", None),
            ("db:0", None),
            ("db:70000", None),
            (":5432", None),
            ("ana:hunter2", None),
            // Each of several has its own.
            ("h1:27017,h2:27018", None),
            ("h1,h2:27018", None),
        ] {
            assert_eq!(split_port(host), is, "{host}");
        }
    }

    #[test]
    fn a_query_is_written_without_its_passwords() {
        for (text, is) in [
            ("postgres://ana:hunter2@h/db", "postgres://ana:•••@h/db"),
            ("postgres://ana:hun@ter 2@h/db", "postgres://ana:•••@h/db"),
            ("mysql://ana:hunter2", "mysql://ana:•••"),
            (
                "mongodb+srv://a:hunter2@h/?x=1",
                "mongodb+srv://a:•••@h/?x=1",
            ),
            (
                "postgres://h:5432/db?user=ana&password=hunter2&x=1",
                "postgres://h:5432/db?user=ana&password=•••&x=1",
            ),
            (
                "SELECT dblink('postgres://a:hunter2@h/db', 'SELECT ''a@b''')",
                "SELECT dblink('postgres://a:•••@h/db', 'SELECT ''a@b''')",
            ),
            (
                "SELECT dblink('host=h password=hunter2', 'x'), 'password=1'",
                "SELECT dblink('host=h password=•••', 'x'), 'password=1'",
            ),
            (
                "SELECT dblink($$dbname=a PASSWORD = ''hun ter2'' user=b$$)",
                "SELECT dblink($$dbname=a PASSWORD = ''•••'' user=b$$)",
            ),
            (
                "host=h user=a password=hunter2",
                "host=h user=a password=•••",
            ),
            ("Server=h;Uid=a;Pwd=hunter2;", "Server=h;Uid=a;Pwd=•••;"),
            (
                "SELECT dblink('host=h password=hunter2",
                "SELECT dblink('host=h password=•••",
            ),
            (
                "ALTER ROLE ana WITH PASSWORD 'hunter2' LOGIN",
                "ALTER ROLE ana WITH PASSWORD '•••' LOGIN",
            ),
            (
                "CREATE USER 'ana'@'%' IDENTIFIED WITH x BY 'hunter2'",
                "CREATE USER 'ana'@'%' IDENTIFIED WITH x BY '•••'",
            ),
            (
                "SET PASSWORD FOR ana = 'hunter2'",
                "SET PASSWORD FOR ana = '•••'",
            ),
            (
                r#"{"collection": "a", "filter": {"u": "mongodb://a:hunter2@h"}}"#,
                r#"{"collection": "a", "filter": {"u": "mongodb://a:•••@h"}}"#,
            ),
        ] {
            assert_eq!(hidden(text), is);
            assert_eq!(hidden(is), is);
        }
        for same in [
            "",
            "SELECT * FROM users WHERE password = 'x' AND host = 'a' AND user = b",
            "SELECT * FROM a WHERE url LIKE 'http://a.b:80/%' AND b = 'x@y'",
            "SELECT * FROM logs WHERE line LIKE '%password=%'",
            "SELECT 'http://a/b?c=d', '10:30@x' FROM t -- http://a:80/b a@b",
            "SELECT it's",
            "ñ://",
            "SELECT '://:@', '://', ':password='",
        ] {
            assert_eq!(hidden(same), same);
        }
    }

    #[test]
    fn a_text_without_a_password_stays() {
        for same in [
            "SELECT 'https://a.b/x?at=10:30&mail=a@b.c'",
            "SELECT 'http://a.b:8080/c?mail=a@b.c'",
            "SELECT 'https://a.b/c:d@e', 'https://medium.com/@ana/post:1', 'http://a.b/c#d:e@f'",
            "SELECT * FROM t WHERE url ~ '^https?://[^/:]+(:[0-9]+)?/' AND mail = 'a@b.c'",
            "SELECT * FROM t WHERE url ~ 'https://[^:]+:[^@]+@' OR url LIKE 'http://%:%@%'",
            "SELECT regexp_replace(url, '^(https?://)([^:@]+:[^@]+@)?', '\\1') FROM t",
            "SELECT * FROM logs WHERE line LIKE '%user=%password=%'",
            "SELECT * FROM logs WHERE line LIKE '%user=ana%password=%no%' OR a = 'a@b'",
            "SELECT * FROM logs WHERE line ~ 'user=(\\w+) password=(\\w+)'",
            "SELECT identified AS 'algo' FROM t",
            "SELECT * FROM identified ORDER BY 'a'",
            "SELECT password 'clave' FROM users",
            "SELECT 'chat://room:general', 'app://user:42/orders', 'urn://isbn:123x'",
            "SELECT 'http://' || host || ':' || port || '/a@b' FROM t",
            "SELECT 'mongodb://h1:27017,h2:27018/a', 'postgres://[::1]:5432/db'",
            "SELECT * FROM t -- http://wiki:x por ana@casa.es",
            r#"{"collection": "a", "filter": {"url": "http://a.b/c", "x": 1, "mail": "ana@casa.es"}}"#,
            r#"{"collection": "a", "filter": {"url": {"$regex": "://[^:]+:[^@]+@"}}}"#,
        ] {
            assert_eq!(hidden(same), same);
        }
        // The ones that have it, however it is written.
        for (text, is) in [
            (
                "SELECT 'https://ana:hunter2@h/x?mail=a@b.c'",
                "SELECT 'https://ana:•••@h/x?mail=a@b.c'",
            ),
            (
                "postgres://an%40a:h%2Funter(2@h/db",
                "postgres://an%40a:•••@h/db",
            ),
            (
                "SELECT 'postgres://ana:100%sure@[::1]:5432/db'",
                "SELECT 'postgres://ana:•••@[::1]:5432/db'",
            ),
            ("postgres://ana:it's mine@h/db", "postgres://ana:•••@h/db"),
            (
                "SELECT 'redis://:hunter2@h:6379/0'",
                "SELECT 'redis://:•••@h:6379/0'",
            ),
            (
                "SELECT dblink('host=h password=100%sure', 'x')",
                "SELECT dblink('host=h password=•••', 'x')",
            ),
            (
                "CREATE USER a IDENTIFIED WITH x AS 'hash'",
                "CREATE USER a IDENTIFIED WITH x AS '•••'",
            ),
            (
                "CREATE USER a IDENTIFIED VIA x USING 'hash'",
                "CREATE USER a IDENTIFIED VIA x USING '•••'",
            ),
            (
                "CREATE USER a IDENTIFIED BY 'hunter2'",
                "CREATE USER a IDENTIFIED BY '•••'",
            ),
            (
                "CREATE USER a IDENTIFIED BY PASSWORD 'hash'",
                "CREATE USER a IDENTIFIED BY PASSWORD '•••'",
            ),
        ] {
            assert_eq!(hidden(text), is);
            assert_eq!(hidden(is), is);
        }
    }

    #[test]
    fn what_was_hidden_is_shown_again_only_in_its_place() {
        let own = "SELECT dblink('host=h password=hunter2', 'S')";
        for (there, is) in [
            (
                "SELECT dblink('host=h password=•••', 'SELECT 1')",
                Some("SELECT dblink('host=h password=hunter2', 'SELECT 1')"),
            ),
            // Not where it would be written in sight, nor for another one.
            ("SELECT '•••'", None),
            ("SELECT 1", None),
            (
                "SELECT dblink('host=h password=•••'), dblink('host=b password=•••')",
                None,
            ),
        ] {
            assert_eq!(shown_again(there, own).as_deref(), is, "{there}");
        }
        let none = shown_again("SELECT 2", "SELECT 1");
        assert_eq!(none.as_deref(), Some("SELECT 2"));
    }

    #[test]
    fn no_query_makes_it_panic() {
        let pieces = [
            "://",
            "mysql://",
            "%",
            "/",
            ":",
            "@",
            "'",
            "\"",
            "ñ",
            "İ",
            " ",
            "\n",
            "password",
            "=",
            "host=",
            "?",
            "PASSWORD ",
            "\\",
            "$$",
            "a",
            ";",
        ];
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    for d in pieces {
                        let text = format!("{a}{b}{c}{d}");
                        let once = hidden(&text);
                        assert_eq!(hidden(&once), once, "{text:?}");
                    }
                }
            }
        }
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
