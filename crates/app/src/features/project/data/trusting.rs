//! Whether Pi reads what a folder keeps, by its own rules
//! (`trust-manager.js`, `project-trust.js`). Agents of this app run with no
//! terminal, where Pi can't ask: a folder nobody decided on is trusted only
//! while it keeps nothing.

use gentle_core::project_inventory::trust::{PROTECTED, decision, trusting};

use super::Trust;
use super::place::{Place, read, real};
use super::write::{self, Draft};

/// Windows and macOS file names come in either case; Pi only takes them for
/// one on Windows.
const IGNORES_CASE: bool = cfg!(windows);

/// What is decided for the folder, whatever it keeps.
fn decided(place: &Place) -> Option<bool> {
    let saved = read(&place.agent.join("trust.json")).ok().flatten();
    if let Some((_, saved)) = saved
        && let Some(decision) = decision(saved.value(), &place.folder, IGNORES_CASE)
    {
        return Some(decision);
    }
    let settings = read(&place.file("settings.json", false)).ok().flatten()?;
    (settings.1.value()["defaultProjectTrust"] == "always").then_some(true)
}

/// What the folder keeps that Pi loads only when it is trusted.
fn protected(place: &Place) -> Vec<String> {
    let mut found: Vec<String> = PROTECTED
        .iter()
        .filter(|name| place.dot_pi().join(name).exists())
        .map(|name| format!(".pi/{name}"))
        .collect();
    let own = real(&place.home).join(".agents").join("skills");
    for folder in place.folder.ancestors() {
        let skills = folder.join(".agents").join("skills");
        if skills != own && skills.exists() {
            found.push(if folder == place.folder {
                ".agents/skills".into()
            } else {
                skills.display().to_string()
            });
        }
    }
    found
}

/// Whether Pi reads the folder's things now.
pub(super) fn trusted(place: &Place) -> bool {
    decided(place).unwrap_or_else(|| protected(place).is_empty())
}

pub(super) fn trust(place: &Place) -> Trust {
    if decided(place) == Some(true) {
        Trust::Given
    } else {
        Trust::Asks(protected(place))
    }
}

pub(super) fn give(place: &Place) -> Result<(), String> {
    let path = place.agent.join("trust.json");
    let before = match read(&path) {
        Ok(found) => found.map(|(text, _)| text),
        Err(unread) => {
            return Err(format!(
                "{} The folder isn't trusted yet.",
                unread.why("trust.json")
            ));
        }
    };
    let after = trusting(before.as_deref(), &place.folder, IGNORES_CASE).ok_or(
        "trust.json has something Pi doesn't read, so the folder isn't trusted yet. Fix that file first.",
    )?;
    write::commit(&[Draft {
        path,
        name: "trust.json".into(),
        before,
        after: Some(after),
    }])
}
