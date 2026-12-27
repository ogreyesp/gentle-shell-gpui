//! Reads a folder's inventory, its uses and a conversation's context, and
//! writes the changes of its switches. Everything here blocks: call it off the
//! UI thread.

mod details;
mod folders;
mod hooks;
mod listing;
mod place;
mod sessions;
#[cfg(test)]
mod tests;
mod trusting;
mod write;

use std::collections::HashMap;
use std::path::Path;

use gentle_core::project_inventory::hooks::Acts;
use gentle_core::project_inventory::reasons::Refusal;
use gentle_core::project_inventory::{Change, Context, Inventory, Scope, Uses, changes};
use pi_rpc::Homes;

pub use details::{Details, Text};
use place::Place;

/// Whether what is written in a folder will be read by its agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trust {
    Given,
    /// Someone has to say so first. What the folder already keeps that Pi
    /// would then load: by its path in the folder, or whole when it is above.
    Asks(Vec<String>),
}

/// What `folder` gives its agents. What can't be read says so in its item.
/// The skills come in Pi's order, which [`with_changes`] counts on.
pub fn inventory(folder: &Path, homes: &Homes) -> Inventory {
    listing::inventory(&Place::here(folder, homes), folder)
}

/// What the conversations saved for `folder` show of the inventory's items, by
/// their ids; one that isn't there was not seen.
pub fn uses(inventory: &Inventory, homes: &Homes) -> HashMap<String, Uses> {
    sessions::uses(&Place::here(&inventory.folder, homes), inventory)
}

/// At which moments the extensions of the inventory's items act, by the items'
/// ids, as their code says without running it. An item with none isn't there.
pub fn hooks(inventory: &Inventory, homes: &Homes) -> HashMap<String, Acts> {
    let place = Place::here(&inventory.folder, homes);
    hooks::hooks(
        &place,
        inventory,
        &pi_rpc::LaunchOptions::current().extensions,
    )
}

/// The context of the conversation saved at `session`: `used` and `window` as
/// its agent told them last. None when its file says nothing.
pub fn context(session: &Path, used: usize, window: usize) -> Option<Context> {
    sessions::context(session, used, window)
}

/// What the panel of the item `id` shows beyond its row.
pub fn details(inventory: &Inventory, id: &str, homes: &Homes) -> Details {
    details::details(&Place::here(&inventory.folder, homes), inventory, id)
}

/// The inventory with `changes` made, as the list shows it before they are
/// applied.
pub fn with_changes(inventory: &Inventory, changes: &[Change]) -> Inventory {
    changes::with_changes(inventory, changes)
}

/// Write `changes` for this folder or for every project: only what changed, in
/// one go per file. An error leaves every file as it was.
pub fn apply(
    inventory: &Inventory,
    changes: &[Change],
    scope: Scope,
    homes: &Homes,
) -> Result<(), Refusal> {
    write::apply(&Place::here(&inventory.folder, homes), changes, scope)
}

/// What Pi will decide for `folder` once a change is written there. An agent
/// of this app can't be asked: without a saved yes, nor `always` in the user's
/// settings, Pi leaves out what the folder keeps.
pub fn trust(folder: &Path, homes: &Homes) -> Trust {
    trusting::trust(&Place::here(folder, homes))
}

/// Save that `folder` is trusted, as Pi's `/trust` does. Only on the user's
/// word.
pub fn give_trust(folder: &Path, homes: &Homes) -> Result<(), Refusal> {
    trusting::give(&Place::here(folder, homes))
}
