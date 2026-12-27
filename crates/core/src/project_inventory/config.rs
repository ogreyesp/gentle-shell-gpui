//! What can be shown of an MCP server's entry in `mcp.json`. Only what is known
//! to be harmless is told; of anything else, that something is there. A value
//! that is left out leaves no trace here, not even its length.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

/// A piece of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Shown(String),
    Hidden,
}

/// One argument, with its value when it goes with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Argument {
    /// `--name` or `-n`.
    pub flag: Option<String>,
    /// What can be told of the rest.
    pub value: Option<String>,
    /// There is more, which isn't told.
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Config {
    /// A program of this computer.
    Program {
        command: Piece,
        arguments: Vec<Argument>,
        /// The names of its environment variables.
        variables: Vec<Piece>,
    },
    /// A server reached by its address.
    Address {
        address: Piece,
        /// The names of its headers.
        headers: Vec<Piece>,
    },
}

/// `--name` as programs write it.
static LONG: LazyLock<Regex> =
    LazyLock::new(|| expression("^--[A-Za-z][A-Za-z0-9]*([-_.][A-Za-z0-9]+)*$"));
/// The same, where a value may be instead: only plain words.
static WORDS: LazyLock<Regex> = LazyLock::new(|| expression("^--[a-z]+(-[a-z]+)*$"));
static SHORT: LazyLock<Regex> = LazyLock::new(|| expression("^-[A-Za-z]$"));
/// A package by its name, with its version or none.
static PACKAGE: LazyLock<Regex> = LazyLock::new(|| {
    expression("^(@[a-z0-9][a-z0-9._-]*/)?[a-z0-9][a-z0-9._-]*(@(latest|next|[0-9][0-9.]*))?$")
});
/// `NAME=value`, as variables are written.
static VARIABLE: LazyLock<Regex> = LazyLock::new(|| expression("(?s)^([A-Z][A-Z0-9_]*)=[^=].*$"));
/// The name of a variable or a header.
static NAME: LazyLock<Regex> = LazyLock::new(|| expression("^[A-Za-z_][A-Za-z0-9_-]*$"));

fn expression(text: &str) -> Regex {
    Regex::new(text).expect("a valid expression")
}

/// The longest name shown: over it, it isn't one.
const LONGEST: usize = 64;

/// The programs whose first argument is a package's name, or a command of
/// theirs.
const RUNNERS: [&str; 12] = [
    "npx", "uvx", "bunx", "pnpx", "pipx", "npm", "pnpm", "yarn", "bun", "uv", "docker", "podman",
];

/// The flags of [`RUNNERS`] that take nothing, before the package.
const ALONE: [&str; 4] = ["-y", "--yes", "-q", "--quiet"];

/// What can be shown of `entry`. None when it says nothing to connect to.
pub fn config(entry: &Value) -> Option<Config> {
    if let Some(command) = entry.get("command") {
        let command = command.as_str();
        return Some(Config::Program {
            command: command.map_or(Piece::Hidden, program),
            arguments: match entry.get("args") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(args)) => arguments(command.unwrap_or_default(), args),
                Some(_) => vec![anything()],
            },
            variables: names(entry.get("env")),
        });
    }
    let url = entry.get("url")?;
    Some(Config::Address {
        address: url
            .as_str()
            .and_then(address)
            .map_or(Piece::Hidden, |(address, _)| Piece::Shown(address)),
        headers: names(entry.get("headers")),
    })
}

/// The keys of an object, whose values are never told.
fn names(object: Option<&Value>) -> Vec<Piece> {
    match object {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(object)) => object
            .keys()
            .map(|name| match name.len() <= LONGEST && NAME.is_match(name) {
                true => Piece::Shown(name.clone()),
                false => Piece::Hidden,
            })
            .collect(),
        Some(_) => vec![Piece::Hidden],
    }
}

/// A command is the path of a program. One with more than that isn't.
fn program(command: &str) -> Piece {
    let more = ["=", " -", "://", "\n"]
        .iter()
        .any(|sign| command.contains(sign));
    if more || command.trim().is_empty() {
        Piece::Hidden
    } else {
        Piece::Shown(command.into())
    }
}

/// The scheme and the host of an http(s) address, and whether it has more.
fn address(text: &str) -> Option<(String, bool)> {
    let (scheme, rest) = text.split_once("://")?;
    if !["http", "https"].contains(&scheme.to_ascii_lowercase().as_str()) {
        return None;
    }
    // With an `@` further on, what is taken for the host may be a user.
    let host = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    if rest[host..].contains('@') {
        return None;
    }
    let url = url::Url::parse(text).ok()?;
    let host = url.host_str().filter(|host| !host.is_empty())?;
    let shown = format!("{}://{host}", url.scheme());
    let more = url.as_str().trim_end_matches('/') != shown;
    Some((shown, more))
}

fn anything() -> Argument {
    Argument {
        hidden: true,
        ..Default::default()
    }
}

/// What can be told of `value`, of `flag` or on its own.
fn value(flag: Option<&str>, value: &str) -> Argument {
    let (shown, hidden) = if let Some((address, more)) = address(value) {
        (Some(address), more)
    } else if matches!(flag, Some("-e" | "--env")) {
        let name = VARIABLE.captures(value).map(|found| found[1].to_string());
        (name.filter(|name| name.len() <= LONGEST), true)
    } else {
        (None, true)
    };
    Argument {
        flag: flag.map(Into::into),
        value: shown,
        hidden,
    }
}

fn arguments(command: &str, args: &[Value]) -> Vec<Argument> {
    let name = command.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.to_ascii_lowercase();
    let name = [".cmd", ".exe"]
        .iter()
        .find_map(|end| name.strip_suffix(end))
        .unwrap_or(&name);
    // The first argument is told only while nothing before it leaves a doubt
    // of which one it is.
    let mut package = RUNNERS.contains(&name);
    let mut found: Vec<Argument> = Vec::new();
    // The last flag may take what follows.
    let mut open = false;
    for arg in args {
        let Some(arg) = arg.as_str() else {
            found.push(anything());
            (open, package) = (false, false);
            continue;
        };
        let (flag, given) = match arg.split_once('=') {
            Some((flag, given)) if flag.starts_with('-') => (flag, Some(given)),
            _ => (arg, None),
        };
        let long = if open { &*WORDS } else { &*LONG };
        if arg == "--" {
            found.push(Argument {
                flag: Some(arg.into()),
                ..Default::default()
            });
            (open, package) = (false, false);
        } else if flag.len() <= LONGEST && (SHORT.is_match(flag) || long.is_match(flag)) {
            let alone = Argument {
                flag: Some(flag.into()),
                ..Default::default()
            };
            found.push(match given {
                Some(given) if !given.is_empty() => value(Some(flag), given),
                _ => alone,
            });
            open = given.is_none() && !(package && ALONE.contains(&flag));
        } else if open {
            let last = found.pop().unwrap_or_default();
            found.push(value(last.flag.as_deref(), arg));
            (open, package) = (false, false);
        } else if package && arg.len() <= LONGEST && PACKAGE.is_match(arg) {
            found.push(Argument {
                value: Some(arg.into()),
                ..Default::default()
            });
            package = false;
        } else {
            found.push(value(None, arg));
            package = false;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn arguments(command: &str, args: &[&str]) -> Vec<Argument> {
        match config(&json!({"command": command, "args": args})) {
            Some(Config::Program { arguments, .. }) => arguments,
            other => panic!("{other:?}"),
        }
    }

    /// As it reads: `·` where something isn't told.
    fn told(command: &str, args: &[&str]) -> String {
        let one = |argument: &Argument| {
            let hidden = argument.hidden.then(|| "·".to_string());
            let pieces = [argument.flag.clone(), argument.value.clone(), hidden];
            pieces.into_iter().flatten().collect::<Vec<_>>().join(" ")
        };
        let told: Vec<String> = arguments(command, args).iter().map(one).collect();
        told.join(" | ")
    }

    #[test]
    fn a_server_with_its_token_in_its_arguments_shows_none_of_it() {
        let entry = json!({
            "type": "stdio", "command": "uvx", "enabled": true, "description": "s3cret",
            "args": ["mcp-atlassian", "--confluence-url", "https://acme.example.net/wiki?k=s3cret",
                "--confluence-username", "ana@example.com", "--confluence-token", "s3cret",
                "--read-only"],
            "env": {"API_KEY": "s3cret", "s3cret value": "x"}, "cwd": "/s3cret",
        });
        let shown = |text: &str| Piece::Shown(text.into());
        let flag = |name: &str, value: Option<&str>, hidden: bool| Argument {
            flag: Some(name.into()),
            value: value.map(Into::into),
            hidden,
        };
        assert_eq!(
            config(&entry),
            Some(Config::Program {
                command: shown("uvx"),
                arguments: vec![
                    Argument {
                        value: Some("mcp-atlassian".into()),
                        ..Default::default()
                    },
                    flag("--confluence-url", Some("https://acme.example.net"), true),
                    flag("--confluence-username", None, true),
                    flag("--confluence-token", None, true),
                    flag("--read-only", None, false),
                ],
                variables: vec![shown("API_KEY"), Piece::Hidden],
            })
        );
        let entry = json!({
            "type": "http", "url": "https://ana:s3cret@mcp.example.com:8443/s3cret?t=s3cret#s3cret",
            "headers": {"Authorization": "Bearer s3cret", "X-Key": "s3cret"},
        });
        assert_eq!(
            config(&entry),
            Some(Config::Address {
                address: shown("https://mcp.example.com"),
                headers: vec![shown("Authorization"), shown("X-Key")],
            })
        );
    }

    #[test]
    fn an_argument_is_told_only_when_it_is_known_to_be_harmless() {
        for (command, args, expected) in [
            // The package, after switches that take nothing.
            (
                "npx",
                &["-y", "@acme/mcp@1.2.3"][..],
                "-y | @acme/mcp@1.2.3",
            ),
            ("/opt/bin/npx", &["server-files"], "server-files"),
            (
                "C:\\node\\npx.cmd",
                &["server-files@latest"],
                "server-files@latest",
            ),
            // Only the first: the rest can be anything.
            ("npx", &["server-pg", "postgres-s3cret"], "server-pg | ·"),
            (
                "docker",
                &["run", "-i", "--rm", "-e", "KEY=s3cret", "mcp/img"],
                "run | -i | --rm | -e KEY · | ·",
            ),
            ("docker", &["run", "--env=KEY=s3cret"], "run | --env KEY ·"),
            // `-e` with something that isn't a variable, and another program's.
            ("docker", &["run", "-e", "s3cret"], "run | -e ·"),
            ("docker", &["run", "-e", "c2VjcmV0=="], "run | -e ·"),
            ("mine", &["-e", "s3cret=a"], "-e ·"),
            // Not a package.
            ("npx", &["git+https://s3cret@example.com/a"], "·"),
            ("npx", &["./s3cret"], "·"),
            ("npx", &["S3cret"], "·"),
            // Nor is what another program takes first.
            ("my-server", &["s3cret"], "·"),
            ("node", &["/home/ana/s3cret.js"], "·"),
            // A flag that may take nothing: what follows isn't known either.
            (
                "uvx",
                &["--isolated", "server", "s3cret"],
                "--isolated · | ·",
            ),
            ("x", &["--token", "s3cret"], "--token ·"),
            ("x", &["--token=s3cret"], "--token ·"),
            ("x", &["--token="], "--token"),
            ("x", &["-t", "s3cret", "s3cret"], "-t · | ·"),
            // What looks like a flag and may be a value.
            ("x", &["--token", "-s3cret"], "--token ·"),
            ("x", &["--token", "--S3cret"], "--token ·"),
            ("x", &["-ps3cret"], "·"),
            ("x", &["--s3cret value"], "·"),
            ("x", &["--on", "--off"], "--on | --off"),
            ("x", &["--", "s3cret"], "-- | ·"),
            // An address keeps its scheme and host.
            (
                "x",
                &["--url", "https://example.com/"],
                "--url https://example.com",
            ),
            (
                "x",
                &["--url=HTTP://Example.com:80/s3cret"],
                "--url http://example.com ·",
            ),
            (
                "x",
                &["https://s3cret@example.com"],
                "https://example.com ·",
            ),
            ("x", &["postgres://ana:s3cret@example.com/db"], "·"),
            ("x", &["https:s3cret"], "·"),
            // An `@` after the host: what comes before it may be a password.
            ("x", &["https://ana:12/s3cret@example.com"], "·"),
            ("x", &["https://s3cret?@example.com"], "·"),
            ("x", &["https://"], "·"),
        ] {
            assert_eq!(told(command, args), expected, "{command} {args:?}");
        }
        let long = "a".repeat(200);
        assert_eq!(told("npx", &[&long]), "·");
    }

    /// Two entries that only differ in what is hidden are told the same.
    #[test]
    fn what_is_hidden_leaves_no_trace() {
        let entry = |secret: &str| {
            json!({
                "command": "uvx",
                "args": ["server", "--token", secret, format!("--key={secret}"), "-e",
                    format!("KEY={secret}"), secret, format!("https://example.com/{secret}")],
                "env": {"K": secret},
            })
        };
        let (short, long) = ("Ab1", "x9$ß-/_ very long and odd s3cret \u{1f600}\n--more");
        assert_eq!(config(&entry(short)), config(&entry(long)));
        let address = |secret: &str| json!({"url": format!("https://example.com/{secret}"), "headers": {"K": secret}});
        assert_eq!(config(&address(short)), config(&address(long)));
    }

    #[test]
    fn an_entry_pi_refuses_tells_no_more() {
        let hidden = Piece::Hidden;
        let program = |command, arguments, variables| {
            Some(Config::Program {
                command,
                arguments,
                variables,
            })
        };
        let anything = || Argument {
            hidden: true,
            ..Default::default()
        };
        for (entry, expected) in [
            (json!("s3cret"), None),
            (json!({"enabled": false}), None),
            (
                json!({"command": "K=s3cret npx", "args": "s3cret", "env": ["s3cret"]}),
                program(hidden.clone(), vec![anything()], vec![hidden.clone()]),
            ),
            (
                json!({"command": ["s3cret"], "args": [1]}),
                program(hidden.clone(), vec![anything()], Vec::new()),
            ),
            (
                json!({"command": "/bin/x --token s3cret"}),
                program(hidden.clone(), Vec::new(), Vec::new()),
            ),
            (
                json!({"url": "ftp://s3cret", "headers": 3}),
                Some(Config::Address {
                    address: hidden.clone(),
                    headers: vec![hidden.clone()],
                }),
            ),
        ] {
            assert_eq!(config(&entry), expected, "{entry}");
        }
    }
}
