//! What the panel of one item shows beyond its row: its file, a package's
//! version and what it brings, a server's tools and what of its entry holds no
//! key (`gentle_core::project_inventory::config`).

use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};

use gentle_core::project_inventory::config::{self, Config};
use gentle_core::project_inventory::conversation::Tool;
use gentle_core::project_inventory::reasons::Cause;
use gentle_core::project_inventory::{Inventory, Item, Kind, Origin, mcp, skills};

use super::place::{self, Place};
use super::{folders, sessions};

/// The largest text shown: a long prompt fits several times.
pub(super) const LARGEST: u64 = 256 * 1024;

/// What there is to read of an item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Text {
    /// It isn't something to read here.
    #[default]
    None,
    Is(String),
    /// Its file isn't there.
    Missing,
    /// It takes this many bytes, over the limit.
    TooBig(u64),
    Unreadable(Cause),
    /// No saved conversation of the folder has it.
    NotSeen,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    pub text: Text,
    /// Its path is a file that can be opened.
    pub file: bool,
    /// When a skill says it is for.
    pub description: Option<String>,
    /// What can be shown of a server's entry, and its tools as the last
    /// conversation that had them was told; `None` when none was.
    pub config: Option<Config>,
    pub tools: Option<Vec<Tool>>,
    pub version: Option<String>,
    /// The skills and the extensions a package brings, by name.
    pub skills: Vec<String>,
    pub extensions: Vec<String>,
}

pub(super) fn details(place: &Place, inventory: &Inventory, id: &str) -> Details {
    let Some(item) = inventory.items.iter().find(|item| item.id == id) else {
        return Details::default();
    };
    match (item.kind, &item.path) {
        (Kind::Mcp, Some(path)) => Details {
            file: path.is_file(),
            config: entry(path, &item.name),
            tools: sessions::tools(place, &mcp::tool_prefix(&item.name)),
            ..Default::default()
        },
        (Kind::Instructions, _) if item.origin == Origin::GentleShell => Details {
            text: sessions::instructions(place).map_or(Text::NotSeen, |told| {
                match told.len() as u64 {
                    size if size > LARGEST => Text::TooBig(size),
                    _ => Text::Is(told),
                }
            }),
            ..Default::default()
        },
        (Kind::Skill, Some(path)) => skill(path),
        (Kind::Instructions, Some(path)) => Details {
            text: read(path),
            file: path.is_file(),
            ..Default::default()
        },
        // An extension on its own.
        (Kind::Package, Some(path)) if path.is_file() => Details {
            file: true,
            ..Default::default()
        },
        (Kind::Package, Some(root)) => package(inventory, root),
        (Kind::Package, None) if item.origin == Origin::App => Details {
            version: Some(env!("CARGO_PKG_VERSION").into()),
            ..Default::default()
        },
        (_, None) => Details::default(),
    }
}

/// What can be shown of the entry of `server` in the `mcp.json` at `path`.
fn entry(path: &Path, server: &str) -> Option<Config> {
    let (_, file) = place::read(path).ok()??;
    config::config(file.value()["mcpServers"].get(server)?)
}

/// A skill's text without its header, whose description goes on its own.
fn skill(path: &Path) -> Details {
    let mut details = Details {
        text: read(path),
        file: path.is_file(),
        ..Default::default()
    };
    if let Text::Is(text) = &mut details.text
        && let Ok(Some(meta)) = skills::read(text, true, "")
    {
        details.description = Some(meta.description.trim().to_string());
        *text = skills::body(text).to_string();
    }
    details
}

fn read(path: &Path) -> Text {
    let open = || -> std::io::Result<Text> {
        let meta = std::fs::metadata(path)?;
        if !meta.is_file() {
            return Ok(Text::Missing);
        }
        let mut bytes = Vec::new();
        // One more than the limit: it may have grown since.
        let file = std::fs::File::open(path)?;
        file.take(LARGEST + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LARGEST {
            return Ok(Text::TooBig(meta.len().max(LARGEST + 1)));
        }
        let text = String::from_utf8_lossy(&bytes);
        Ok(Text::Is(text.trim_start_matches('\u{feff}').to_string()))
    };
    open().unwrap_or_else(|error| match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Text::Missing,
        kind => Text::Unreadable(kind.into()),
    })
}

fn package(inventory: &Inventory, root: &Path) -> Details {
    let version = folders::manifest(root)["version"].as_str().map(Into::into);
    let mine = |item: &&Item| {
        let within = |path: &PathBuf| path.starts_with(root);
        item.kind == Kind::Skill && item.path.as_ref().is_some_and(within)
    };
    let skills = inventory.items.iter().filter(mine);
    let mut extensions: Vec<String> = folders::extensions(root)
        .into_iter()
        // A folder it declares holds one each.
        .flat_map(|path| folders::extensions(&path))
        .map(|path| folders::extension_name(&path))
        .collect();
    extensions.dedup();
    Details {
        version,
        skills: skills.map(|item| item.name.clone()).collect(),
        extensions,
        ..Default::default()
    }
}
