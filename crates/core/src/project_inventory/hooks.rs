//! At which moments an extension acts: the `pi.on("<event>", …)` in its code,
//! which is read and never run. The object Pi gives it is followed wherever it
//! goes, whatever it is called there: other names, functions, classes and
//! files of the same folder. Where it goes on into something that can't be
//! told, that is said ([`Unread`]) and nothing is guessed.

use std::path::Path;

mod follow;
mod source;
#[cfg(test)]
mod tests;
mod tokens;

pub use follow::Reader;

/// Pi's events, in the order they happen in a conversation: its start, a
/// message until its answer ends, then what happens only at times, its end.
/// From `docs/extensions.md` ("Lifecycle Overview") and the `on` of
/// `ExtensionAPI` of Pi 1.11.
pub const EVENTS: [&str; 41] = [
    "project_trust",
    "session_start",
    "resources_discover",
    "mcp_servers_change",
    "input",
    "before_agent_start",
    "agent_start",
    "turn_start",
    "context",
    "context_with_system",
    "before_provider_headers",
    "before_provider_request",
    "after_provider_response",
    "provider_stream_event",
    "message_start",
    "message_update",
    "message_end",
    "tool_execution_start",
    "tool_call",
    "tool_execution_update",
    "tool_result",
    "tool_execution_end",
    "turn_end",
    "agent_end",
    "agent_before_settle",
    "agent_settled",
    "user_bash",
    "ui_prompt_start",
    "ui_prompt_end",
    "thinking_level_select",
    "model_select",
    "session_info_changed",
    "cache_warming_decision",
    "session_before_compact",
    "session_compact",
    "session_compact_failed",
    "session_before_tree",
    "session_tree",
    "session_before_switch",
    "session_before_fork",
    "session_shutdown",
];

/// Where `event` goes among the others; one that isn't Pi's, after them.
pub fn order(event: &str) -> usize {
    let known = EVENTS.iter().position(|known| *known == event);
    known.unwrap_or(EVENTS.len())
}

/// Why it isn't known whether an extension acts at more moments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Unread {
    /// It asks for them in a way that can't be told from the text.
    Written,
    /// It leaves it to code that isn't in its folder.
    Elsewhere,
    /// Its code is packed, not as someone wrote it.
    Minified,
    /// Its code goes over what is read of one.
    TooLarge,
    /// One of its files isn't there, or can't be read.
    Unreadable,
}

/// What the code of an extension says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hooks {
    /// Its events in the order they happen, each one once.
    pub events: Vec<String>,
    /// Why there may be more; empty when these are all.
    pub unread: Vec<Unread>,
}

/// One extension, with its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extension {
    pub name: String,
    pub hooks: Hooks,
}

/// The extensions of one item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Acts {
    /// Those that are loaded.
    pub loaded: Vec<Extension>,
    /// The names of those that the settings leave out.
    pub off: Vec<String>,
}

/// What there is at a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Code {
    Is(String),
    /// No file.
    None,
    /// A link takes it out of the folder.
    Elsewhere,
    TooLarge,
    Unreadable,
}

/// What `text`, an extension of one file, says.
pub fn hooks(text: &str) -> Hooks {
    let entry = Path::new("/extension/index.ts");
    let mut reader = Reader::new(Path::new("/extension"), |path| match path == entry {
        true => Code::Is(text.to_string()),
        false => Code::None,
    });
    reader.extension(entry)
}
