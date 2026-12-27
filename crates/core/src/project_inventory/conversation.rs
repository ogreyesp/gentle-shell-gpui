//! What a saved conversation says of its context and of what was used in it,
//! read line by line from Pi's session file: the prompt and the tools the
//! agent has (system messages, replayed in order), the skills read and the
//! MCP tools called.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::bytes::Regex;
use serde_json::Value;

use super::{Part, PartKind, tokens};
use crate::usage::time::parse_iso_ms;

/// The prompt an agent has, in characters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prompt {
    /// What isn't in a section.
    loose: usize,
    sections: BTreeMap<String, usize>,
    /// Each tool with the characters of its declaration, in order.
    pub tools: Vec<(String, usize)>,
}

/// Something of the inventory seen in use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Used {
    /// A `SKILL.md` read with the read tool, as its call names it.
    Read(String),
    /// A skill started with `/skill:`, with its file.
    Started { name: String, path: String },
    /// An MCP tool, by its whole name.
    Tool(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub what: Used,
    /// The call's or the message's own id, the same in every copy of the
    /// conversation (a fork).
    pub id: String,
    /// Milliseconds since the epoch.
    pub at: Option<i64>,
}

/// What was read of a session file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// The folder it ran in.
    pub cwd: String,
    pub prompt: Option<Prompt>,
    pub seen: Vec<Seen>,
}

/// What a line has when it says something here. Most of a session file is what
/// tools gave back, and is passed over without parsing it.
static TELLS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#""role":"system"|"systemMessage"|SKILL\.md|<skill name=|"mcp__|"type":"session"[,}]"#,
    )
    .expect("a valid expression")
});

/// How Pi writes a skill started with `/skill:` in the message.
static STARTED: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"^<skill name="([^"]+)" location="([^"]+)">\n"#)
        .expect("a valid expression")
});

/// The system message of an entry, and whether the prompt starts again with it
/// (a compaction) instead of changing the one there was.
fn system(entry: &Value) -> Option<(bool, &Value)> {
    let (again, message) = match entry["type"].as_str()? {
        "compaction" => (true, &entry["systemMessage"]),
        "message" if entry["message"]["role"] == "system" => (false, &entry["message"]),
        _ => return None,
    };
    message.is_object().then_some((again, message))
}

impl Scan {
    /// Take the next line of the file. One with nothing to say isn't parsed.
    pub fn line(&mut self, line: &[u8]) {
        if !TELLS.is_match(line) {
            return;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if let Some((again, message)) = system(&entry) {
            if again {
                self.prompt = None;
            }
            self.prompt.get_or_insert_default().take(message);
            return;
        }
        match entry["type"].as_str() {
            Some("session") if self.cwd.is_empty() => {
                self.cwd = entry["cwd"].as_str().unwrap_or_default().to_string();
            }
            Some("message") => self.uses(&entry),
            _ => {}
        }
    }

    fn uses(&mut self, entry: &Value) {
        let message = &entry["message"];
        let at = message["timestamp"]
            .as_i64()
            .or_else(|| parse_iso_ms(entry["timestamp"].as_str()?));
        let content = message["content"].as_array();
        let calls: Vec<&Value> = match message["role"].as_str() {
            Some("assistant") => content
                .into_iter()
                .flatten()
                .filter(|block| block["type"] == "toolCall")
                .collect(),
            Some("toolResult") => message["nestedCalls"]["calls"]
                .as_array()
                .into_iter()
                .flatten()
                .collect(),
            Some("user") => {
                let text = message["content"].as_str().or_else(|| {
                    content?
                        .iter()
                        .find(|block| block["type"] == "text")?
                        .get("text")?
                        .as_str()
                });
                if let Some(started) = text.and_then(|text| STARTED.captures(text)) {
                    self.seen.push(Seen {
                        what: Used::Started {
                            name: started[1].to_string(),
                            path: started[2].to_string(),
                        },
                        id: entry["id"].as_str().unwrap_or_default().to_string(),
                        at,
                    });
                }
                return;
            }
            _ => return,
        };
        for call in calls {
            let what = match call["name"].as_str() {
                Some("read") => call["arguments"]["path"]
                    .as_str()
                    .filter(|path| path.ends_with("SKILL.md"))
                    .map(|path| Used::Read(path.to_string())),
                Some(tool) if tool.starts_with("mcp__") => Some(Used::Tool(tool.to_string())),
                _ => None,
            };
            if let Some(what) = what {
                self.seen.push(Seen {
                    what,
                    id: call["id"].as_str().unwrap_or_default().to_string(),
                    at,
                });
            }
        }
    }
}

/// The characters of a text, or of the texts of a list of blocks.
fn chars(content: &Value) -> usize {
    match content {
        Value::String(text) => text.chars().count(),
        Value::Array(blocks) => blocks.iter().map(|block| chars(&block["text"])).sum(),
        _ => 0,
    }
}

impl Prompt {
    /// Replay one system message over what the agent had.
    fn take(&mut self, message: &Value) {
        self.loose += chars(&message["content"]);
        for (name, text) in message["sections"].as_object().into_iter().flatten() {
            if text.is_null() {
                self.sections.remove(name);
            } else {
                self.sections.insert(name.clone(), chars(text));
            }
        }
        let named = |list: &str| message[list].as_array().cloned().unwrap_or_default();
        for tool in named("toolsRemoved") {
            let name = tool["name"].as_str().or(tool.as_str());
            self.tools.retain(|(kept, _)| Some(kept.as_str()) != name);
        }
        for tool in named("toolsAdded") {
            let Some(name) = tool["name"].as_str() else {
                continue;
            };
            let size = tool.to_string().chars().count();
            match self.tools.iter_mut().find(|(kept, _)| kept == name) {
                Some(kept) => kept.1 = size,
                None => self.tools.push((name.to_string(), size)),
            }
        }
    }

    /// What it takes, by parts; none that takes nothing.
    pub fn parts(&self) -> Vec<Part> {
        let section = |name: &str| self.sections.get(name).copied().unwrap_or(0);
        let (skills, instructions) = (section("skills"), section("project_context"));
        let all: usize = self.sections.values().sum();
        [
            (PartKind::Tools, self.tools.iter().map(|tool| tool.1).sum()),
            (
                PartKind::GentleShell,
                self.loose + all - skills - instructions,
            ),
            (PartKind::Skills, skills),
            (PartKind::Instructions, instructions),
        ]
        .into_iter()
        .filter(|(_, chars)| *chars > 0)
        .map(|(kind, chars)| Part {
            kind,
            tokens: tokens(chars),
        })
        .collect()
    }

    /// How many tools `mine` picks and the tokens they take.
    pub fn share(&self, mine: impl Fn(&str) -> bool) -> (usize, usize) {
        let (count, chars) = self
            .tools
            .iter()
            .filter(|(name, _)| mine(name))
            .fold((0, 0), |(count, sum), (_, chars)| (count + 1, sum + chars));
        (count, tokens(chars))
    }
}

/// The context of a conversation that takes `used` tokens: the parts of its
/// prompt, and the conversation, which is what is left.
pub fn parts_of(prompt: &Prompt, used: usize) -> Vec<Part> {
    let mut parts = prompt.parts();
    let known: usize = parts.iter().map(|part| part.tokens).sum();
    parts.push(Part {
        kind: PartKind::Conversation,
        tokens: used.saturating_sub(known),
    });
    parts
}

/// The text of the prompt an agent was given: what its session file keeps,
/// without its tools, its list of skills and its instruction files, which the
/// screen shows on their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Told {
    loose: Vec<String>,
    sections: Vec<(String, String)>,
    /// Its tools, with what each says it does.
    pub tools: Vec<Tool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tool {
    pub name: String,
    pub description: String,
}

impl Told {
    /// Take the next line of the file.
    pub fn line(&mut self, line: &[u8]) {
        if !TELLS.is_match(line) {
            return;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let Some((again, message)) = system(&entry) else {
            return;
        };
        if again {
            *self = Self::default();
        }
        texts(&message["content"], &mut self.loose);
        for gone in message["toolsRemoved"].as_array().into_iter().flatten() {
            let name = gone["name"].as_str().or(gone.as_str());
            self.tools.retain(|tool| Some(tool.name.as_str()) != name);
        }
        for added in message["toolsAdded"].as_array().into_iter().flatten() {
            let text = |key: &str| added[key].as_str().unwrap_or_default().to_string();
            let tool = Tool {
                name: text("name"),
                description: text("description"),
            };
            match self.tools.iter_mut().find(|known| known.name == tool.name) {
                Some(known) => *known = tool,
                None => self.tools.push(tool),
            }
        }
        for (name, text) in message["sections"].as_object().into_iter().flatten() {
            let known = self.sections.iter().position(|(known, _)| known == name);
            match (text.as_str(), known) {
                (Some(text), Some(at)) => self.sections[at].1 = text.into(),
                (Some(text), None) => self.sections.push((name.clone(), text.into())),
                (None, Some(at)) => {
                    self.sections.remove(at);
                }
                (None, None) => {}
            }
        }
    }

    /// It as Markdown that shows every character it had. None when the file
    /// had no prompt.
    pub fn markdown(&self) -> Option<String> {
        let shown = |name: &str| !matches!(name, "skills" | "project_context");
        let sections = self.sections.iter().filter(|(name, _)| shown(name));
        let texts: Vec<String> = self
            .loose
            .iter()
            .chain(sections.map(|(_, text)| text))
            .map(|text| text.trim())
            .filter(|text| !text.is_empty())
            .map(with_tags)
            .collect();
        (!texts.is_empty()).then(|| texts.join("\n\n"))
    }
}

/// The texts of a message's content, those with something.
fn texts(content: &Value, found: &mut Vec<String>) {
    match content {
        Value::String(text) if !text.is_empty() => found.push(text.clone()),
        Value::Array(blocks) => blocks.iter().for_each(|block| texts(&block["text"], found)),
        _ => {}
    }
}

/// Markdown whose tags are read as text, not taken for HTML and left out:
/// those out of code get a `\`.
fn with_tags(text: &str) -> String {
    let mut fence: Option<&str> = None;
    let lines = text.split('\n').map(|line| {
        let start = line.trim_start();
        let mark = ["```", "~~~"]
            .into_iter()
            .find(|mark| start.starts_with(mark));
        if fence.is_some() || mark.is_some() {
            fence = match (fence, mark) {
                (None, mark) => mark,
                (open, mark) if open == mark => None,
                (open, _) => open,
            };
            return line.to_string();
        }
        let pieces = line.split('`').enumerate().map(|(at, piece)| {
            if at % 2 == 0 {
                piece.replace('<', "\\<")
            } else {
                piece.to_string()
            }
        });
        pieces.collect::<Vec<_>>().join("`")
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scan(lines: &[Value]) -> Scan {
        let mut scan = Scan::default();
        for line in lines {
            scan.line(line.to_string().as_bytes());
        }
        scan
    }

    fn system(message: Value) -> Value {
        let mut message = message;
        message["role"] = json!("system");
        json!({"type": "message", "id": "s", "message": message})
    }

    fn tool(name: &str, chars: usize) -> Value {
        let empty = json!({"name": name, "description": ""}).to_string().len();
        json!({"name": name, "description": "x".repeat(chars - empty)})
    }

    fn part(kind: PartKind, tokens: usize) -> Part {
        Part { kind, tokens }
    }

    #[test]
    fn the_prompt_is_the_last_word_on_each_section_and_tool() {
        let read = scan(&[
            json!({"type": "session", "cwd": "/w/app"}),
            system(json!({
                "content": "", "sections": {
                    "preamble": "p".repeat(40), "addendum": "a".repeat(400),
                    "skills": "s".repeat(80), "project_context": "c".repeat(120),
                },
                "toolsAdded": [tool("read", 100), tool("mcp__docs__find", 200), tool("old", 60)],
            })),
            system(json!({
                "content": "", "sections": {"addendum": "a".repeat(360), "skills": null},
                "toolsAdded": [tool("read", 140)], "toolsRemoved": [{"name": "old"}],
            })),
        ]);
        assert_eq!(read.cwd, "/w/app");
        let prompt = read.prompt.unwrap();
        assert_eq!(
            prompt.parts(),
            [
                part(PartKind::Tools, 85),
                part(PartKind::GentleShell, 100),
                part(PartKind::Instructions, 30),
            ]
        );
        assert_eq!(
            prompt.share(|name| name.starts_with("mcp__docs__")),
            (1, 50)
        );
        assert_eq!(
            parts_of(&prompt, 1_000).last(),
            Some(&part(PartKind::Conversation, 785))
        );
        // The estimate can go over what the agent told.
        assert_eq!(
            parts_of(&prompt, 10).last(),
            Some(&part(PartKind::Conversation, 0))
        );
    }

    #[test]
    fn what_an_agent_was_told_is_its_last_prompt() {
        let told = |lines: &[Value]| {
            let mut told = Told::default();
            for line in lines {
                told.line(line.to_string().as_bytes());
            }
            told.markdown()
        };
        assert_eq!(told(&[json!({"type": "session", "cwd": "/w"})]), None);
        let first = system(json!({"content": "Loose.", "sections": {
            "preamble": "You are Pi.", "rules": "<rules>\n- Be kind to `<b>` & <i>\n</rules>",
            "skills": "<skills>no</skills>", "project_context": "not this", "cwd": "old",
        }, "toolsAdded": [tool("secret_tool", 100)]}));
        let second = system(json!({"content": "", "sections": {"cwd": "/w", "preamble": null}}));
        assert_eq!(
            told(&[first.clone(), second]).unwrap(),
            "Loose.\n\n\\<rules>\n- Be kind to `<b>` & \\<i>\n\\</rules>\n\n/w"
        );
        // What is in a fence is code already.
        let fenced = "```html\n<p>a</p>\n```\n<p>";
        assert_eq!(
            told(&[
                first,
                json!({"type": "compaction", "systemMessage": {
                    "role": "system", "content": "", "sections": {"docs": fenced}}}),
            ])
            .unwrap(),
            "```html\n<p>a</p>\n```\n\\<p>"
        );
    }

    #[test]
    fn the_tools_an_agent_was_told_of_say_what_they_do() {
        let tool = |name: &str, does: &str| json!({"name": name, "description": does});
        let mut told = Told::default();
        for line in [
            system(json!({"content": "", "toolsAdded": [
                tool("read", "Reads"), tool("old", "Old"), json!({"name": "bare"})]})),
            system(
                json!({"content": "", "toolsAdded": [tool("read", "Reads well")],
                "toolsRemoved": [{"name": "old"}]}),
            ),
        ] {
            told.line(line.to_string().as_bytes());
        }
        let tools = told.tools.iter();
        let tools: Vec<_> = tools
            .map(|tool| (tool.name.as_str(), tool.description.as_str()))
            .collect();
        assert_eq!(tools, [("read", "Reads well"), ("bare", "")]);
    }

    #[test]
    fn a_compaction_starts_the_prompt_again() {
        let read = scan(&[
            system(
                json!({"content": "", "sections": {"gone": "g".repeat(400)}, "toolsAdded": [tool("gone", 400)]}),
            ),
            json!({"type": "compaction", "id": "c", "systemMessage": {
                "role": "system", "content": "", "sections": {"preamble": "p".repeat(40)},
                "toolsAdded": [tool("read", 100)],
            }}),
            // An older one, without its prompt, changes nothing.
            json!({"type": "compaction", "id": "d", "summary": "systemMessage"}),
        ]);
        assert_eq!(
            read.prompt.unwrap().parts(),
            [part(PartKind::Tools, 25), part(PartKind::GentleShell, 10)]
        );
    }

    #[test]
    fn uses_are_the_calls_that_were_made() {
        let read = scan(&[
            json!({"type": "message", "id": "e1", "message": {"role": "assistant", "timestamp": 5, "content": [
                {"type": "text", "text": "I'll read /s/pdf/SKILL.md with mcp__docs__find"},
                {"type": "toolCall", "id": "c1", "name": "read", "arguments": {"path": "/s/pdf/SKILL.md"}},
                {"type": "toolCall", "id": "c2", "name": "read", "arguments": {"path": "/s/notes.md"}},
                {"type": "toolCall", "id": "c3", "name": "bash", "arguments": {"command": "cat /s/pdf/SKILL.md"}},
                {"type": "toolCall", "id": "c4", "name": "mcp__docs__find", "arguments": {}},
            ]}}),
            json!({"type": "message", "id": "e2", "timestamp": "1970-01-01T00:00:00.007Z", "message": {
                "role": "toolResult", "toolName": "codemode", "content": [],
                "nestedCalls": {"complete": true, "calls": [
                    {"id": "n1", "name": "mcp__docs__get", "status": "ok"},
                    {"id": "n2", "name": "read", "arguments": {"path": "~/s/SKILL.md"}, "status": "ok"},
                ]},
            }}),
            json!({"type": "message", "id": "e3", "message": {"role": "user", "timestamp": 9, "content": [
                {"type": "text", "text": "<skill name=\"pdf\" location=\"/s/pdf/SKILL.md\">\nbody\n</skill>\n\ngo"},
            ]}}),
            json!({"type": "message", "id": "e4", "message": {"role": "user",
                "content": "what does <skill name=\"pdf\" location=\"/s\"> mean?"}}),
        ]);
        let seen = |what: Used, id: &str, at: i64| Seen {
            what,
            id: id.into(),
            at: Some(at),
        };
        assert_eq!(
            read.seen,
            [
                seen(Used::Read("/s/pdf/SKILL.md".into()), "c1", 5),
                seen(Used::Tool("mcp__docs__find".into()), "c4", 5),
                seen(Used::Tool("mcp__docs__get".into()), "n1", 7),
                seen(Used::Read("~/s/SKILL.md".into()), "n2", 7),
                seen(
                    Used::Started {
                        name: "pdf".into(),
                        path: "/s/pdf/SKILL.md".into()
                    },
                    "e3",
                    9
                ),
            ]
        );
    }

    #[test]
    fn a_broken_line_is_passed_over() {
        let mut scan = Scan::default();
        scan.line(b"{\"role\":\"system\"");
        scan.line(b"\xff\xfe SKILL.md");
        assert_eq!(scan, Scan::default());
    }
}
