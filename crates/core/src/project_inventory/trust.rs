//! Whether Pi trusts a folder, and so reads what is kept in it: its saved
//! decisions (`trust.json`, `trust-manager.js`) and the `/trust` that writes
//! them.

use std::path::Path;

use serde_json::Value;

/// What `.pi` may hold that makes Pi ask for trust. `.agents/skills`, in the
/// folder or above it, does too.
pub const PROTECTED: [&str; 8] = [
    "settings.json",
    "mcp.json",
    "extensions",
    "skills",
    "prompts",
    "themes",
    "SYSTEM.md",
    "APPEND_SYSTEM.md",
];

fn same(a: &str, b: &str, ignore_case: bool) -> bool {
    a == b || ignore_case && a.to_lowercase() == b.to_lowercase()
}

/// The decision saved for `folder` (its real path) or, failing that, for the
/// nearest folder above it. `ignore_case` is for file systems that do.
pub fn decision(saved: &Value, folder: &Path, ignore_case: bool) -> Option<bool> {
    let saved = saved.as_object()?;
    folder.ancestors().find_map(|folder| {
        let folder = folder.to_string_lossy();
        saved
            .iter()
            .filter(|(key, _)| same(key, &folder, ignore_case))
            .find_map(|(_, value)| value.as_bool())
    })
}

/// `text` (`trust.json`, none when there is no file) with `folder` trusted, as
/// Pi's `/trust` writes it: every other entry kept, sorted by path. None when
/// it isn't a file Pi would read.
pub fn trusting(text: Option<&str>, folder: &Path, ignore_case: bool) -> Option<String> {
    let saved: Value = match text {
        Some(text) => serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?,
        None => Value::Object(Default::default()),
    };
    let folder = folder.to_string_lossy();
    let mut entries: Vec<(String, Value)> = saved
        .as_object()?
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if !entries
        .iter()
        .all(|(_, value)| value.is_boolean() || value.is_null())
    {
        return None;
    }
    entries.retain(|(key, _)| !same(key, &folder, ignore_case));
    entries.push((folder.into_owned(), Value::Bool(true)));
    // JavaScript sorts text by its UTF-16 units.
    entries.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
    let sorted = Value::Object(entries.into_iter().collect());
    Some(format!("{sorted:#}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_nearest_saved_decision_counts() {
        let saved = json!({"/w": true, "/w/a": false, "/w/a/b": null, "/x": "yes"});
        for (folder, expected) in [
            ("/w", Some(true)),
            ("/w/other/deep", Some(true)),
            ("/w/a", Some(false)),
            // A null is no decision: the one above it counts.
            ("/w/a/b", Some(false)),
            ("/wide", None),
            ("/x", None),
            ("/", None),
        ] {
            assert_eq!(
                decision(&saved, Path::new(folder), false),
                expected,
                "{folder}"
            );
        }
        assert_eq!(decision(&saved, Path::new("/W"), false), None);
        assert_eq!(decision(&saved, Path::new("/W"), true), Some(true));
    }

    #[test]
    fn trusting_a_folder_writes_the_file_as_pi_does() {
        assert_eq!(
            trusting(None, Path::new("/w/app"), false).unwrap(),
            "{\n  \"/w/app\": true\n}\n"
        );
        let before = "{\"/z\": false, \"/w/app\": false, \"/a\": null}";
        assert_eq!(
            trusting(Some(before), Path::new("/w/app"), false).unwrap(),
            "{\n  \"/a\": null,\n  \"/w/app\": true,\n  \"/z\": false\n}\n"
        );
        // One entry for a folder, however it was spelled.
        assert_eq!(
            trusting(Some("{\"/W/App\": false}"), Path::new("/w/app"), true).unwrap(),
            "{\n  \"/w/app\": true\n}\n"
        );
    }

    #[test]
    fn a_file_pi_would_not_read_is_left_alone() {
        for text in ["", "[]", "{\"/a\": \"yes\"}", "{\"/a\": true"] {
            assert_eq!(trusting(Some(text), Path::new("/w"), false), None, "{text}");
        }
    }
}
