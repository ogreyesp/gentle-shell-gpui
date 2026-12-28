//! The files of the library: one for each artifact, in the app's data folder
//! (`<data>/artifacts/<folder>/<name>.json`, `gentle_core::artifacts`). Both
//! names are 16 hex digits made of the project's folder and of the
//! conversation's file name with the artifact's id, so nothing they are
//! called leaves the folder. A record is written whole; one that can't be
//! read, or is from a newer app, is left as it is. Who changes one holds
//! `<data>/artifacts/lock` meanwhile: two copies of the app lose nothing.
//! There is one record for each surface of a conversation, whatever folder it
//! goes on in: it moves to the one it is saved or followed from.
//!
//! These block: they are for a thread that isn't the interface's.
//! [`Kept`] is what the library has of one conversation, and [`bring_pins`]
//! the pins there were before it.

use std::collections::HashSet;
use std::fs::{File, TryLockError};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gentle_core::artifacts::{Artifact, Key, MAX_BYTES, Machine, SCHEMA};
use gentle_core::genui::Snapshot;
use gpui_kit::{App, Global};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::features::{genui, workspaces};

pub mod desk;
mod kept;
mod pins;
#[cfg(test)]
pub(crate) mod tests;

pub use kept::{Done, Kept, Outcome, write_out};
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

/// This app changed the library: whoever calls [`save`] or [`remove`] says
/// so.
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
pub fn record_name(file: &str, id: &str) -> String {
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

/// Where the records called `name` are, in any project, the last updated
/// first. There is one, but for a move that was cut short halfway. One that
/// can't be read is an error: nothing is written beside it.
fn copies(data: &Path, name: &str) -> io::Result<Vec<(PathBuf, Artifact)>> {
    let mut found = Vec::new();
    for shelf in names_in(&root(data), "") {
        let path = root(data).join(shelf).join(format!("{name}.json"));
        match read(&path) {
            Found::Record(artifact) => found.push((path, *artifact)),
            Found::Shut => return Err(shut()),
            Found::Nothing => {}
        }
    }
    found.sort_by_key(|(_, artifact)| std::cmp::Reverse(artifact.updated));
    Ok(found)
}

fn name_of(key: &Key) -> String {
    record_name(&key.file, &key.id)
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

/// Write `artifact` in `path`, whole or not at all. The user's changes don't
/// count for the most one takes: they are the last thing to refuse.
fn write(path: &Path, artifact: &Artifact) -> Result<(), Refusal> {
    let text = serde_json::to_string(artifact).map_err(io::Error::from)?;
    let edits = artifact.edits.as_ref().map_or(0, |it| it.to_string().len());
    let size = (text.len() - edits) as u64;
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
    // On the disk before it has its name: a power cut can't leave it empty.
    let written = File::create(&half).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    let written = written.and_then(|()| std::fs::rename(&half, path));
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
    let mut copies = copies(data, &name_of(key)).ok()?.into_iter();
    copies.next().map(|(_, artifact)| artifact)
}

/// How saving one went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Put {
    /// It is there now, new or as it is now.
    Written,
    /// It was there, in that folder.
    There,
}

/// Keep `artifact`, in the place of the one there was, whose `created` and,
/// with none in `artifact`, edits it has.
pub fn save(data: &Path, artifact: &Artifact) -> Result<(), Refusal> {
    let _turn = turn(data)?;
    let there = copies(data, &name_of(&artifact.key()))?;
    place(data, artifact, there)
}

/// Keep `artifact` unless there is one in any folder: whether it was.
fn add(data: &Path, artifact: &Artifact) -> Result<bool, Refusal> {
    let _turn = turn(data)?;
    let there = copies(data, &name_of(&artifact.key()))?;
    if !there.is_empty() {
        return Ok(false);
    }
    place(data, artifact, there).map(|()| true)
}

/// Keep `artifact` unless there is one in its folder.
fn save_here(data: &Path, artifact: &Artifact) -> Result<Put, Refusal> {
    let _turn = turn(data)?;
    let there = copies(data, &name_of(&artifact.key()))?;
    match there.first() {
        Some((path, _)) if is_on(path, &shelves(data, &artifact.folder)) => Ok(Put::There),
        _ => place(data, artifact, there).map(|()| Put::Written),
    }
}

fn is_on(path: &Path, shelves: &[PathBuf]) -> bool {
    path.parent()
        .is_some_and(|own| shelves.iter().any(|shelf| shelf == own))
}

/// Write `artifact` in its folder in the place of `there`, its [`copies`].
/// Those in others go once it is written: it is never in none.
fn place(data: &Path, artifact: &Artifact, there: Vec<(PathBuf, Artifact)>) -> Result<(), Refusal> {
    let mut new = artifact.clone();
    new.schema = SCHEMA;
    let shelves = shelves(data, &artifact.folder);
    let own = there.iter().find(|(path, _)| is_on(path, &shelves));
    let path = match own {
        Some((path, was)) => {
            new.folder = was.folder.clone();
            path.clone()
        }
        None => {
            new.folder = workspaces::root_key(new.folder);
            let name = name_of(&artifact.key());
            shelves[0].join(format!("{name}.json"))
        }
    };
    if let Some((_, was)) = there.first() {
        new.created = was.created;
        new.edits = new.edits.or_else(|| was.edits.clone());
    }
    write(&path, &new)?;
    Ok(leave_only(&path, &there)?)
}

/// The one in `path` is written: the other copies go.
fn leave_only(path: &Path, there: &[(PathBuf, Artifact)]) -> io::Result<()> {
    for (other, _) in there.iter().filter(|(other, _)| other != path) {
        std::fs::remove_file(other)?;
    }
    Ok(())
}

/// Take `key` out; one that isn't there is out.
pub fn remove(data: &Path, key: &Key) -> io::Result<()> {
    let _turn = turn(data)?;
    for (path, _) in copies(data, &name_of(key))? {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Keep `edits` as the user's ones of the record called `name` (none: they
/// are gone).
pub fn keep_edits(data: &Path, name: &str, edits: Option<Value>) -> io::Result<()> {
    change_edits(data, name, |_| Some(edits))
}

/// Take away those of the record called `name` if they are `mark`'s.
fn settle_edits(data: &Path, name: &str, mark: &desk::Mark) -> io::Result<()> {
    change_edits(data, name, |edits| {
        let its = edits.as_ref().and_then(desk::Mark::of);
        its.is_some_and(|its| its.is_in(mark)).then_some(None)
    })
}

/// `change` says what the user's changes of a record are from now on, or that
/// they stay.
fn change_edits(
    data: &Path,
    name: &str,
    change: impl FnOnce(&Option<Value>) -> Option<Option<Value>>,
) -> io::Result<()> {
    let _turn = turn(data)?;
    let there = copies(data, name)?;
    let (path, mut artifact) = there.first().cloned().ok_or(io::ErrorKind::NotFound)?;
    let Some(edits) = change(&artifact.edits) else {
        return Ok(());
    };
    if artifact.edits == edits {
        return Ok(());
    }
    artifact.edits = edits;
    write(&path, &artifact).map_err(|refusal| match refusal {
        Refusal::Io(error) => error,
        Refusal::TooBig { .. } => io::ErrorKind::FileTooLarge.into(),
    })?;
    leave_only(&path, &there)
}

/// The names of every record there is, of any project.
fn names(data: &Path) -> HashSet<String> {
    let shelves = names_in(&root(data), "").into_iter();
    shelves
        .flat_map(|shelf| names_in(&root(data).join(shelf), ".json"))
        .collect()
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
pub struct Origin {
    /// Its file.
    pub session: PathBuf,
    /// The one that has it, when it isn't this one.
    pub machine: Option<Machine>,
    /// Its project's.
    pub folder: PathBuf,
    pub title: String,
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
    let there = copies(data, name)?;
    let Some((path, artifact)) = there.first() else {
        return Ok(Followed::Gone);
    };
    let here = is_on(path, &shelves(data, &from.folder));
    if shows(artifact, seen) && here {
        return Ok(Followed::Same);
    }
    let mut artifact = artifact.clone();
    artifact.folder = from.folder.clone();
    artifact.version = seen.version;
    artifact.kind = seen.kind.clone();
    artifact.title = seen.title.clone();
    artifact.spec = seen.spec.clone();
    artifact.session = Some(from.session.clone());
    artifact.machine = from.machine.clone();
    if !from.title.is_empty() {
        artifact.conversation = from.title.clone();
    }
    artifact.updated = when;
    place(data, &artifact, there)?;
    Ok(Followed::Written)
}

/// Whether `artifact` is what `seen` says.
fn shows(artifact: &Artifact, seen: &Snapshot) -> bool {
    artifact.version == seen.version
        && artifact.kind == seen.kind
        && artifact.title == seen.title
        && artifact.spec == seen.spec
}

/// The conversation of the record called `name` is where `from` says now,
/// unless the file the record says is still there (one can be spelled in two
/// ways); and so is its project, if the one it says was renamed or is gone.
/// The record as it is now.
fn moved_to(data: &Path, name: &str, from: &Origin) -> Result<Option<Artifact>, Refusal> {
    let is_due = |artifact: &Artifact| {
        let there = |file: &PathBuf| *file == from.session || file.exists();
        let file = match &from.machine {
            Some(_) => artifact.machine != from.machine,
            None => !artifact.session.as_ref().is_some_and(there) && from.session.exists(),
        };
        (file, !artifact.folder.is_dir() && from.folder.is_dir())
    };
    // Only looking doesn't take anybody's turn.
    let first = |there: &[(PathBuf, Artifact)]| there.first().map(|(_, it)| it.clone());
    let now = first(&copies(data, name)?);
    if now.as_ref().is_none_or(|it| is_due(it) == (false, false)) {
        return Ok(now);
    }
    let _turn = turn(data)?;
    let there = copies(data, name)?;
    let Some(mut artifact) = first(&there) else {
        return Ok(None);
    };
    let (file, project) = is_due(&artifact);
    if file {
        artifact.session = Some(from.session.clone());
        artifact.machine = from.machine.clone();
    }
    if project {
        artifact.folder = from.folder.clone();
    }
    place(data, &artifact, there)?;
    Ok(Some(artifact))
}
