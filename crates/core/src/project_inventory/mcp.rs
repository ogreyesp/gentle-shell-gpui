//! The MCP servers of the user's `mcp.json` and the project's
//! `.pi/mcp.json`, read as Pi does (`extensions/mcp/config.js`), and turning
//! one on or off: only its `enabled` is ever written.

use serde_json::{Value, json};

use super::json_edit::{Doc, Step};
use super::reasons::{Field, ServerProblem};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    /// The project's file defines it, not only changes it.
    pub project: bool,
    pub on: bool,
    /// How the user's file leaves it, when that is where it is defined.
    pub everywhere: Option<bool>,
    /// What this project says of one of the user's, also when it is the same.
    pub here: Option<bool>,
    /// Why Pi doesn't load it.
    pub problem: Option<ServerProblem>,
}

/// What the tools of `server` start with.
pub fn tool_prefix(server: &str) -> String {
    format!("mcp__{}__", server.replace('-', "_"))
}

/// An entry with none of these only changes a server defined elsewhere.
fn only_changes(entry: &Value) -> bool {
    ["command", "url", "type"]
        .iter()
        .all(|key| entry.get(key).is_none())
}

/// The servers Pi would load, in its order. A project's entry with no
/// `command`, `url` or `type` only changes the user's server of that name; any
/// other takes its place.
pub fn servers(user: Option<&Value>, project: Option<&Value>) -> Vec<Server> {
    let mut found: Vec<Server> = Vec::new();
    let entries = |file: Option<&Value>| {
        file.and_then(|file| file["mcpServers"].as_object().cloned())
            .unwrap_or_default()
    };
    for (project, file) in [(false, user), (true, project)] {
        for (name, entry) in entries(file) {
            let on = entry["enabled"] != Value::Bool(false);
            let known = found
                .iter()
                .position(|server| server.name == name && server.problem.is_none());
            let refused = |problem: ServerProblem| Server {
                name: name.clone(),
                project,
                on: false,
                everywhere: None,
                here: None,
                problem: Some(problem),
            };
            if project && entry.is_object() && only_changes(&entry) {
                match known {
                    Some(at) => {
                        let allowed = entry.as_object().is_some_and(|entry| {
                            entry.iter().all(|(key, value)| match key.as_str() {
                                "enabled" => value.is_boolean(),
                                "exposure" | "toolExposure" => true,
                                _ => false,
                            })
                        });
                        if allowed && entry.get("enabled").is_some() {
                            found[at].on = on;
                            found[at].here = Some(on);
                        }
                    }
                    None => found.push(refused(ServerProblem::OnlyChanges)),
                }
                continue;
            }
            let clash = found.iter().find(|other| {
                other.problem.is_none()
                    && other.name != name
                    && tool_prefix(&other.name) == tool_prefix(&name)
            });
            let problem = problem(&name, &entry)
                .or_else(|| clash.map(|other| ServerProblem::NameTaken(other.name.clone())))
                .or_else(|| {
                    (project && entry.get("url").is_some() && entry.get("auth").is_some())
                        .then_some(ServerProblem::ProjectAuth)
                });
            if let Some(problem) = problem {
                found.push(refused(problem));
                continue;
            }
            let server = Server {
                name: name.clone(),
                project,
                on,
                everywhere: (!project).then_some(on),
                here: None,
                problem: None,
            };
            match known {
                Some(at) => found[at] = server,
                None => found.push(server),
            }
        }
    }
    found
}

/// Why Pi refuses `entry`, naming its fields and never what they hold.
fn problem(name: &str, entry: &Value) -> Option<ServerProblem> {
    let field = |field: Field| Some(ServerProblem::Field(field));
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return Some(ServerProblem::BadName);
    }
    let Some(fields) = entry.as_object() else {
        return Some(ServerProblem::NotObject);
    };
    let texts = |value: &Value| {
        value
            .as_object()
            .is_some_and(|value| value.values().all(Value::is_string))
    };
    let wrong = |key: &str, right: &dyn Fn(&Value) -> bool| {
        fields.get(key).is_some_and(|value| !right(value))
    };
    if wrong("enabled", &Value::is_boolean) {
        return field(Field::Enabled);
    }
    if wrong("description", &Value::is_string) {
        return field(Field::Description);
    }
    if wrong("timeout", &|value| {
        value.as_f64().is_some_and(|seconds| seconds > 0.0)
    }) {
        return field(Field::Timeout);
    }
    let kind = fields.get("type").map(|kind| kind.as_str().unwrap_or(""));
    if kind == Some("sse") {
        return Some(ServerProblem::Sse);
    }
    if let Some(url) = fields.get("url").and_then(Value::as_str)
        && matches!(kind, None | Some("http" | "streamable-http"))
    {
        if !url::Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https")) {
            return field(Field::Url);
        }
        if wrong("headers", &texts) {
            return field(Field::Headers);
        }
        return None;
    }
    if fields.get("command").is_some_and(Value::is_string) && matches!(kind, None | Some("stdio")) {
        if wrong("args", &|value| {
            value
                .as_array()
                .is_some_and(|args| args.iter().all(Value::is_string))
        }) {
            return field(Field::Args);
        }
        if wrong("env", &texts) {
            return field(Field::Env);
        }
        if wrong("cwd", &Value::is_string) {
            return field(Field::Cwd);
        }
        return None;
    }
    Some(ServerProblem::NoConnection)
}

const SERVERS: Step = Step::Key("mcpServers");
const ENABLED: Step = Step::Key("enabled");

/// Turn `name` on or off in the file that defines it.
pub fn switch(file: &mut Doc, name: &str, on: bool) {
    let path = [SERVERS, Step::Key(name), ENABLED];
    if on {
        file.remove(&path);
    } else {
        file.set(&path, &json!(false));
    }
}

/// What a project's file says of a server of the user's: `want`, or nothing
/// (as every other project has it), with no empty entry left behind.
pub fn switch_here(file: &mut Doc, name: &str, want: Option<bool>) {
    let entry = [SERVERS, Step::Key(name)];
    let empty = |file: &Doc, path: &[&str]| {
        path.iter()
            .try_fold(file.value(), |value, key| value.get(key))
            .and_then(Value::as_object)
            .is_some_and(|object| object.is_empty())
    };
    if let Some(on) = want {
        if file.value().get("mcpServers").is_none() {
            file.set(&[SERVERS], &json!({}));
        }
        if file.value()["mcpServers"].get(name).is_none() {
            file.set(&entry, &json!({}));
        }
        file.set(&[SERVERS, Step::Key(name), ENABLED], &json!(on));
        return;
    }
    file.remove(&[SERVERS, Step::Key(name), ENABLED]);
    // One written twice stays: the other may hold what nobody has elsewhere.
    if empty(file, &["mcpServers", name]) && file.is_once(&entry) {
        file.remove(&entry);
        if empty(file, &["mcpServers"]) && file.is_once(&[SERVERS]) {
            file.remove(&[SERVERS]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(user: Value, project: Option<Value>) -> Vec<(String, bool, bool, Option<bool>)> {
        servers(Some(&user), project.as_ref())
            .into_iter()
            .filter(|server| server.problem.is_none())
            .map(|server| (server.name, server.project, server.on, server.everywhere))
            .collect()
    }

    #[test]
    fn the_project_changes_or_replaces_the_users_servers() {
        let user = json!({"mcpServers": {
            "docs": {"command": "x"},
            "wiki": {"url": "https://example.com/mcp", "enabled": false},
            "db": {"command": "y"},
        }});
        assert_eq!(
            found(user.clone(), None),
            [
                ("docs".into(), false, true, Some(true)),
                ("wiki".into(), false, false, Some(false)),
                ("db".into(), false, true, Some(true)),
            ]
        );
        let project = json!({"mcpServers": {
            "docs": {"enabled": false},
            "db": {"command": "mine", "enabled": true},
            "own": {"type": "http", "url": "http://localhost:1"},
        }});
        assert_eq!(
            found(user, Some(project)),
            [
                ("docs".into(), false, false, Some(true)),
                ("wiki".into(), false, false, Some(false)),
                ("db".into(), true, true, None),
                ("own".into(), true, true, None),
            ]
        );
    }

    #[test]
    fn an_entry_pi_refuses_says_why_and_never_what_it_holds() {
        let user = json!({"mcpServers": {
            "a b": {"command": "s3cret"},
            "list": ["s3cret"],
            "none": {"env": {"K": "s3cret"}},
            "sse": {"type": "sse", "url": "https://s3cret"},
            "bad-url": {"url": "ftp://s3cret"},
            "args": {"command": "s3cret", "args": "s3cret"},
            "env": {"command": "s3cret", "env": {"K": 1}},
            "on": {"command": "s3cret", "enabled": "s3cret"},
            "same-name": {"command": "s3cret"},
            "same_name": {"command": "s3cret"},
        }});
        let project = json!({"mcpServers": {
            "ghost": {"enabled": false},
            "auth": {"url": "https://s3cret", "auth": {"provider": "s3cret"}},
            "same-name": {"enabled": false, "env": {}},
        }});
        let all = servers(Some(&user), Some(&project));
        let refused: Vec<&str> = all
            .iter()
            .filter(|server| server.problem.is_some())
            .map(|server| server.name.as_str())
            .collect();
        assert_eq!(
            refused,
            [
                "a b",
                "list",
                "none",
                "sse",
                "bad-url",
                "args",
                "env",
                "on",
                "same_name",
                "ghost",
                "auth"
            ]
        );
        let field = |field| Some(ServerProblem::Field(field));
        let why: Vec<_> = all
            .iter()
            .filter_map(|server| server.problem.clone())
            .collect();
        assert_eq!(why[0], ServerProblem::BadName);
        assert_eq!(why[1], ServerProblem::NotObject);
        assert_eq!(why[2], ServerProblem::NoConnection);
        assert_eq!(why[3], ServerProblem::Sse);
        for (at, wrong) in [
            (4, Field::Url),
            (5, Field::Args),
            (6, Field::Env),
            (7, Field::Enabled),
        ] {
            assert_eq!(Some(why[at].clone()), field(wrong));
        }
        assert_eq!(why[8], ServerProblem::NameTaken("same-name".into()));
        assert_eq!(why[9], ServerProblem::OnlyChanges);
        assert_eq!(why[10], ServerProblem::ProjectAuth);
        for server in &all {
            let problem = format!("{:?}", server.problem);
            assert!(!problem.contains("s3cret"), "{problem}");
        }
        // An override with more than Pi lets it change is left out: the
        // user's server stays as it was.
        let same = all
            .iter()
            .find(|server| server.name == "same-name")
            .unwrap();
        assert!(same.on);
    }

    #[test]
    fn a_servers_tools_carry_its_name() {
        assert_eq!(tool_prefix("my-docs"), "mcp__my_docs__");
    }

    #[test]
    fn a_server_is_turned_off_and_on_in_its_own_file() {
        let text = "{\n  \"mcpServers\": {\n    \"docs\": {\n      \"command\": \"x\",\n      \"env\": { \"K\": \"v\" }\n    }\n  }\n}\n";
        let mut file = Doc::parse(text).unwrap();
        switch(&mut file, "docs", false);
        assert_eq!(file.value()["mcpServers"]["docs"]["enabled"], json!(false));
        assert_eq!(
            file.text(),
            text.replace("\"v\" }\n", "\"v\" },\n      \"enabled\": false\n")
        );
        switch(&mut file, "docs", true);
        assert_eq!(file.text(), text);
    }

    #[test]
    fn a_project_keeps_only_whether_the_users_server_is_on() {
        let mut file = Doc::new();
        switch_here(&mut file, "docs", Some(false));
        assert_eq!(
            file.value(),
            &json!({"mcpServers": {"docs": {"enabled": false}}})
        );
        switch_here(&mut file, "docs", None);
        assert!(file.is_empty(), "{}", file.text());

        // What else the project changes of it, and its other servers, stay.
        let text = r#"{"mcpServers": {"docs": {"exposure": "direct"}, "own": {"command": "x"}}}"#;
        let mut file = Doc::parse(text).unwrap();
        switch_here(&mut file, "docs", Some(false));
        switch_here(&mut file, "docs", None);
        assert_eq!(file.text(), text);
    }

    #[test]
    fn an_entry_written_twice_keeps_its_first() {
        // JSON readers keep the last; the first may be all there is of a key.
        let first = r#""docs": {"command": "npx", "env": {"KEY": "made-up"}}"#;
        let twice = format!(r#"{{"mcpServers": {{{first}, "docs": {{"enabled": false}}}}}}"#);
        let mut file = Doc::parse(&twice).unwrap();
        switch_here(&mut file, "docs", None);
        let left = format!(r#"{{"mcpServers": {{{first}, "docs": {{}}}}}}"#);
        assert_eq!(file.text(), left);
        let first = format!(r#""mcpServers": {{{first}}}"#);
        let twice = format!(r#"{{{first}, "mcpServers": {{"docs": {{"enabled": false}}}}}}"#);
        let mut file = Doc::parse(&twice).unwrap();
        switch_here(&mut file, "docs", None);
        assert_eq!(file.text(), format!(r#"{{{first}, "mcpServers": {{}}}}"#));
    }
}
