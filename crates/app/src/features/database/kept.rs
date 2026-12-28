//! What the screen keeps for the next time, in `<data>/database/open.json`:
//! which connection was shown, what was open in each one, the texts of its
//! queries and their history. Never a row, nor a password that is known to be
//! one ([`hidden`]). Two copies of the app may have it open: what one saves
//! never takes away what the other did, nor brings back what it closed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, TryLockError};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gentle_core::db::model::TableId;
use gentle_core::db::places::{hidden, shown_again};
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
    /// What this copy of the app calls it, as long as it is open; another
    /// copy may call it otherwise.
    pub number: u32,
    /// Which one it is, the same in every copy.
    #[serde(default)]
    id: String,
    #[serde(default)]
    pub text: String,
    /// The rows it brings, at most.
    #[serde(default = "limit")]
    pub limit: usize,
}

impl Written {
    pub fn new(number: u32, text: String) -> Self {
        Self {
            number,
            id: store::new_id(),
            text,
            limit: limit(),
        }
    }

    /// Whether it says the same, whatever it is called.
    fn says(&self, other: &Self) -> bool {
        self.text == other.text && self.limit == other.limit
    }
}

/// Unix seconds.
pub fn now() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |now| now.as_secs())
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
    /// Joins what another copy of the app did since `before`, the last that
    /// both knew. `own` is this one as it goes to the file.
    fn join(&mut self, own: &Self, mut other: Self, before: Option<&Self>) {
        let none = Self::default();
        let still = before == Some(own);
        let before = before.unwrap_or(&none);
        // Which one was seen there, by what doesn't change.
        let seen = match other.section {
            Section::Query(number) => {
                let mut all = other.queries.iter();
                all.find(|one| one.number == number)
                    .map(|one| one.id.clone())
            }
            _ => None,
        };
        self.join_queries(own, std::mem::take(&mut other.queries), &before.queries);
        // Where the user is moves only if he did nothing here.
        if still {
            self.table = other.table;
            self.section = match (other.section, seen) {
                (Section::Query(_), seen) => {
                    let here = |one: &&Written| Some(&one.id) == seen.as_ref();
                    let here = self.queries.iter().find(here);
                    here.map_or(self.section, |one| Section::Query(one.number))
                }
                (section, _) => section,
            };
        }
        if self.folded == before.folded {
            self.folded = other.folded;
        }
        if self.diagram == before.diagram {
            self.diagram = other.diagram;
        }
        if self.more == before.more {
            self.more = other.more;
        }
        let mut places = BTreeMap::new();
        for (at, past) in self.history.iter().enumerate() {
            places.insert(hidden(&past.text), at);
        }
        for past in other.history {
            match places.get(&past.text) {
                Some(at) => self.history[*at].at = self.history[*at].at.max(past.at),
                None => self.history.push(past),
            }
        }
        self.history.sort_by_key(|past| std::cmp::Reverse(past.at));
        self.history.truncate(PAST);
    }

    /// The queries of both, each once. The ones of here keep their numbers:
    /// an editor may be open on them.
    fn join_queries(&mut self, own: &Self, mut theirs: Vec<Written>, before: &[Written]) {
        let mut lost = Vec::new();
        let queries = std::mem::take(&mut self.queries);
        for (mut one, own) in queries.into_iter().zip(&own.queries) {
            let was = before.iter().find(|was| was.id == one.id);
            let there = theirs.iter().position(|there| there.id == one.id);
            match (was, there.map(|at| theirs.remove(at))) {
                // Closed there, and nobody went on with it here.
                (Some(was), None) if own.says(was) => continue,
                (_, None) => {}
                (was, Some(there)) => {
                    if was.is_some_and(|was| was.limit == own.limit) {
                        one.limit = there.limit;
                    }
                    let new =
                        there.text != own.text && was.is_none_or(|was| was.text != there.text);
                    if new {
                        let still = was.is_some_and(|was| was.text == own.text);
                        // One with a password in sight here isn't changed for
                        // the same without it.
                        let shown = match one.text == own.text {
                            true => Some(there.text.clone()),
                            false => shown_again(&there.text, &one.text),
                        };
                        match shown.filter(|_| still) {
                            Some(text) => one.text = text,
                            None => lost.push(there.text),
                        }
                    }
                }
            }
            self.queries.push(one);
        }
        for one in theirs {
            // Closed here, and nobody went on with it there.
            if before.iter().any(|was| was.id == one.id && was.says(&one)) {
                continue;
            }
            let mut numbers = self.queries.iter().map(|one| one.number);
            let number = match numbers.any(|number| number == one.number) {
                true => self.next_number(),
                false => one.number,
            };
            self.queries.push(Written { number, ..one });
        }
        // Both wrote in the same one: what stays is the one of here, and the
        // other's can be found.
        for text in lost {
            self.remember(&text, now());
        }
    }

    pub fn next_number(&self) -> u32 {
        let last = self.queries.iter().map(|one| one.number).max();
        last.unwrap_or(0) + 1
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
    let mut kept: Kept = serde_json::from_value(Value::Object(all))?;
    // Of a version that didn't write which one it is: every copy reads the same.
    for one in kept.work.values_mut().flat_map(|work| &mut work.queries) {
        if one.id.is_empty() {
            one.id = one.number.to_string();
        }
    }
    Ok((kept, whole))
}

/// What one copy waits for another that is saving.
const PATIENCE: Duration = Duration::from_millis(500);

/// Nobody else saves until this file is dropped: what was written between
/// reading and writing would be lost, and look closed.
fn turn(data: &Path) -> io::Result<File> {
    let folder = data.join("database");
    std::fs::create_dir_all(&folder)?;
    let mut options = File::options();
    let options = options.create(true).truncate(false).write(true);
    let lock = options.open(folder.join("open.lock"))?;
    let until = Instant::now() + PATIENCE;
    // Where files can't be locked, it is saved all the same.
    while let Err(TryLockError::WouldBlock) = lock.try_lock()
        && Instant::now() < until
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(lock)
}

/// Saves it, with what another copy of the app saved meanwhile. `before` is
/// the work that was last known to be in the file, and is again.
pub fn save(data: &Path, kept: &mut Kept, before: &mut BTreeMap<String, Work>) -> io::Result<()> {
    let _turn = turn(data)?;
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
        for id in ids {
            let (own, was, other) = (mine.get(id), before.get(id), theirs.remove(id));
            if other.as_ref() == was {
                continue;
            }
            match (own, other) {
                (Some(own), Some(other)) => {
                    if let Some(work) = kept.work.get_mut(id) {
                        work.join(own, other, was);
                    }
                }
                // Taken away there, and as it was here.
                (own, None) if own == was => {
                    kept.work.remove(id);
                }
                // What one took away and the other went on with.
                _ => {}
            }
        }
        kept.work.extend(theirs);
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
    let mut options = File::options();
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
            limit: 1_000,
            ..Written::new(2, "SELECT 'ñ'".into())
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
        for text in queries {
            open(&mut work, text);
        }
        work
    }

    /// As the screen does.
    fn open(work: &mut Work, text: &str) {
        let number = work.next_number();
        work.queries.push(Written::new(number, text.into()));
    }

    fn of<'a>(kept: &'a mut Kept, id: &str) -> &'a mut Work {
        kept.work.get_mut(id).unwrap()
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
        open(of(&mut one, "a"), "SELECT 11");
        of(&mut one, "a").remember("ran here", 5);
        one.work.insert("new".into(), with(&["SELECT 3"]));
        one.work.remove("gone");
        save(&dir.0, &mut one, &mut one_was).unwrap();
        of(&mut other, "b").queries[0].text = "SELECT 22".into();
        open(of(&mut other, "a"), "SELECT 'other'");
        of(&mut other, "a").remember("ran there", 7);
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

    /// What a copy of the app has, and what it knows to be in the file.
    type Held = (Kept, BTreeMap<String, Work>);

    /// Two that begin with the same.
    fn two(queries: &[&str]) -> (crate::TestDir, [Held; 2]) {
        let dir = crate::TestDir::new();
        let (mut a, mut was) = (Kept::default(), BTreeMap::new());
        a.work.insert("a".into(), with(queries));
        save(&dir.0, &mut a, &mut was).unwrap();
        let b = read(&dir.0);
        let there = b.work.clone();
        (dir, [(a, was), (b, there)])
    }

    #[test]
    fn what_one_closed_or_wrote_isnt_undone_by_the_other() {
        let (dir, [(mut a, mut a_was), (mut b, mut b_was)]) = two(&["Q1", "Q2"]);
        of(&mut a, "a").queries.remove(0);
        save(&dir.0, &mut a, &mut a_was).unwrap();
        of(&mut b, "a").remember("ran", 5);
        save(&dir.0, &mut b, &mut b_was).unwrap();
        save(&dir.0, &mut a, &mut a_was).unwrap();
        for kept in [&read(&dir.0), &a, &b] {
            assert_eq!(texts(&kept.work["a"]), [(2, "Q2")]);
        }
        // The last of all, too.
        of(&mut a, "a").queries.clear();
        save(&dir.0, &mut a, &mut a_was).unwrap();
        of(&mut b, "a").folded.push("x".into());
        save(&dir.0, &mut b, &mut b_was).unwrap();
        assert!(read(&dir.0).work["a"].queries.is_empty());
    }

    /// What one has just written, and the other wrote over without seeing it,
    /// would look closed.
    #[test]
    fn two_that_save_at_once_close_nothing_of_each_other() {
        let (dir, copies) = two(&["Q"]);
        let ended: Vec<Held> = std::thread::scope(|scope| {
            let each = |(name, (mut kept, mut was)): (usize, Held)| {
                let data = &dir.0;
                scope.spawn(move || {
                    for turn in 0..60 {
                        open(of(&mut kept, "a"), &format!("{name}, {turn}"));
                        save(data, &mut kept, &mut was).unwrap();
                    }
                    (kept, was)
                })
            };
            let running: Vec<_> = copies.into_iter().enumerate().map(each).collect();
            running.into_iter().map(|one| one.join().unwrap()).collect()
        });
        for (mut kept, mut was) in ended {
            save(&dir.0, &mut kept, &mut was).unwrap();
            assert_eq!(kept.work["a"].queries.len(), 121);
        }
    }

    /// One closes what the other goes on with: it stays, in both.
    #[test]
    fn what_somebody_goes_on_with_isnt_closed() {
        for closes_first in [true, false] {
            let (dir, [(mut a, mut a_was), (mut b, mut b_was)]) = two(&["Q1", "Q2"]);
            of(&mut a, "a").queries.remove(0);
            of(&mut b, "a").queries[0].text = "Q1, more".into();
            if closes_first {
                save(&dir.0, &mut a, &mut a_was).unwrap();
            }
            save(&dir.0, &mut b, &mut b_was).unwrap();
            for _ in 0..2 {
                save(&dir.0, &mut a, &mut a_was).unwrap();
                save(&dir.0, &mut b, &mut b_was).unwrap();
            }
            assert_eq!(texts(&a.work["a"]), [(2, "Q2"), (1, "Q1, more")]);
            assert_eq!(texts(&b.work["a"]), [(1, "Q1, more"), (2, "Q2")]);
        }
    }

    #[test]
    fn what_is_half_written_is_never_another_query() {
        let (dir, [(mut a, mut a_was), (mut b, mut b_was)]) = two(&["S"]);
        for (at, text) in ["SE", "SEL", "SELE", "SELEC", "SELECT"].iter().enumerate() {
            of(&mut a, "a").queries[0].text = (*text).into();
            save(&dir.0, &mut a, &mut a_was).unwrap();
            of(&mut b, "a").remember(&format!("ran {at}"), at as u64);
            save(&dir.0, &mut b, &mut b_was).unwrap();
            assert_eq!(texts(&b.work["a"]), [(1, *text)]);
        }
        save(&dir.0, &mut a, &mut a_was).unwrap();
        assert_eq!(texts(&a.work["a"]), [(1, "SELECT")]);
        assert_eq!(texts(&read(&dir.0).work["a"]), [(1, "SELECT")]);
        assert_eq!(a.work["a"].history.len(), 5, "only what ran");
    }

    /// Each opens one, which both call the second: what is written in the one
    /// of here takes nothing from the other's.
    #[test]
    fn a_query_is_the_same_one_whatever_its_number() {
        let (dir, [(mut a, mut a_was), (mut b, mut b_was)]) = two(&["Q1"]);
        open(of(&mut a, "a"), "of A");
        of(&mut a, "a").section = Section::Query(2);
        save(&dir.0, &mut a, &mut a_was).unwrap();
        open(of(&mut b, "a"), "of B");
        save(&dir.0, &mut b, &mut b_was).unwrap();
        of(&mut a, "a").remember("ran", 5);
        save(&dir.0, &mut a, &mut a_was).unwrap();
        assert_eq!(texts(&a.work["a"]), [(1, "Q1"), (2, "of A"), (3, "of B")]);
        assert_eq!(texts(&b.work["a"]), [(1, "Q1"), (2, "of B"), (3, "of A")]);
        // The editor of A is still on its number 2.
        assert_eq!(a.work["a"].section, Section::Query(2));
        of(&mut a, "a").queries[1].text = "of A, more".into();
        save(&dir.0, &mut a, &mut a_was).unwrap();
        save(&dir.0, &mut b, &mut b_was).unwrap();
        assert_eq!(
            texts(&b.work["a"]),
            [(1, "Q1"), (2, "of B"), (3, "of A, more")]
        );
        // B did nothing since: it is shown where A was, by its own number.
        assert_eq!(b.work["a"].section, Section::Query(3));
    }

    /// Both write in the same one: the one that was left can be found.
    #[test]
    fn what_both_wrote_in_one_isnt_lost() {
        let (dir, [(mut a, mut a_was), (mut b, mut b_was)]) = two(&["Q"]);
        of(&mut a, "a").queries[0].text = "Q of A".into();
        of(&mut b, "a").queries[0].text = "Q of B".into();
        of(&mut b, "a").queries[0].limit = 1_000;
        save(&dir.0, &mut a, &mut a_was).unwrap();
        for _ in 0..2 {
            save(&dir.0, &mut b, &mut b_was).unwrap();
            save(&dir.0, &mut a, &mut a_was).unwrap();
        }
        for kept in [&a, &b, &read(&dir.0)] {
            let work = &kept.work["a"];
            assert_eq!(texts(work), [(1, "Q of B")]);
            assert_eq!(work.queries[0].limit, 1_000);
            assert_eq!(work.past("Q of A").len(), 1);
            assert_eq!(work.history.len(), 1);
        }
    }

    /// What one folds or moves in the diagram, while the other does something
    /// else.
    #[test]
    fn each_thing_that_only_one_changed_stays_changed() {
        let (dir, [(mut a, mut a_was), (mut b, mut b_was)]) = two(&["Q"]);
        of(&mut a, "a").folded.push("public".into());
        of(&mut a, "a").section = Section::Data;
        save(&dir.0, &mut a, &mut a_was).unwrap();
        of(&mut b, "a").diagram = serde_json::json!({"zoom": 2});
        save(&dir.0, &mut b, &mut b_was).unwrap();
        save(&dir.0, &mut a, &mut a_was).unwrap();
        for kept in [&a, &b] {
            assert_eq!(kept.work["a"].folded, ["public"]);
            assert_eq!(kept.work["a"].diagram["zoom"], 2);
        }
        // Who was doing something isn't taken anywhere else.
        assert_eq!(b.work["a"].section, Section::Structure);
    }

    /// A file of before each query said which one it is.
    #[test]
    fn one_without_its_names_is_the_same_for_both() {
        let dir = crate::TestDir::new();
        std::fs::create_dir_all(dir.0.join("database")).unwrap();
        let old = r#"{"work": {"a": {"queries": [
            {"number": 1, "text": "Q1"}, {"number": 4, "text": "Q4"}]}}}"#;
        std::fs::write(file(&dir.0), old).unwrap();
        let (mut a, mut b) = (read(&dir.0), read(&dir.0));
        let (mut a_was, mut b_was) = (a.work.clone(), b.work.clone());
        of(&mut a, "a").queries.remove(0);
        save(&dir.0, &mut a, &mut a_was).unwrap();
        of(&mut b, "a").queries[1].text = "Q4, more".into();
        save(&dir.0, &mut b, &mut b_was).unwrap();
        assert_eq!(texts(&read(&dir.0).work["a"]), [(4, "Q4, more")]);
    }

    #[test]
    fn the_password_in_sight_isnt_changed_for_its_mark() {
        let text = "SELECT dblink('host=h password=hunter2', 'S')";
        let (dir, [(mut a, mut a_was), (mut b, mut b_was)]) = two(&[text]);
        of(&mut b, "a").remember("ran", 5);
        save(&dir.0, &mut b, &mut b_was).unwrap();
        save(&dir.0, &mut a, &mut a_was).unwrap();
        assert_eq!(texts(&a.work["a"]), [(1, text)]);
        // What the other goes on writing comes with the password of here.
        let there = "SELECT dblink('host=h password=•••', 'SELECT 1')";
        of(&mut b, "a").queries[0].text = there.into();
        save(&dir.0, &mut b, &mut b_was).unwrap();
        save(&dir.0, &mut a, &mut a_was).unwrap();
        let whole = there.replace("•••", "hunter2");
        assert_eq!(texts(&a.work["a"]), [(1, &*whole)]);
        assert_eq!(texts(&read(&dir.0).work["a"]), [(1, there)]);
        // One where it isn't known which is which is kept apart.
        let other = "SELECT 'postgres://a:•••@h', 'postgres://b:•••@h'";
        of(&mut b, "a").queries[0].text = other.into();
        save(&dir.0, &mut b, &mut b_was).unwrap();
        save(&dir.0, &mut a, &mut a_was).unwrap();
        assert_eq!(texts(&a.work["a"]), [(1, &*whole)]);
        assert_eq!(a.work["a"].past("postgres://b").len(), 1);
        let files = std::fs::read_to_string(file(&dir.0)).unwrap();
        assert!(!files.contains("hunter2"));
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
