//! The files of the library: one for each artifact, in the app's data folder
//! (`<data>/artifacts/<folder>/<name>.json`, `gentle_core::artifacts`). Both
//! names are 16 hex digits made of the project's folder and of the
//! conversation's file name with the artifact's id, so nothing they are
//! called leaves the folder. A record is written whole; one that can't be
//! read, or is from a newer app, is left as it is. Who changes one holds
//! `<data>/artifacts/lock` meanwhile: two copies of the app lose nothing.
//!
//! These block: they are for a thread that isn't the interface's.
//! [`Kept`] is what the library has of one conversation, and [`bring_pins`]
//! the pins there were before it.

use std::collections::HashSet;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gentle_core::artifacts::{Artifact, Key, MAX_BYTES, SCHEMA};
use gentle_core::genui::Snapshot;
use gpui_kit::{App, Global};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::features::{genui, workspaces};

mod kept;
mod pins;
#[cfg(test)]
pub(crate) mod tests;

pub use kept::{Done, Kept, Outcome};
pub use pins::adopt;
#[cfg(test)]
use pins::bring as bring_pins;

/// How long one waits for another that is writing: a copy of the app that
/// was stopped halfway must not stop this one.
const PATIENCE: Duration = Duration::from_secs(2);

/// Why one isn't kept.
#[derive(Debug)]
pub enum Refusal {
    /// Its record would take `size` bytes, over [`MAX_BYTES`].
    TooBig {
        size: u64,
    },
    Io(io::Error),
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// How many changes this app made to the library: who shows it observes it.
#[derive(Default)]
pub struct Changed(pub u64);

impl Global for Changed {}

/// This app changed the library: whoever calls [`save`], [`remove`] or
/// [`keep_edits`] says so.
pub fn changed(cx: &mut App) {
    cx.default_global::<Changed>().0 += 1;
}

/// The app's data folder; the one of a test in tests (`genui::StoreDir`).
pub fn data_dir(cx: &App) -> Option<PathBuf> {
    genui::data_dir(cx)
}

/// Seconds since 1970.
pub fn now() -> u64 {
    seconds(SystemTime::now())
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |it| it.as_secs())
}

fn root(data: &Path) -> PathBuf {
    data.join("artifacts")
}

/// 16 hex digits made of `parts`.
fn digits(parts: [&str; 2]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    let digest = hash.finalize();
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

fn is_digits(name: &str) -> bool {
    let digit = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    name.len() == 16 && name.bytes().all(digit)
}

/// The name of the record of `id` of the conversation saved in a file called
/// `file`.
fn record_name(file: &str, id: &str) -> String {
    digits([file, id])
}

/// The folders that can have the records of the project in `folder`: as it is
/// written, which holds once it is gone, and as the disk knows it, where new
/// ones go.
fn shelves(data: &Path, folder: &Path) -> Vec<PathBuf> {
    let known = workspaces::root_key(folder.to_path_buf());
    let name = |folder: &Path| root(data).join(digits([&folder.to_string_lossy(), ""]));
    let mut shelves = vec![name(&known), name(folder)];
    shelves.dedup();
    shelves
}

/// What a record's file has.
enum Found {
    Nothing,
    Record(Box<Artifact>),
    /// Something this app can't read, and doesn't touch.
    Shut,
}

fn read(path: &Path) -> Found {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Found::Nothing,
        Err(_) => return Found::Shut,
    };
    let Ok(artifact) = serde_json::from_str::<Artifact>(&text) else {
        return Found::Shut;
    };
    let its = record_name(&artifact.key().file, &artifact.id);
    let named = path.file_stem().is_some_and(|name| *name == *its);
    match named && artifact.schema <= SCHEMA {
        true => Found::Record(Box::new(artifact)),
        false => Found::Shut,
    }
}

/// Where the record of `key` is, or goes, and what is there.
fn find(data: &Path, key: &Key) -> (PathBuf, Found) {
    let name = format!("{}.json", record_name(&key.file, &key.id));
    let mut paths = shelves(data, &key.folder)
        .into_iter()
        .map(|shelf| shelf.join(&name));
    let first = paths.next().expect("a folder has a name");
    for path in std::iter::once(first.clone()).chain(paths) {
        match read(&path) {
            Found::Nothing => {}
            found => return (path, found),
        }
    }
    (first, Found::Nothing)
}

fn shut() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "its record can't be read by this version of the app",
    )
}

/// The library is this one's to change until the file is dropped.
fn turn(data: &Path) -> io::Result<File> {
    let root = root(data);
    std::fs::create_dir_all(&root)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("lock"))?;
    let step = Duration::from_millis(5);
    let mut waited = Duration::ZERO;
    // Where files can't be locked, a record is still written whole.
    while let Err(TryLockError::WouldBlock) = lock.try_lock() {
        if waited >= PATIENCE {
            break;
        }
        std::thread::sleep(step);
        waited += step;
    }
    Ok(lock)
}

/// Write `artifact` in `path`, whole or not at all.
fn write(path: &Path, artifact: &Artifact) -> Result<(), Refusal> {
    let text = serde_json::to_string(artifact).map_err(io::Error::from)?;
    let size = text.len() as u64;
    if size > MAX_BYTES {
        return Err(Refusal::TooBig { size });
    }
    write_text(path, &text)?;
    Ok(())
}

fn write_text(path: &Path, text: &str) -> io::Result<()> {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let nth = LAST.fetch_add(1, Ordering::Relaxed);
    let half = path.with_extension(format!("{}-{nth}.tmp", std::process::id()));
    let written = std::fs::write(&half, text).and_then(|()| std::fs::rename(&half, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&half);
    }
    written
}

/// The names of `dir` that are 16 digits, without `ending`.
fn names_in(dir: &Path, ending: &str) -> Vec<String> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    files
        .filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            let name = name.strip_suffix(ending)?;
            is_digits(name).then(|| name.to_string())
        })
        .collect()
}

/// The library of the project in `folder`, the last updated first.
pub fn list(data: &Path, folder: &Path) -> Vec<Artifact> {
    let mut all = Vec::new();
    for shelf in shelves(data, folder) {
        for name in names_in(&shelf, ".json") {
            if let Found::Record(artifact) = read(&shelf.join(format!("{name}.json"))) {
                all.push(*artifact);
            }
        }
    }
    all.sort_by(|a, b| {
        let newer = (b.updated, b.created).cmp(&(a.updated, a.created));
        newer.then_with(|| (&a.title, &a.id).cmp(&(&b.title, &b.id)))
    });
    all
}

pub fn get(data: &Path, key: &Key) -> Option<Artifact> {
    match find(data, key).1 {
        Found::Record(artifact) => Some(*artifact),
        Found::Nothing | Found::Shut => None,
    }
}

/// Keep `artifact`, in the place of the one there was, whose `created`,
/// folder and, with none in `artifact`, edits it has.
pub fn save(data: &Path, artifact: &Artifact) -> Result<(), Refusal> {
    let _turn = turn(data)?;
    put(data, artifact, true).map(|_| ())
}

/// Keep `artifact` unless there is one: whether it was.
fn add(data: &Path, artifact: &Artifact) -> Result<bool, Refusal> {
    let _turn = turn(data)?;
    put(data, artifact, false)
}

fn put(data: &Path, artifact: &Artifact, over: bool) -> Result<bool, Refusal> {
    let mut new = artifact.clone();
    new.schema = SCHEMA;
    let (path, there) = find(data, &artifact.key());
    match there {
        Found::Shut => return Err(shut().into()),
        Found::Record(_) if !over => return Ok(false),
        Found::Record(was) => {
            new.created = was.created;
            new.folder = was.folder;
            new.edits = new.edits.or(was.edits);
        }
        Found::Nothing => new.folder = workspaces::root_key(new.folder),
    }
    write(&path, &new)?;
    Ok(true)
}

/// Take `key` out; one that isn't there is out.
pub fn remove(data: &Path, key: &Key) -> io::Result<()> {
    let _turn = turn(data)?;
    match find(data, key) {
        (_, Found::Nothing) => Ok(()),
        (_, Found::Shut) => Err(shut()),
        (path, Found::Record(_)) => std::fs::remove_file(path),
    }
}

/// Keep `edits` as the user's ones of `key` (none: they are gone).
pub fn keep_edits(data: &Path, key: &Key, edits: Option<Value>) -> io::Result<()> {
    let _turn = turn(data)?;
    let (path, there) = find(data, key);
    let mut artifact = match there {
        Found::Nothing => return Err(io::ErrorKind::NotFound.into()),
        Found::Shut => return Err(shut()),
        Found::Record(artifact) => artifact,
    };
    if artifact.edits == edits {
        return Ok(());
    }
    artifact.edits = edits;
    write(&path, &artifact).map_err(|refusal| match refusal {
        Refusal::Io(error) => error,
        Refusal::TooBig { .. } => io::ErrorKind::FileTooLarge.into(),
    })
}

/// The names of every record there is, of any project.
fn names(data: &Path) -> HashSet<String> {
    let shelves = names_in(&root(data), "").into_iter();
    shelves
        .flat_map(|shelf| names_in(&root(data).join(shelf), ".json"))
        .collect()
}

/// Where the record called `name` is, whatever its project: a conversation
/// can go on in another folder.
fn locate(data: &Path, name: &str) -> Option<(PathBuf, Artifact)> {
    names_in(&root(data), "").into_iter().find_map(|shelf| {
        let path = root(data).join(shelf).join(format!("{name}.json"));
        match read(&path) {
            Found::Record(artifact) => Some((path, *artifact)),
            Found::Nothing | Found::Shut => None,
        }
    })
}

/// What became of a record with its conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Followed {
    Written,
    /// It had that already.
    Same,
    /// It isn't in the library any more.
    Gone,
}

/// Its conversation, as it is now.
#[derive(Clone)]
struct Origin {
    session: PathBuf,
    title: String,
}

/// The record called `name` has what `seen` says from now on, when it is
/// there: one taken out stays out.
fn follow(
    data: &Path,
    name: &str,
    seen: &Snapshot,
    from: &Origin,
    when: u64,
) -> Result<Followed, Refusal> {
    let _turn = turn(data)?;
    let Some((path, mut artifact)) = locate(data, name) else {
        return Ok(Followed::Gone);
    };
    if shows(&artifact, seen) {
        return Ok(Followed::Same);
    }
    artifact.version = seen.version;
    artifact.kind = seen.kind.clone();
    artifact.title = seen.title.clone();
    artifact.spec = seen.spec.clone();
    artifact.session = Some(from.session.clone());
    if !from.title.is_empty() {
        artifact.conversation = from.title.clone();
    }
    artifact.updated = when;
    write(&path, &artifact)?;
    Ok(Followed::Written)
}

/// Whether `artifact` is what `seen` says.
fn shows(artifact: &Artifact, seen: &Snapshot) -> bool {
    artifact.version == seen.version
        && artifact.kind == seen.kind
        && artifact.title == seen.title
        && artifact.spec == seen.spec
}

/// The conversation of the record called `name` is in `session` now, unless
/// the file it says is still there (one can be spelled in two ways).
fn moved_to(data: &Path, name: &str, session: &Path) -> io::Result<()> {
    let _turn = turn(data)?;
    let Some((path, mut artifact)) = locate(data, name) else {
        return Ok(());
    };
    let there = |file: &PathBuf| file == session || file.exists();
    if artifact.session.as_ref().is_some_and(there) || !session.exists() {
        return Ok(());
    }
    artifact.session = Some(session.to_path_buf());
    match write(&path, &artifact) {
        Err(Refusal::Io(error)) => Err(error),
        _ => Ok(()),
    }
}
