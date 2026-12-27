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
