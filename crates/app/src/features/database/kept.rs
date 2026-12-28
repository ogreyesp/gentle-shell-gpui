//! What the screen keeps for the next time, in `<data>/database/open.json`:
//! which connection was shown, what was open in each one, the texts of its
//! queries and their history. Never a password, an address nor a row.

use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use gentle_core::db::model::TableId;
use serde::{Deserialize, Serialize};

/// The texts kept for each connection.
const PAST: usize = 300;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    #[default]
    Structure,
    Data,
    Diagram,
    /// By its number.
    Query(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    pub number: u32,
    #[serde(default)]
    pub text: String,
    /// The rows it brings, at most.
    #[serde(default = "limit")]
    pub limit: usize,
}

/// What a query brings until the user says something else, and what there is
/// to choose.
pub const LIMITS: [usize; 3] = [1_000, 10_000, 100_000];

pub fn limit() -> usize {
    LIMITS[1]
}

/// A text that was run, or closed with something in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Past {
    pub text: String,
    /// Unix seconds.
    #[serde(default)]
    pub at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Work {
    pub section: Section,
    pub table: Option<TableId>,
    pub queries: Vec<Written>,
    /// The last one first.
    pub history: Vec<Past>,
    /// The schemas folded in the tree.
    pub folded: Vec<String>,
    /// The diagram's own.
    pub diagram: serde_json::Value,
}

impl Work {
    /// Put `text` at the top of the history, once.
    pub fn remember(&mut self, text: &str, at: u64) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.history.retain(|past| past.text != text);
        let text = text.to_string();
        self.history.insert(0, Past { text, at });
        self.history.truncate(PAST);
    }

    /// The past ones that have every word of `search`.
    pub fn past(&self, search: &str) -> Vec<&Past> {
        let search = search.to_lowercase();
        let words: Vec<&str> = search.split_whitespace().collect();
        let has = |past: &&Past| {
            let text = past.text.to_lowercase();
            words.iter().all(|word| text.contains(word))
        };
        self.history.iter().filter(has).collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// The connection shown, by its id.
    pub shown: Option<String>,
    pub work: BTreeMap<String, Work>,
}

fn file(data: &Path) -> PathBuf {
    data.join("database").join("open.json")
}

/// What was kept; one that can't be read is put aside, for the next save
/// takes its place.
pub fn read(data: &Path) -> Kept {
    let file = file(data);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return Kept::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|_| {
        let _ = std::fs::copy(&file, file.with_extension("json.unreadable"));
        Kept::default()
    })
}

/// Written whole or not at all, and only for this user: a text may have
/// something of his data.
pub fn write(data: &Path, kept: &Kept) -> io::Result<()> {
    let file = file(data);
    std::fs::create_dir_all(data.join("database"))?;
    let half = file.with_extension(format!("json.{}.part", std::process::id()));
    let mut options = std::fs::File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let written = options.open(&half).and_then(|mut open| {
        open.write_all(&serde_json::to_vec(kept)?)?;
        drop(open);
        std::fs::rename(&half, &file)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&half);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_run_goes_first_once_and_is_found_by_its_words() {
        let mut work = Work::default();
        for (at, text) in ["SELECT 1", "select * from Pedidos", " SELECT 1 ", "  "]
            .into_iter()
            .enumerate()
        {
            work.remember(text, at as u64);
        }
        let texts = |past: Vec<&Past>| -> Vec<String> {
            past.into_iter().map(|past| past.text.clone()).collect()
        };
        assert_eq!(texts(work.past("")), ["SELECT 1", "select * from Pedidos"]);
        assert_eq!(texts(work.past("PEDIDOS from")), ["select * from Pedidos"]);
        assert!(work.past("clientes").is_empty());
        for at in 0..PAST + 5 {
            work.remember(&format!("SELECT {at}"), 0);
        }
        assert_eq!(work.history.len(), PAST);
        assert_eq!(work.history[0].text, format!("SELECT {}", PAST + 4));
    }

    #[test]
    fn it_comes_back_as_it_was_and_one_broken_is_put_aside() {
        let dir = crate::TestDir::new();
        assert_eq!(read(&dir.0), Kept::default());
        let mut kept = Kept {
            shown: Some("c".into()),
            ..Default::default()
        };
        let work = kept.work.entry("c".into()).or_default();
        work.section = Section::Query(2);
        work.queries.push(Written {
            number: 2,
            text: "SELECT 'ñ'".into(),
            limit: 1_000,
        });
        write(&dir.0, &kept).unwrap();
        assert_eq!(read(&dir.0), kept);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(file(&dir.0))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(file(&dir.0), "{").unwrap();
        assert_eq!(read(&dir.0), Kept::default());
        let aside = file(&dir.0).with_extension("json.unreadable");
        assert_eq!(std::fs::read_to_string(aside).unwrap(), "{");
    }
}
