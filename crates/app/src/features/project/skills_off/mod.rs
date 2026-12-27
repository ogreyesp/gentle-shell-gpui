//! The Pi extension that keeps a skill turned off out of its agents' prompt:
//! gentle-pi lists again, from the disk, what Pi's settings leave out. Shipped
//! inside the app and written to its data folder, where every agent tab loads
//! it with `--extension`. Its rules are tested with
//! `node --test crates/app/src/features/project/skills_off/tests/gentle-skills.test.mjs`.

use std::path::PathBuf;

const SOURCE: &str = include_str!("gentle-skills.ts");

/// Write the extension to the app's data folder; its path, or `None` when it
/// can't be written.
pub fn install_extension() -> Option<PathBuf> {
    let path = crate::shared::data_dir::app()?
        .join("extensions")
        .join("gentle-skills.ts");
    crate::features::genui::write_if_changed(&path, SOURCE)?;
    Some(path)
}
