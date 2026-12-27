//! Why something of a folder isn't loaded, and why a change wasn't applied.
//! They name files, fields and servers, never what a file holds, so they can
//! be shown; the screen puts them in words.

use std::io::ErrorKind;

/// Why Pi doesn't load an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The file isn't JSON.
    NotJson(String),
    Unreadable(String, Cause),
    /// A skill with no description.
    NoDescription,
    /// A skill whose header isn't YAML.
    BadHeader,
    /// A package that isn't where Pi keeps them.
    NotInstalled,
    /// An MCP server's entry.
    Server(ServerProblem),
}

/// Why Pi refuses the entry of an MCP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerProblem {
    /// The project only changes one of the user's, who has none.
    OnlyChanges,
    /// The other server takes the same tool names.
    NameTaken(String),
    /// A project's entry that asks for one of the user's sign-ins.
    ProjectAuth,
    BadName,
    NotObject,
    Field(Field),
    Sse,
    NoConnection,
}

/// A field that isn't what Pi expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Enabled,
    Description,
    Timeout,
    Url,
    Headers,
    Args,
    Env,
    Cwd,
}

/// Why nothing was applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    NotJson(String),
    Unreadable(String, Cause),
    /// `key` of the file has another shape than the one Pi reads.
    Unexpected {
        file: String,
        key: &'static str,
    },
    /// The file has something Pi doesn't read.
    Unknown(String),
    /// What was switched isn't there any more.
    Gone,
    Untrusted,
    /// A skill of Gentle Shell's.
    BuiltIn,
    /// Something else in the settings decides on this item.
    Overruled(String),
    /// The folder is trusted now, and the change failed.
    OnlyTrusted(Box<Refusal>),
    /// The file changed since it was read.
    Changed(String),
    Unwritable(String, Cause),
    /// `left` were written before `file` failed and couldn't go back.
    NotPutBack {
        file: String,
        cause: Cause,
        left: Vec<String>,
    },
}

/// What the system said of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Denied,
    Full,
    InUse,
    Other,
}

impl From<ErrorKind> for Cause {
    fn from(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => Self::Denied,
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Self::Full,
            ErrorKind::ResourceBusy | ErrorKind::ExecutableFileBusy | ErrorKind::WouldBlock => {
                Self::InUse
            }
            _ => Self::Other,
        }
    }
}
