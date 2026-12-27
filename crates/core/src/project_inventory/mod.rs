//! What a folder gives its agents (skills, MCP servers, packages and
//! instruction files): where each thing comes from, what it takes of the
//! context and what turning it off changes. Reading the files is the app's
//! (`features/project`); the rules are here.
//!
//! Tokens are estimates: four characters of the text that is loaded are one.

use std::path::PathBuf;

pub mod changes;
pub mod config;
pub mod conversation;
pub mod hooks;
pub mod json_edit;
pub mod mcp;
pub mod patterns;
pub mod reasons;
pub mod skills;
pub mod sources;
pub mod trust;

/// The tokens `chars` characters are taken for.
pub fn tokens(chars: usize) -> usize {
    (chars + 2) / 4
}

/// The kinds of the list, in the order of its filters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Skill,
    Mcp,
    Package,
    Instructions,
}

/// Who put it there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The user's, for every project.
    User,
    /// Kept in the project.
    Project,
    /// A package of the user's or the project's, by its name.
    Package(String),
    /// Gentle Shell's own.
    GentleShell,
    /// This app's.
    App,
}

/// Whether it is loaded now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    On,
    Off,
    /// Another of the same name is loaded instead, from this file.
    Shadowed(PathBuf),
    /// It is on and can't be loaded, and why.
    Failed(reasons::Problem),
    /// An MCP server known to answer now.
    Connected,
}

/// Why its switch isn't there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fixed {
    /// It comes with Gentle Shell or with the app.
    BuiltIn,
    /// Nothing of its kind is turned off here yet.
    Kind,
    /// The project isn't trusted, so its files aren't loaded.
    Untrusted,
}

/// One row.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Stable between two readings of the same folder.
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub origin: Origin,
    /// Its file or folder, when it has one.
    pub path: Option<PathBuf>,
    /// The settings file that names it, for a package or an extension.
    pub settings: Option<PathBuf>,
    /// Tokens it takes in every conversation; none while it is off or
    /// shadowed (`would_take` says what it would).
    pub always: usize,
    pub would_take: usize,
    /// Tokens it adds when an agent reads it.
    pub on_use: Option<usize>,
    /// Another item that looks like the same thing, by its id.
    pub twin: Option<String>,
    pub state: State,
    pub fixed: Option<Fixed>,
    /// What it brings, in numbers: tools, skills, commands.
    pub brings: Brings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Brings {
    pub tools: Option<usize>,
    pub skills: usize,
}

/// A piece of the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PartKind {
    Tools,
    GentleShell,
    Skills,
    Instructions,
    Conversation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub kind: PartKind,
    pub tokens: usize,
}

/// A folder's inventory, items in no order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inventory {
    pub folder: PathBuf,
    pub items: Vec<Item>,
    /// What every conversation of the folder starts with.
    pub parts: Vec<Part>,
    /// The parts were measured in a conversation of this folder, not guessed
    /// from its files.
    pub measured: bool,
}

/// What the saved conversations of the folder show of one item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Uses {
    pub times: usize,
    /// Milliseconds since the epoch.
    pub last: Option<i64>,
}

/// One conversation's context.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Context {
    pub used: usize,
    pub window: usize,
    pub parts: Vec<Part>,
}

/// A switch moved and not applied yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub id: String,
    pub on: bool,
}

/// Which of the user's files a change goes to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Project,
    Everywhere,
}
