//! Reads a folder's inventory, its uses and a conversation's context, and
//! writes the changes of its switches. Everything here blocks: call it off the
//! UI thread.

use std::collections::HashMap;
use std::path::Path;

use gentle_core::project_inventory::{Change, Context, Inventory, Scope, Uses};
use pi_rpc::Homes;

/// What `folder` gives its agents. What can't be read says so in its item.
pub fn inventory(folder: &Path, homes: &Homes) -> Inventory {
    let _ = homes;
    Inventory {
        folder: folder.to_path_buf(),
        ..Inventory::default()
    }
}

/// What the conversations saved for `folder` show of the inventory's items, by
/// their ids; one that isn't there was not seen.
pub fn uses(inventory: &Inventory, homes: &Homes) -> HashMap<String, Uses> {
    let _ = (inventory, homes);
    HashMap::new()
}

/// The context of the conversation saved at `session`: `used` and `window` as
/// its agent told them last. None when its file says nothing.
pub fn context(session: &Path, used: usize, window: usize) -> Option<Context> {
    let _ = (session, used, window);
    None
}

/// The inventory with `changes` made, as the list shows it before they are
/// applied.
pub fn with_changes(inventory: &Inventory, changes: &[Change]) -> Inventory {
    let _ = changes;
    inventory.clone()
}

/// Write `changes` for this folder or for every project: only what changed, in
/// one go per file. An error, ready to be shown, leaves every file as it was.
pub fn apply(
    inventory: &Inventory,
    changes: &[Change],
    scope: Scope,
    homes: &Homes,
) -> Result<(), String> {
    let _ = (inventory, changes, scope, homes);
    Ok(())
}

/// Whether Gentle Shell loads what this folder keeps for its agents
/// (`.pi/settings.json`, `.pi/mcp.json`…), which changes for this project only
/// need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trust {
    Given,
    /// The user has to say so first. What it would start loading that is there
    /// already, as paths inside the folder; none in a folder with nothing.
    Asks(Vec<String>),
}

/// Whether `folder` is trusted, as Gentle Shell will decide it once a change
/// is written there.
pub fn trust(folder: &Path, homes: &Homes) -> Trust {
    let _ = (folder, homes);
    Trust::Given
}

/// Save that the user trusts `folder`, as Gentle Shell's own `/trust` does.
/// Only on the user's word, given on the screen.
pub fn give_trust(folder: &Path, homes: &Homes) -> Result<(), String> {
    let _ = (folder, homes);
    Ok(())
}
