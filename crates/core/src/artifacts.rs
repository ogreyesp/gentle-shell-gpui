//! What a project's library keeps of a surface or a table of a conversation,
//! so that it can be looked at without it: a copy, which goes only from the
//! conversation to here.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The version of what is written.
pub const SCHEMA: u32 = 1;

/// What the kind of a table of an answer is called; the others are the
/// surfaces' own names.
pub const TABLE: &str = "answer-table";
/// And of a Mermaid diagram of an answer.
pub const MERMAID: &str = "mermaid";

/// What the id of a table of an answer starts with; the rest is made of its
/// CSV. (A diagram's is the one its surface has, `app:mermaid:…`.)
pub const TABLE_ID: &str = "app:table:";

/// The most a record takes on disk.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// The longest title made of a table's columns.
const TITLE_CHARS: usize = 60;

/// The id of the table of an answer that is `csv`: the same rows are the same
/// one. It is saved, so it never changes from a build to another.
pub fn table_id(csv: &str) -> String {
    // FNV-1a: the standard library's hasher may change with the compiler.
    let hash = csv.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{TABLE_ID}{hash:016x}")
}

/// What a table is called: its columns, as many as fit.
pub fn table_title(columns: &[String]) -> String {
    let words = |name: &String| name.split_whitespace().collect::<Vec<_>>().join(" ");
    let names = columns.iter().map(words).filter(|name| !name.is_empty());
    crate::text::first_line(&names.collect::<Vec<_>>().join(" · "), TITLE_CHARS)
}

/// One of the library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artifact {
    pub schema: u32,
    /// Its surface's id, or one made of what it holds.
    pub id: String,
    pub kind: String,
    pub title: String,
    /// The surface's version it has.
    pub version: u64,
    /// As its conversation shows it: what the agent wrote, with the user's
    /// changes that weren't sent and the conversation keeps. A table of an
    /// answer is its CSV, a Mermaid diagram its source.
    pub spec: Value,
    /// Whether there are such changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsent: Option<Unsent>,
    /// The project's folder.
    pub folder: PathBuf,
    /// Its conversation's file, while it had one here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<PathBuf>,
    /// The machine that has that file, when it isn't this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<Machine>,
    /// The conversation's title, for when it isn't there any more.
    #[serde(default)]
    pub conversation: String,
    /// Seconds since 1970.
    pub created: u64,
    pub updated: u64,
}

/// Where the changes the user didn't send are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Unsent {
    /// In what is kept.
    Here,
    /// Only in the conversation: with them it is over [`MAX_BYTES`].
    LeftOut,
}

/// Another machine, by its key, and what the user called it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub key: String,
    pub name: String,
}

/// Which one it is: a conversation keeps its file's name when it moves.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub folder: PathBuf,
    /// The name of its conversation's file; empty without one.
    pub file: String,
    pub id: String,
}

impl Artifact {
    pub fn key(&self) -> Key {
        let file = self.session.as_deref().and_then(|file| file.file_name());
        Key {
            folder: self.folder.clone(),
            file: file.map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            id: self.id.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_named_by_its_rows() {
        let id = table_id("a,b\n1,2\n");
        // FNV-1a, 64 bits: written in the records.
        assert_eq!(id, "app:table:6c1480fd529a9f01");
        assert_eq!(id, table_id("a,b\n1,2\n"));
        assert_ne!(id, table_id("a,b\n1,3\n"));
    }

    #[test]
    fn a_table_is_called_as_its_columns() {
        let columns = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(
            table_title(&columns(&["Test", " ", "Fails\nnow"])),
            "Test · Fails now"
        );
        assert_eq!(table_title(&columns(&["", ""])), "");
        let long = table_title(&columns(&["name"; 40]));
        assert_eq!(long.chars().count(), 61, "{long}");
        assert!(long.starts_with("name · name") && long.ends_with('…'));
    }

    #[test]
    fn a_conversation_that_moves_keeps_its_records() {
        let artifact = |session: Option<&str>| Artifact {
            schema: SCHEMA,
            id: "plan".into(),
            kind: "kanban".into(),
            title: String::new(),
            version: 1,
            spec: Value::Null,
            unsent: None,
            folder: "/w".into(),
            session: session.map(Into::into),
            machine: None,
            conversation: String::new(),
            created: 0,
            updated: 0,
        };
        let key = artifact(Some("/a/one.jsonl")).key();
        assert_eq!(key.file, "one.jsonl");
        assert_eq!(key, artifact(Some("/b/one.jsonl")).key());
        assert_eq!(artifact(None).key().file, "");
    }

    /// How it is written, which another version of the app reads.
    #[test]
    fn a_record_says_whether_there_are_changes_not_sent() {
        let mut record = serde_json::json!({"schema": 1, "id": "plan", "kind": "kanban",
            "title": "Plan", "version": 1, "spec": {}, "folder": "/w", "created": 1, "updated": 1});
        let read = |record: &Value| serde_json::from_value::<Artifact>(record.clone()).unwrap();
        assert_eq!(read(&record).unsent, None);
        for (text, unsent) in [("here", Unsent::Here), ("left-out", Unsent::LeftOut)] {
            record["unsent"] = text.into();
            assert_eq!(read(&record).unsent, Some(unsent));
            assert_eq!(serde_json::to_value(read(&record)).unwrap()["unsent"], text);
        }
    }
}
