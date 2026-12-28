//! The surfaces that were pinned before there was a library: they go in it,
//! once. One reading of their conversations, in the background, brings them
//! (`genui-pins.json` says which); those it can't read here (a path of WSL or
//! of another machine, a file too long) wait for their conversation to be
//! opened. `<data>/artifacts/pins.json` says that it was done, which wait and
//! which were seen: `{"schema": 1, "waiting": {"<session file's name>": ["id",
//! …]}, "seen": {…}}`. One that has no record and wasn't seen was pinned since
//! by a version from before the library: it goes in as those that wait. One
//! that is taken out is seen.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead as _};
use std::path::{Path, PathBuf};

use gentle_core::artifacts::SCHEMA;
use gentle_core::transcript::Transcript;
use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::kept::fitting;
use super::{Origin, Refusal, add, changed, data_dir, now, root, seconds, turn, write_text};
use crate::features::genui::{self, Told};
use crate::features::sessions;

/// Surfaces by the name of their session file.
type ByName = BTreeMap<String, Vec<String>>;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Pins {
    schema: u32,
    waiting: ByName,
    /// None in a file from before it was noted.
    #[serde(default)]
    seen: Option<ByName>,
}

fn file(data: &Path) -> PathBuf {
    root(data).join("pins.json")
}

/// This run of the app looked already.
struct Looked;

impl Global for Looked {}

/// Bring them, off the UI thread, the first time this run of the app asks.
pub fn adopt(cx: &mut App) {
    if cx.has_global::<Looked>() {
        return;
    }
    let Some(data) = data_dir(cx) else { return };
    cx.set_global(Looked);
    cx.spawn(async move |cx| {
        let bring = cx.background_executor().spawn(async move { bring(&data) });
        if bring.await > 0 {
            cx.update(changed);
        }
    })
    .detach();
}

/// Bring what was pinned, unless it was done: how many. What can't be written
/// waits for its conversation; if the list can't be read, it is tried again
/// the next time the app starts.
pub(super) fn bring(data: &Path) -> usize {
    if !matches!(file(data).try_exists(), Ok(false)) {
        if let Err(error) = turn(data).and_then(|_turn| note_seen(data)) {
            eprintln!("gentle-shell-gpui: could not note the pinned surfaces: {error}");
        }
        return 0;
    }
    let Ok(pinned) = pinned(data) else { return 0 };
    let seen = Some(by_name(&pinned));
    let mut brought = 0;
    let mut waiting = ByName::new();
    for (session, ids) in pinned {
        let Some(name) = session.file_name() else {
            continue;
        };
        let found = match session.exists() {
            true => of_conversation(data, &session, &ids),
            // Deleted: there is nothing to read.
            false if session.parent().is_some_and(Path::is_dir) => continue,
            false => None,
        };
        let Some((from, when, found)) = found else {
            // One conversation can be there under two spellings of its path.
            let name = name.to_string_lossy().into_owned();
            waiting.entry(name).or_default().extend(ids);
            continue;
        };
        for told in found {
            match fitting(&told, &from, when, |record| add(data, record)).0 {
                Ok(added) => brought += usize::from(added),
                Err(Refusal::TooBig { .. }) => {}
                // Its record is there, and can't be read. Trying it at each
                // start would bring back what was taken out of the others.
                Err(Refusal::Io(error)) if error.kind() == io::ErrorKind::InvalidData => {}
                Err(Refusal::Io(error)) => {
                    eprintln!("gentle-shell-gpui: could not keep a pinned surface: {error}");
                    let name = name.to_string_lossy().into_owned();
                    waiting.entry(name).or_default().push(told.seen.id);
                }
            }
        }
    }
    let pins = Pins {
        schema: SCHEMA,
        waiting,
        seen,
    };
    if let Err(error) = turn(data).and_then(|_turn| write_pins(data, &pins)) {
        eprintln!("gentle-shell-gpui: could not note the pinned surfaces: {error}");
    }
    brought
}

fn write_pins(data: &Path, pins: &Pins) -> io::Result<()> {
    write_text(&file(data), &serde_json::to_string(pins)?)
}

/// The surfaces `genui-pins.json` lists, by session file, without the app's
/// own.
fn pinned(data: &Path) -> io::Result<HashMap<PathBuf, Vec<String>>> {
    let text = match std::fs::read_to_string(data.join("genui-pins.json")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HashMap::new()),
        text => text?,
    };
    let kept: Value = serde_json::from_str(&text).unwrap_or_default();
    let sessions = kept["sessions"].as_object().into_iter().flatten();
    let own = |id: &&str| !id.contains(':');
    let ids = |ids: &Value| -> Vec<String> {
        let ids = ids.as_array().into_iter().flatten();
        let ids = ids.filter_map(Value::as_str).filter(own);
        ids.map(str::to_string).collect()
    };
    let sessions = sessions
        .map(|(session, listed)| (PathBuf::from(session), ids(listed)))
        .filter(|(_, ids)| !ids.is_empty());
    Ok(sessions.collect())
}

fn by_name(pinned: &HashMap<PathBuf, Vec<String>>) -> ByName {
    let mut all = ByName::new();
    for (session, ids) in pinned {
        if let Some(name) = session.file_name() {
            let name = name.to_string_lossy().into_owned();
            all.entry(name).or_default().extend(ids.iter().cloned());
        }
    }
    all
}

/// The surfaces `ids` as the conversation in `session` shows them, with the
/// changes it keeps, and since when; `None` when it can't be read.
fn of_conversation(
    data: &Path,
    session: &Path,
    ids: &[String],
) -> Option<(Origin, u64, Vec<Told>)> {
    let messages = sessions::resumed_messages(session)?;
    let mut transcript = Transcript::default();
    transcript.load_messages(&messages);
    let unsent = genui::unsent_edits(data, session);
    let told = |id: &String| Told::of(&transcript.items, id, unsent.get(id));
    let shown: Vec<Told> = ids.iter().filter_map(told).collect();
    let folder = match shown.is_empty() {
        true => PathBuf::new(),
        false => cwd(session)?,
    };
    let from = Origin {
        session: session.to_path_buf(),
        machine: None,
        folder,
        title: sessions::file_title(session).unwrap_or_default(),
    };
    let written = std::fs::metadata(session).and_then(|file| file.modified());
    let when = written.map_or_else(|_| now(), seconds);
    Some((from, when, shown))
}

/// The folder a session file says it is of, in its first line.
fn cwd(session: &Path) -> Option<PathBuf> {
    let mut line = String::new();
    io::BufReader::new(std::fs::File::open(session).ok()?)
        .read_line(&mut line)
        .ok()?;
    let header: Value = serde_json::from_str(&line).ok()?;
    header["cwd"].as_str().map(PathBuf::from)
}

fn read_pins(data: &Path) -> Option<Pins> {
    let text = std::fs::read_to_string(file(data)).ok()?;
    let pins = serde_json::from_str::<Pins>(&text).ok()?;
    (pins.schema <= SCHEMA).then_some(pins)
}

/// The surfaces that wait for the conversation whose file is called `name`.
pub(super) fn waiting(data: &Path, name: &str) -> Vec<String> {
    let mut pins = read_pins(data);
    pins.as_mut()
        .and_then(|pins| pins.waiting.remove(name))
        .unwrap_or_default()
}

/// Those pinned in it that nobody saw: with no record, they are to go in.
pub(super) fn unseen(data: &Path, name: &str) -> Vec<String> {
    let Some(seen) = read_pins(data).and_then(|pins| pins.seen) else {
        return Vec::new();
    };
    let all = pinned(data).map(|pinned| by_name(&pinned));
    let mut ids = all.unwrap_or_default().remove(name).unwrap_or_default();
    ids.retain(|id| !lists(&seen, name, id));
    ids
}

fn lists(all: &ByName, name: &str, id: &str) -> bool {
    all.get(name)
        .is_some_and(|ids| ids.iter().any(|it| it == id))
}

fn take(all: &mut ByName, name: &str, id: &str) {
    if let Some(ids) = all.get_mut(name) {
        ids.retain(|it| it != id);
        if ids.is_empty() {
            all.remove(name);
        }
    }
}

/// A file from before the seen ones were noted: those there are were. One
/// that is out can't be told from one pinned since.
fn note_seen(data: &Path) -> io::Result<()> {
    match read_pins(data) {
        Some(mut pins) if pins.seen.is_none() => {
            pins.seen = Some(by_name(&pinned(data)?));
            write_pins(data, &pins)
        }
        _ => Ok(()),
    }
}

/// `id` of that conversation went in: it doesn't wait any more.
pub(super) fn settle(data: &Path, name: &str, id: &str) -> io::Result<()> {
    let _turn = turn(data)?;
    note(data, name, id)
}

/// `id` of that conversation went in, or is taken out: it isn't brought
/// (again) while it is pinned. The library is the caller's to change.
pub(super) fn note(data: &Path, name: &str, id: &str) -> io::Result<()> {
    let Some(mut pins) = read_pins(data) else {
        return Ok(());
    };
    let was = pins.clone();
    take(&mut pins.waiting, name, id);
    let now = pinned(data).map(|pinned| by_name(&pinned)).ok();
    // While that can't be read, it may be.
    let is_pinned = now.as_ref().is_none_or(|now| lists(now, name, id));
    pins.seen = pins.seen.or(now);
    if let Some(seen) = &mut pins.seen {
        take(seen, name, id);
        if is_pinned {
            seen.entry(name.into()).or_default().push(id.into());
        }
    }
    match pins == was {
        true => Ok(()),
        false => write_pins(data, &pins),
    }
}
