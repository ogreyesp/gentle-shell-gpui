//! What the screen keeps for the next time, in `<data>/database/open.json`:
//! which connection was shown, what was open in each one, the texts of its
//! queries and their history. Never a row, nor a password that is known to be
//! one ([`hidden`]). Two copies of the app may have it open: what one saves
//! never takes away what the other did.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use gentle_core::db::model::TableId;
use gentle_core::db::places::hidden;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::store;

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
    /// A newer version may have others: the rest is as good as ever.
    #[serde(deserialize_with = "known")]
    pub section: Section,
    pub table: Option<TableId>,
    pub queries: Vec<Written>,
    /// The last one first.
    pub history: Vec<Past>,
    /// The schemas folded in the tree.
    pub folded: Vec<String>,
    /// The diagram's own.
    pub diagram: Value,
    /// What a newer version keeps, for it.
    #[serde(flatten)]
    more: Map<String, Value>,
}

fn known<'a, D: Deserializer<'a>>(from: D) -> Result<Section, D::Error> {
    let said = Value::deserialize(from)?;
    Ok(serde_json::from_value(said).unwrap_or_default())
}

impl Work {
    /// Adds what another copy of the app wrote since `before`: its queries,
    /// with numbers of here, and what it ran.
    fn join(&mut self, other: Self, before: Option<&Self>) {
        let old = before.map_or(&[][..], |before| &before.queries);
        for query in other.queries {
            let here = self
                .queries
                .iter()
                .any(|one| hidden(&one.text) == query.text);
            if !here && !old.contains(&query) && !query.text.trim().is_empty() {
                let last = self.queries.iter().map(|one| one.number).max();
                let number = last.unwrap_or(0) + 1;
                self.queries.push(Written { number, ..query });
            }
        }
        for past in other.history {
            if !self
                .history
                .iter()
                .any(|one| hidden(&one.text) == past.text)
            {
                self.history.push(past);
            }
        }
        self.history.sort_by_key(|past| std::cmp::Reverse(past.at));
        self.history.truncate(PAST);
    }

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
    #[serde(flatten)]
    more: Map<String, Value>,
    /// Where what couldn't be read is now.
    #[serde(skip)]
    pub aside: Option<PathBuf>,
    /// It can't be read, nor put aside: it is still in its place.
    #[serde(skip)]
    pub stuck: bool,
}

fn file(data: &Path) -> PathBuf {
    data.join("database").join("open.json")
}

/// What was kept; one that can't be read is put aside, for the next save
/// takes its place.
pub fn read(data: &Path) -> Kept {
    there(data).unwrap_or_default()
}

/// The same, or none when there is no file.
fn there(data: &Path) -> Option<Kept> {
    let file = file(data);
    let read = match std::fs::read(&file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        read => read.and_then(|text| understood(&text)),
    };
    let Ok((mut kept, whole)) = read else {
        let aside = store::aside(&file).ok();
        return Some(Kept {
            stuck: aside.is_none(),
            aside,
            ..Kept::default()
        });
    };
    if !whole {
        // Only what isn't understood of it goes: a copy has it all.
        kept.aside = store::free(&file)
            .and_then(|to| std::fs::copy(&file, &to).map(|_| to))
            .ok();
        kept.stuck = kept.aside.is_none() || write(data, &kept).is_err();
    }
    Some(kept)
}

/// What it says, and whether all of it: the work of one connection that can't
/// be read takes nothing from the others.
fn understood(text: &[u8]) -> io::Result<(Kept, bool)> {
    let mut all: Map<String, Value> = serde_json::from_slice(text)?;
    let mut whole = true;
    if let Some(Value::Object(work)) = all.get_mut("work") {
        let many = work.len();
        work.retain(|_, one| serde_json::from_value::<Work>(one.clone()).is_ok());
        whole = work.len() == many;
    }
    Ok((serde_json::from_value(Value::Object(all))?, whole))
}

/// Saves it, with what another copy of the app saved meanwhile. `before` is
/// the work that was last known to be in the file, and is again.
pub fn save(data: &Path, kept: &mut Kept, before: &mut BTreeMap<String, Work>) -> io::Result<()> {
    let theirs = there(data);
    if theirs.as_ref().is_some_and(|theirs| theirs.stuck) {
        return Err(io::Error::other("what there was can't be put aside"));
    }
    // Of one put aside just now there is nothing to join: it is all there.
    if let Some(theirs) = theirs.filter(|theirs| theirs.aside.is_none()) {
        for (key, value) in theirs.more {
            kept.more.entry(key).or_insert(value);
        }
        let mut theirs = theirs.work;
        let mine = clean(kept).work;
        let ids: BTreeSet<&String> = before.keys().chain(mine.keys()).collect();
        let mut new = Vec::new();
        for id in ids {
            let (own, was, other) = (mine.get(id), before.get(id), theirs.remove(id));
            if other.as_ref() == was {
                continue;
            }
            match other {
                // Only there it changed.
                other if own == was => new.push((id.clone(), other)),
                Some(other) if own.is_some() => {
                    if let Some(work) = kept.work.get_mut(id) {
                        work.join(other, was);
                    }
                }
                // What one took away and the other went on with.
                _ => {}
            }
        }
        new.extend(theirs.into_iter().map(|(id, work)| (id, Some(work))));
        for (id, work) in new {
            match work {
                Some(work) => kept.work.insert(id, work),
                None => kept.work.remove(&id),
            };
        }
    }
    write(data, kept)?;
    *before = clean(kept).work;
    Ok(())
}

/// As it may be in a file.
fn clean(kept: &Kept) -> Kept {
    let mut kept = kept.clone();
    for work in kept.work.values_mut() {
        let queries = work.queries.iter_mut().map(|one| &mut one.text);
        let history = work.history.iter_mut().map(|past| &mut past.text);
        for text in queries.chain(history) {
            *text = hidden(text);
        }
    }
    kept
}

/// Written whole or not at all, and only for this user: a text may have
/// something of his data.
fn write(data: &Path, kept: &Kept) -> io::Result<()> {
    let kept = &clean(kept);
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
        let broken: [(&str, &[u8]); 3] = [("", b"{"), ("-2", b"\xff\xfe"), ("-3", b"[]")];
        for (name, text) in broken {
            std::fs::write(file(&dir.0), text).unwrap();
            let aside = dir.0.join(format!("database/open.json.unreadable{name}"));
            let now = read(&dir.0);
            assert!(now.work.is_empty() && now.aside.as_ref() == Some(&aside));
            write(&dir.0, &now).unwrap();
            assert_eq!(std::fs::read(aside).unwrap(), text);
            assert_eq!(read(&dir.0), Kept::default());
        }
        // What a newer version keeps goes on there.
        let newer = r#"{"later": 1, "work": {"c": {"pinned": ["a"]}}}"#;
        std::fs::write(file(&dir.0), newer).unwrap();
        write(&dir.0, &read(&dir.0)).unwrap();
        let text = std::fs::read_to_string(file(&dir.0)).unwrap();
        assert!(
            text.contains(r#""later":1"#) && text.contains(r#""pinned":["a"]"#),
            "{text}"
        );
    }

    fn with(queries: &[&str]) -> Work {
        let mut work = Work::default();
        for (at, text) in queries.iter().enumerate() {
            work.queries.push(Written {
                number: at as u32 + 1,
                text: (*text).into(),
                limit: 1_000,
            });
        }
        work
    }

    fn texts(work: &Work) -> Vec<(u32, &str)> {
        let queries = work.queries.iter();
        queries.map(|one| (one.number, &*one.text)).collect()
    }

    #[test]
    fn what_one_connection_has_and_isnt_known_takes_nothing_from_the_others() {
        let dir = crate::TestDir::new();
        std::fs::create_dir_all(dir.0.join("database")).unwrap();
        let newer = r#"{"work": {
            "a": {"section": "tomorrow", "queries": [{"number": 1, "text": "SELECT 1"}]},
            "b": {"section": {"plan": 3}, "history": [{"text": "SELECT 2"}]},
            "c": {"queries": "all"}}}"#;
        std::fs::write(file(&dir.0), newer).unwrap();
        let kept = read(&dir.0);
        assert_eq!(texts(&kept.work["a"]), [(1, "SELECT 1")]);
        assert_eq!(kept.work["b"].history[0].text, "SELECT 2");
        // The one that is lost for this version is told, and is in a copy.
        assert!(!kept.work.contains_key("c") && !kept.stuck);
        let aside = kept.aside.expect("it is told");
        assert_eq!(std::fs::read_to_string(aside).unwrap(), newer);
        let again = read(&dir.0);
        assert!(again.aside.is_none() && again.work.len() == 2, "only once");
    }

    #[test]
    fn two_copies_of_the_app_lose_nothing_of_each_other() {
        let dir = crate::TestDir::new();
        let mut first = Kept::default();
        first.work.insert("a".into(), with(&["SELECT 1"]));
        first.work.insert("b".into(), with(&["SELECT 2"]));
        first.work.insert("gone".into(), with(&["SELECT 0"]));
        let (mut one, mut one_was) = (first, BTreeMap::new());
        save(&dir.0, &mut one, &mut one_was).unwrap();
        let mut other = read(&dir.0);
        let mut other_was = other.work.clone();

        // Each in a connection of its own, and both in the same.
        one.work
            .insert("a".into(), with(&["SELECT 1", "SELECT 11"]));
        one.work.get_mut("a").unwrap().remember("ran here", 5);
        one.work.insert("new".into(), with(&["SELECT 3"]));
        one.work.remove("gone");
        save(&dir.0, &mut one, &mut one_was).unwrap();
        other.work.insert("b".into(), with(&["SELECT 22"]));
        other
            .work
            .insert("a".into(), with(&["SELECT 1", "SELECT 'other'"]));
        other.work.get_mut("a").unwrap().remember("ran there", 7);
        save(&dir.0, &mut other, &mut other_was).unwrap();
        save(&dir.0, &mut one, &mut one_was).unwrap();
        for kept in [&read(&dir.0), &one, &other] {
            let all = texts(&kept.work["a"]);
            assert_eq!(all[0], (1, "SELECT 1"));
            assert_eq!(all.len(), 3, "{all:?}");
            for text in ["SELECT 11", "SELECT 'other'"] {
                assert!(all.iter().any(|(_, one)| *one == text), "{text}: {all:?}");
            }
            let ran: Vec<_> = kept.work["a"].history.iter().map(|it| &*it.text).collect();
            assert_eq!(ran, ["ran there", "ran here"]);
            assert_eq!(texts(&kept.work["b"]), [(1, "SELECT 22")]);
            assert_eq!(texts(&kept.work["new"]), [(1, "SELECT 3")]);
            assert!(!kept.work.contains_key("gone"));
        }
        // What one closes stays closed, and saving again adds nothing.
        one.work.get_mut("a").unwrap().queries.truncate(1);
        save(&dir.0, &mut one, &mut one_was).unwrap();
        save(&dir.0, &mut other, &mut other_was).unwrap();
        save(&dir.0, &mut one, &mut one_was).unwrap();
        assert_eq!(texts(&read(&dir.0).work["a"]), [(1, "SELECT 1")]);
    }

    /// A text that is hidden in the file isn't another one.
    #[test]
    fn a_password_in_a_query_is_only_in_the_screen() {
        let dir = crate::TestDir::new();
        let text = "postgres://ana:hunter2@h/db";
        let (mut kept, mut was) = (Kept::default(), BTreeMap::new());
        let mut work = with(&[text]);
        work.remember(text, 1);
        kept.work.insert("a".into(), work);
        for _ in 0..3 {
            save(&dir.0, &mut kept, &mut was).unwrap();
        }
        assert_eq!(texts(&kept.work["a"]), [(1, text)]);
        assert_eq!(kept.work["a"].history.len(), 1);
        let there = std::fs::read_to_string(file(&dir.0)).unwrap();
        assert!(!there.contains("hunter2") && there.contains("ana"));
    }

    #[cfg(unix)]
    #[test]
    fn one_that_cant_be_read_nor_put_aside_stays_and_is_told() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::TestDir::new();
        let folder = dir.0.join("database");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(file(&dir.0), "{").unwrap();
        let may = |mode| std::fs::set_permissions(&folder, PermissionsExt::from_mode(mode));
        may(0o500).unwrap();
        let mut kept = read(&dir.0);
        let told = kept.stuck && kept.aside.is_none();
        let saved = save(&dir.0, &mut kept, &mut BTreeMap::new());
        may(0o700).unwrap();
        assert!(told && saved.is_err());
        assert_eq!(std::fs::read_to_string(file(&dir.0)).unwrap(), "{");
    }
}
