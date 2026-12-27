//! Changing one value of a JSON file a person also writes: only its bytes
//! change, the rest (order, spacing, how each number or escape was written,
//! the keys the app doesn't know) stays as it was, and taking out what was put
//! in gives the same text back.

use std::ops::Range;

use serde_json::Value;

/// A step into a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'a> {
    Key(&'a str),
    At(usize),
}

/// A JSON file whose root is an object.
#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    text: String,
    value: Value,
}

impl Doc {
    /// None when `text` isn't JSON or isn't an object.
    pub fn parse(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(&text[mark(text)..]).ok()?;
        value.is_object().then(|| Self {
            text: text.to_string(),
            value,
        })
    }

    /// The document of a file that doesn't exist yet.
    pub fn new() -> Self {
        Self {
            text: "{}\n".into(),
            value: Value::Object(Default::default()),
        }
    }

    pub fn value(&self) -> &Value {
        &self.value
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Nothing is left in it.
    pub fn is_empty(&self) -> bool {
        self.value
            .as_object()
            .is_none_or(|object| object.is_empty())
    }

    /// Put `value` at `path`: in the place of what is there, or after the last
    /// of its siblings. What holds it has to be there.
    pub fn set(&mut self, path: &[Step], value: &Value) {
        let Some((last, holder)) = path.split_last() else {
            return;
        };
        let root = self.root();
        let Some(holder) = root.at(holder) else {
            return;
        };
        let body = self.text[mark(&self.text)..].trim();
        let spread = match holder.members.first() {
            Some(first) => self.text[holder.span.start..first.span.start].contains('\n'),
            None => body.contains('\n') || self.is_empty(),
        };
        let indent = match holder.members.first() {
            Some(first) if spread => self.indent(first.span.start).to_string(),
            _ => format!("{}{}", self.indent(holder.span.start), self.unit()),
        };
        let written = if spread {
            self.spread(value, &indent)
        } else {
            one_line(value)
        };
        let (range, text) = if let Some(member) = holder.member(last) {
            (member.node.span.clone(), written)
        } else {
            let written = match last {
                Step::Key(key) => format!("{}: {written}", Value::from(*key)),
                Step::At(_) => written,
            };
            let line = self.line_end();
            match (holder.members.last(), spread) {
                (Some(last), true) => (
                    last.span.end..last.span.end,
                    format!(",{line}{indent}{written}"),
                ),
                (Some(last), false) => (last.span.end..last.span.end, format!(", {written}")),
                (None, spread) => {
                    let open = &self.text[holder.span.start..holder.span.start + 1];
                    let close = if open == "{" { "}" } else { "]" };
                    let outer = self.indent(holder.span.start);
                    let text = if spread {
                        format!("{open}{line}{indent}{written}{line}{outer}{close}")
                    } else {
                        format!("{open}{written}{close}")
                    };
                    (holder.span.clone(), text)
                }
            }
        };
        self.replace(range, &text);
    }

    /// Whether the key `path` ends in is written once in what holds it.
    pub fn is_once(&self, path: &[Step]) -> bool {
        let Some((Step::Key(key), holder)) = path.split_last() else {
            return false;
        };
        let root = self.root();
        root.at(holder).is_some_and(|holder| {
            let keys = holder.members.iter().map(|member| member.key.as_deref());
            keys.filter(|own| *own == Some(*key)).count() == 1
        })
    }

    /// Take out what is at `path`, if anything is: a key written more than
    /// once, whole, or the one before would count.
    pub fn remove(&mut self, path: &[Step]) {
        let again = matches!(path.last(), Some(Step::Key(_)));
        while self.remove_one(path) && again {}
    }

    /// Whether there was one.
    fn remove_one(&mut self, path: &[Step]) -> bool {
        let Some((last, holder)) = path.split_last() else {
            return false;
        };
        let root = self.root();
        let Some(holder) = root.at(holder) else {
            return false;
        };
        let Some(at) = holder.position(last) else {
            return false;
        };
        let members = &holder.members;
        if members.len() == 1 {
            let empty = if self.text[holder.span.start..].starts_with('{') {
                "{}"
            } else {
                "[]"
            };
            self.replace(holder.span.clone(), empty);
        } else if at == 0 {
            self.replace(members[0].span.start..members[1].span.start, "");
        } else {
            self.replace(members[at - 1].span.end..members[at].span.end, "");
        }
        true
    }

    /// Make the list at `path` hold `list` (None: no list), touching only the
    /// entries that differ: some may go and others come at the end. Entries
    /// that aren't text stay.
    pub fn set_list(&mut self, path: &[Step], list: Option<&[String]>) {
        let Some(list) = list else {
            return self.remove(path);
        };
        let now = path.iter().try_fold(&self.value, |value, step| match step {
            Step::Key(key) => value.get(key),
            Step::At(at) => value.get(at),
        });
        let Some(now) = now.and_then(Value::as_array).cloned() else {
            return self.set(path, &Value::from(list));
        };
        let mut wanted = list.iter().peekable();
        let mut gone = Vec::new();
        for (at, entry) in now.iter().enumerate() {
            if let Some(entry) = entry.as_str()
                && wanted.next_if(|next| *next == entry).is_none()
            {
                gone.push(at);
            }
        }
        let inside =
            |at: usize| -> Vec<Step> { path.iter().copied().chain([Step::At(at)]).collect() };
        for at in gone.iter().rev() {
            self.remove(&inside(*at));
        }
        for (at, entry) in wanted.enumerate() {
            self.set(
                &inside(now.len() - gone.len() + at),
                &Value::from(entry.as_str()),
            );
        }
    }

    fn replace(&mut self, range: Range<usize>, with: &str) {
        self.text.replace_range(range, with);
        if let Ok(value) = serde_json::from_str(&self.text[mark(&self.text)..]) {
            self.value = value;
        }
    }

    fn root(&self) -> Node {
        let mut reader = Reader {
            bytes: self.text.as_bytes(),
            at: mark(&self.text),
        };
        reader.node()
    }

    /// The space at the start of the line `at` is on.
    fn indent(&self, at: usize) -> &str {
        let line = &self.text[self.text[..at].rfind('\n').map_or(0, |line| line + 1)..];
        &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
    }

    /// One step of the file's indentation; two spaces when it shows none.
    fn unit(&self) -> &str {
        self.text
            .lines()
            .map(|line| &line[..line.len() - line.trim_start_matches([' ', '\t']).len()])
            .find(|indent| !indent.is_empty())
            .unwrap_or("  ")
    }

    fn line_end(&self) -> &'static str {
        if self.text.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        }
    }

    /// `value` over several lines, the first where it is put and the rest
    /// from `indent`.
    fn spread(&self, value: &Value, indent: &str) -> String {
        let unit = self.unit();
        let pretty = format!("{value:#}");
        let mut lines = pretty.lines();
        let mut text = lines.next().unwrap_or_default().to_string();
        for line in lines {
            let inner = line.trim_start_matches(' ');
            text.push_str(self.line_end());
            text.push_str(indent);
            text.push_str(&unit.repeat((line.len() - inner.len()) / 2));
            text.push_str(inner);
        }
        text
    }
}

impl Default for Doc {
    fn default() -> Self {
        Self::new()
    }
}

/// The length of the byte order mark some editors put first.
fn mark(text: &str) -> usize {
    if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    }
}

fn one_line(value: &Value) -> String {
    match value {
        Value::Object(object) => {
            let members: Vec<String> = object
                .iter()
                .map(|(key, value)| format!("{}: {}", Value::from(key.as_str()), one_line(value)))
                .collect();
            format!("{{{}}}", members.join(", "))
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(one_line).collect();
            format!("[{}]", items.join(", "))
        }
        value => value.to_string(),
    }
}

/// Where a value is, and what it holds.
struct Node {
    span: Range<usize>,
    members: Vec<Member>,
}

/// A member of an object or an item of a list, from its key on.
struct Member {
    key: Option<String>,
    span: Range<usize>,
    node: Node,
}

impl Node {
    /// The last of a repeated key, the one JSON readers keep.
    fn position(&self, step: &Step) -> Option<usize> {
        match step {
            Step::Key(key) => self
                .members
                .iter()
                .rposition(|member| member.key.as_deref() == Some(key)),
            Step::At(at) => (*at < self.members.len()).then_some(*at),
        }
    }

    fn member(&self, step: &Step) -> Option<&Member> {
        self.position(step).map(|at| &self.members[at])
    }

    fn at(&self, path: &[Step]) -> Option<&Node> {
        path.iter()
            .try_fold(self, |node, step| Some(&node.member(step)?.node))
    }
}

/// Finds where the values of a text already known to be JSON are.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn peek(&self) -> u8 {
        self.bytes.get(self.at).copied().unwrap_or_default()
    }

    fn space(&mut self) {
        while self.peek().is_ascii_whitespace() {
            self.at += 1;
        }
    }

    fn string(&mut self) -> String {
        let start = self.at;
        self.at += 1;
        while self.at < self.bytes.len() && self.peek() != b'"' {
            self.at += if self.peek() == b'\\' { 2 } else { 1 };
        }
        self.at += 1;
        serde_json::from_slice(&self.bytes[start..self.at.min(self.bytes.len())])
            .unwrap_or_default()
    }

    fn node(&mut self) -> Node {
        self.space();
        let start = self.at;
        let mut members = Vec::new();
        match self.peek() {
            b'"' => {
                self.string();
            }
            open @ (b'{' | b'[') => {
                self.at += 1;
                self.space();
                while !matches!(self.peek(), b'}' | b']' | 0) {
                    let from = self.at;
                    let key = (open == b'{').then(|| {
                        let key = self.string();
                        self.space();
                        // The colon.
                        self.at += 1;
                        key
                    });
                    let node = self.node();
                    members.push(Member {
                        key,
                        span: from..self.at,
                        node,
                    });
                    self.space();
                    if self.peek() == b',' {
                        self.at += 1;
                        self.space();
                    }
                }
                self.at += 1;
            }
            _ => {
                while !matches!(self.peek(), b',' | b'}' | b']' | 0)
                    && !self.peek().is_ascii_whitespace()
                {
                    self.at += 1;
                }
            }
        }
        Node {
            span: start..self.at,
            members,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Step::{At, Key};
    use super::*;
    use serde_json::json;

    fn doc(text: &str) -> Doc {
        Doc::parse(text).expect("a JSON object")
    }

    const SETTINGS: &str = "{\n  \"theme\": \"caf\\u00e9\",\n  \"ratio\": 1.50,\n  \"packages\": [ \"npm:a\",\"npm:b\" ]\n}\n";

    #[test]
    fn a_new_key_goes_last_and_nothing_else_moves() {
        let mut settings = doc(SETTINGS);
        settings.set(&[Key("skills")], &json!(["-skills/a"]));
        assert_eq!(
            settings.text(),
            "{\n  \"theme\": \"caf\\u00e9\",\n  \"ratio\": 1.50,\n  \"packages\": [ \"npm:a\",\"npm:b\" ],\n  \"skills\": [\n    \"-skills/a\"\n  ]\n}\n"
        );
        assert_eq!(settings.value()["skills"], json!(["-skills/a"]));
        settings.remove(&[Key("skills")]);
        assert_eq!(settings.text(), SETTINGS);
    }

    #[test]
    fn the_files_own_indentation_and_line_ends_are_used() {
        let tabs = "{\r\n\t\"mcpServers\": {\r\n\t\t\"docs\": {\r\n\t\t\t\"command\": \"x\"\r\n\t\t}\r\n\t}\r\n}";
        let mut mcp = doc(tabs);
        mcp.set(
            &[Key("mcpServers"), Key("docs"), Key("enabled")],
            &json!(false),
        );
        assert_eq!(
            mcp.text(),
            "{\r\n\t\"mcpServers\": {\r\n\t\t\"docs\": {\r\n\t\t\t\"command\": \"x\",\r\n\t\t\t\"enabled\": false\r\n\t\t}\r\n\t}\r\n}"
        );
        mcp.remove(&[Key("mcpServers"), Key("docs"), Key("enabled")]);
        assert_eq!(mcp.text(), tabs);
    }

    #[test]
    fn a_file_on_one_line_stays_on_one_line() {
        let mut mcp = doc(r#"{"mcpServers":{"docs":{"command":"x"}}}"#);
        mcp.set(
            &[Key("mcpServers"), Key("docs"), Key("enabled")],
            &json!(false),
        );
        assert_eq!(
            mcp.text(),
            r#"{"mcpServers":{"docs":{"command":"x", "enabled": false}}}"#
        );
        mcp.set(&[Key("skills")], &json!(["a", {"b": 1}]));
        assert!(
            mcp.text().ends_with(r#"}}, "skills": ["a", {"b": 1}]}"#),
            "{}",
            mcp.text()
        );
    }

    #[test]
    fn a_value_is_replaced_where_it_is() {
        let mut settings = doc(SETTINGS);
        settings.set(
            &[Key("packages"), At(0)],
            &json!({"source": "npm:a", "skills": ["-x"]}),
        );
        assert_eq!(
            settings.value()["packages"],
            json!([{"source": "npm:a", "skills": ["-x"]}, "npm:b"])
        );
        settings.set(&[Key("packages"), At(0)], &json!("npm:a"));
        assert_eq!(settings.text(), SETTINGS);
    }

    #[test]
    fn a_new_file_is_written_as_pi_writes_it() {
        let mut file = Doc::new();
        file.set(&[Key("mcpServers")], &json!({"docs": {"enabled": false}}));
        assert_eq!(
            file.text(),
            "{\n  \"mcpServers\": {\n    \"docs\": {\n      \"enabled\": false\n    }\n  }\n}\n"
        );
        file.remove(&[Key("mcpServers"), Key("docs")]);
        assert_eq!(file.text(), "{\n  \"mcpServers\": {}\n}\n");
        file.remove(&[Key("mcpServers")]);
        assert!(file.is_empty());
        assert_eq!(file.text(), Doc::new().text());
    }

    #[test]
    fn a_list_changes_only_in_what_differs() {
        let mut settings = doc("{\"skills\": [ \"~/s\", 7,\n \"-a\", \"!b\" ] }");
        let list = |entries: &[&str]| -> Vec<String> {
            entries.iter().map(|entry| entry.to_string()).collect()
        };
        settings.set_list(&[Key("skills")], Some(&list(&["~/s", "!b", "-c"])));
        assert_eq!(settings.value()["skills"], json!(["~/s", 7, "!b", "-c"]));
        settings.set_list(&[Key("skills")], None);
        assert_eq!(settings.text(), "{}");
        settings.set_list(&[Key("skills")], Some(&list(&["-c"])));
        assert_eq!(settings.value(), &json!({"skills": ["-c"]}));
    }

    #[test]
    fn the_mark_some_editors_put_first_stays() {
        let mut settings = doc("\u{feff}{\"a\": 1}");
        settings.set(&[Key("b")], &json!(2));
        assert_eq!(settings.text(), "\u{feff}{\"a\": 1, \"b\": 2}");
    }

    #[test]
    fn what_isnt_a_json_object_is_refused() {
        for text in ["", "[]", "{\"a\": 1,}", "// mine\n{}", "{\"a\": 1} x"] {
            assert!(Doc::parse(text).is_none(), "{text}");
        }
    }

    #[test]
    fn text_that_looks_like_structure_is_only_text() {
        let text = r#"{"a": "}, \"b\": [", "c": ["x]", "ñ"]}"#;
        let mut file = doc(text);
        file.set(&[Key("c"), At(2)], &json!("z"));
        assert_eq!(
            file.value(),
            &json!({"a": "}, \"b\": [", "c": ["x]", "ñ", "z"]})
        );
        file.remove(&[Key("c"), At(2)]);
        assert_eq!(file.text(), text);
    }

    #[test]
    fn a_key_written_twice_goes_whole() {
        let mut file = doc(r#"{"enabled": false, "a": 1, "enabled": false}"#);
        file.remove(&[Key("enabled")]);
        assert_eq!(file.text(), r#"{"a": 1}"#);
        let mut file = doc(r#"{"a": [1], "a": [2]}"#);
        file.remove(&[Key("a")]);
        assert_eq!(file.text(), "{}");
        // An item of a list is one, whatever the next holds.
        let mut file = doc(r#"{"a": [1, 1, 1]}"#);
        file.remove(&[Key("a"), At(0)]);
        assert_eq!(file.text(), r#"{"a": [1, 1]}"#);
    }
}
