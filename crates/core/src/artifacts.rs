//! What a project's library keeps of a surface or a table of a conversation,
//! so that it can be opened without it.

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
    /// As the agent wrote it, without the user's edits. A table of an answer
    /// is its CSV, a Mermaid diagram its source.
    pub spec: Value,
    /// The user's edits, once its conversation can't keep them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edits: Option<Value>,
    /// The project's folder.
    pub folder: PathBuf,
    /// Its conversation's file, while it had one here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<PathBuf>,
    /// The conversation's title, for when it isn't there any more.
    #[serde(default)]
    pub conversation: String,
    /// Seconds since 1970.
    pub created: u64,
    pub updated: u64,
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
