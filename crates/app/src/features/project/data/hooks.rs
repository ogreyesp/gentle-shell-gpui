//! At which moments the extensions of a folder act: the ones Pi loads, found
//! as it does, and what their code says of each
//! (`gentle_core::project_inventory::hooks`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gentle_core::project_inventory::hooks::{Acts, Code, Extension, Reader};
use gentle_core::project_inventory::patterns::{self, Rule, Target};
use gentle_core::project_inventory::{Inventory, Item, Kind, State};
use serde_json::Value;

use super::folders;
use super::listing::{self, APP, SHELL};
use super::place::{Place, real};
use super::trusting;

/// The largest file of an extension that is read: a whole package packed in
/// one takes over a megabyte.
pub(super) const LARGEST: u64 = 2 * 1024 * 1024;

/// By the items' ids. `app` are the files of this app's own.
pub(super) fn hooks(
    place: &Place,
    inventory: &Inventory,
    app: &[PathBuf],
) -> HashMap<String, Acts> {
    let settings = |project| listing::layer(&place.file("settings.json", project), "").value;
    let user = settings(false);
    let project = match trusting::trusted(place) {
        true => settings(true),
        false => Value::Null,
    };
    let mut packages: HashMap<String, (PathBuf, Vec<(PathBuf, bool)>)> = HashMap::new();
    let found = listing::packages(place, &user, Some(&project));
    for package in found.iter().filter(|package| !package.is_change()) {
        let changes = found
            .iter()
            .filter(|change| change.is_change() && change.id(place) == package.id(place));
        let changes: Vec<&Value> = changes.map(|change| &change.entry).collect();
        let files = chosen(&package.root, &package.entry, &changes, &place.home_text());
        packages.insert(package.id(place), (package.root.clone(), files));
    }
    let shell = listing::shell_package(place, &user);
    let mut acts = HashMap::new();
    for item in &inventory.items {
        let (root, files) = if item.kind != Kind::Package {
            continue;
        } else if item.id == listing::built_in_id(APP) {
            let root = app.first().and_then(|file| file.parent());
            let files = app.iter().map(|file| (file.clone(), true)).collect();
            (root.unwrap_or(Path::new("")).to_path_buf(), files)
        } else if item.id == listing::built_in_id(SHELL) {
            let Some(shell) = shell.clone() else { continue };
            let files = folders::package_extensions(&shell, false);
            (shell, files.into_iter().map(|file| (file, true)).collect())
        } else if let Some(package) = packages.remove(&item.id) {
            package
        } else if let Some(alone) = alone(item) {
            alone
        } else {
            continue;
        };
        if !files.is_empty() {
            acts.insert(item.id.clone(), read(&root, files));
        }
    }
    acts
}

/// The extensions of the package at `root` and whether each one is loaded:
/// what its `entry` of the settings says, and then the project's `changes`.
fn chosen(root: &Path, entry: &Value, changes: &[&Value], home: &str) -> Vec<(PathBuf, bool)> {
    let list = |entry: &Value| listing::texts(&entry["extensions"]);
    let own = list(entry);
    folders::package_extensions(root, entry.is_object())
        .into_iter()
        .map(|file| {
            let target = Target::new(&file, root);
            let state = |rule, list: Option<&[String]>| patterns::state(rule, &target, list, home);
            let changed = changes
                .iter()
                .find_map(|change| state(Rule::Delta, list(change).as_deref()));
            let on = changed.or(state(Rule::Package, own.as_deref())) == Some(true);
            (file, on)
        })
        .collect()
}

/// An extension of no package, and the folder its files are in: the one that
/// has its `package.json`, or its own.
fn alone(item: &Item) -> Option<(PathBuf, Vec<(PathBuf, bool)>)> {
    let file = item.path.clone().filter(|file| file.is_file())?;
    let own = file.parent()?;
    let root = own
        .ancestors()
        .take_while(|folder| folder.file_name().is_some_and(|name| name != "extensions"))
        .find(|folder| folder.join("package.json").is_file());
    let root = root.unwrap_or(own).to_path_buf();
    Some((root, vec![(file, item.state == State::On)]))
}

fn read(root: &Path, files: Vec<(PathBuf, bool)>) -> Acts {
    let inside = real(root);
    let mut reader = Reader::new(root, |path| code(path, &inside));
    let mut acts = Acts::default();
    for (file, on) in files {
        let name = folders::extension_name(&file);
        if on {
            let hooks = reader.extension(&file);
            acts.loaded.push(Extension { name, hooks });
        } else {
            acts.off.push(name);
        }
    }
    acts
}

/// What the file at `path` has, when it is `inside`.
fn code(path: &Path, inside: &Path) -> Code {
    let Some(file) = std::fs::metadata(path).ok().filter(|file| file.is_file()) else {
        return Code::None;
    };
    if !real(path).starts_with(inside) {
        return Code::Elsewhere;
    }
    if file.len() > LARGEST {
        return Code::TooLarge;
    }
    let bytes = std::fs::read(path).ok();
    match bytes.and_then(|bytes| String::from_utf8(bytes).ok()) {
        Some(text) => Code::Is(text),
        None => Code::Unreadable,
    }
}
