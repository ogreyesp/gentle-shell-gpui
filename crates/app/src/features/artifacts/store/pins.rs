//! The surfaces that were pinned before there was a library: they go in it,
//! once. One reading of their conversations, in the background, brings them
//! (`genui-pins.json` says which); those it can't read here (a path of WSL or
//! of another machine, a file too long) wait for their conversation to be
//! opened. `<data>/artifacts/pins.json` says that it was done, and which wait:
//! `{"schema": 1, "waiting": {"<session file's name>": ["id", …]}}`.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead as _};
use std::path::{Path, PathBuf};

use gentle_core::artifacts::{Artifact, SCHEMA};
use gentle_core::transcript::Transcript;
use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Refusal, add, changed, data_dir, now, root, seconds, turn, write_text};
use crate::features::{genui, sessions};

#[derive(Serialize, Deserialize)]
struct Pins {
    schema: u32,
    waiting: BTreeMap<String, Vec<String>>,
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
        return 0;
    }
    let pinned = match std::fs::read_to_string(data.join("genui-pins.json")) {
        Ok(text) => pinned(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => HashMap::new(),
        Err(_) => return 0,
    };
    let mut brought = 0;
    let mut waiting: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (session, ids) in pinned {
        let Some(name) = session.file_name() else {
            continue;
        };
        let found = match session.exists() {
            true => of_conversation(&session, &ids),
            // Deleted: there is nothing to read.
            false if session.parent().is_some_and(Path::is_dir) => continue,
            false => None,
        };
        let Some(found) = found else {
            // One conversation can be there under two spellings of its path.
            let name = name.to_string_lossy().into_owned();
            waiting.entry(name).or_default().extend(ids);
            continue;
        };
        for artifact in found {
            match add(data, &artifact) {
                Ok(added) => brought += usize::from(added),
                Err(Refusal::TooBig { .. }) => {}
                // Its record is there, and can't be read. Trying it at each
                // start would bring back what was taken out of the others.
                Err(Refusal::Io(error)) if error.kind() == io::ErrorKind::InvalidData => {}
                Err(Refusal::Io(error)) => {
                    eprintln!("gentle-shell-gpui: could not keep a pinned surface: {error}");
                    let name = name.to_string_lossy().into_owned();
                    waiting.entry(name).or_default().push(artifact.id);
                }
            }
        }
    }
    let pins = Pins {
        schema: SCHEMA,
        waiting,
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
fn pinned(text: &str) -> HashMap<PathBuf, Vec<String>> {
    let kept: Value = serde_json::from_str(text).unwrap_or_default();
    let sessions = kept["sessions"].as_object().into_iter().flatten();
    let own = |id: &&str| !id.contains(':');
    let ids = |ids: &Value| -> Vec<String> {
        let ids = ids.as_array().into_iter().flatten();
        let ids = ids.filter_map(Value::as_str).filter(own);
        ids.map(str::to_string).collect()
    };
    sessions
        .map(|(session, listed)| (PathBuf::from(session), ids(listed)))
        .filter(|(_, ids)| !ids.is_empty())
        .collect()
}

/// The surfaces `ids` as the conversation in `session` last showed them;
/// `None` when it can't be read.
fn of_conversation(session: &Path, ids: &[String]) -> Option<Vec<Artifact>> {
    let messages = sessions::resumed_messages(session)?;
    let mut transcript = Transcript::default();
    transcript.load_messages(&messages);
    let shown = genui::latest(&transcript.items, |id| ids.iter().any(|pin| pin == id));
    if shown.is_empty() {
        return Some(Vec::new());
    }
    let folder = cwd(session)?;
    let conversation = sessions::file_title(session).unwrap_or_default();
    let written = std::fs::metadata(session).and_then(|file| file.modified());
    let when = written.map_or_else(|_| now(), seconds);
    let artifact = |surface: gentle_core::genui::Snapshot| Artifact {
        schema: SCHEMA,
        id: surface.id,
        kind: surface.kind,
        title: surface.title,
        version: surface.version,
        spec: surface.spec,
        edits: None,
        folder: folder.clone(),
        session: Some(session.to_path_buf()),
        machine: None,
        conversation: conversation.clone(),
        created: when,
        updated: when,
    };
    Some(shown.into_values().map(artifact).collect())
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

/// `id` of that conversation went in: it doesn't wait any more.
pub(super) fn settle(data: &Path, name: &str, id: &str) -> io::Result<()> {
    let _turn = turn(data)?;
    let Some(mut pins) = read_pins(data) else {
        return Ok(());
    };
    let Some(ids) = pins.waiting.get_mut(name) else {
        return Ok(());
    };
    ids.retain(|waiting| waiting != id);
    if ids.is_empty() {
        pins.waiting.remove(name);
    }
    write_pins(data, &pins)
}
