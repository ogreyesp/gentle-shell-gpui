//! The user's unsent changes to what the library keeps, on their way to the
//! records. One rule for all of them: the record has them (or this, until it
//! is written) from when they are made in the library until the live surface
//! of their conversation has taken them and its own file has them. Whoever
//! draws one from the library leaves them here (`genui/saved.rs`); the tab
//! with the live one takes them from here and from the record, and crosses
//! them out (`genui/lent.rs`). Nobody else moves them, and nothing here sends
//! them.
//!
//! What is written is `{"kind", "version", "base", "working"}`, as a
//! conversation keeps its own, with `from`, what the user had before changing
//! it here, when it wasn't `base`; and [`Mark`], by which one that was taken
//! isn't taken again.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, BorrowAppContext as _, Global};
use serde_json::{Value, json};

use super::kept::hold;
use super::{data_dir, keep_edits, now, settle_edits};
use crate::shared::{language, ui};

/// Which changes these are: a series for each time somebody begins to change
/// one, and how many times it was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub series: String,
    pub nth: u64,
}

impl Mark {
    pub fn new() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let nth = LAST.fetch_add(1, Ordering::Relaxed);
        Self {
            series: format!("{:x}-{:x}-{nth:x}", now(), std::process::id()),
            nth: 0,
        }
    }

    /// The one `edits` has.
    pub fn of(edits: &Value) -> Option<Self> {
        Some(Self {
            series: edits["series"].as_str()?.to_string(),
            nth: edits["nth"].as_u64()?,
        })
    }

    pub fn next(&self) -> Self {
        Self {
            series: self.series.clone(),
            nth: self.nth + 1,
        }
    }

    /// Whether `other` has all this has.
    pub fn is_in(&self, other: &Self) -> bool {
        self.series == other.series && self.nth <= other.nth
    }

    pub fn write_in(&self, edits: &mut Value) {
        edits["series"] = json!(self.series);
        edits["nth"] = json!(self.nth);
    }
}

/// What was last said of the changes of one record.
struct Note {
    edits: Option<Value>,
    /// They are crossed out only if the record still has these.
    only: Option<Mark>,
    title: String,
    stamp: u64,
    unwritten: bool,
    /// Why the last try didn't write them.
    failed: Option<String>,
    /// The user knows, and gave them up: there is one try more.
    last: bool,
}

#[derive(Default)]
struct Notes {
    by_name: Mutex<HashMap<String, Note>>,
    /// Held while they are written: the last one said is the last written.
    writing: Mutex<()>,
}

/// Those of this run of the app. Who can take them observes it.
#[derive(Default)]
pub struct Desk {
    notes: Arc<Notes>,
    stamp: u64,
    /// The last of each series that is nowhere any more: a reading of the
    /// disk that began before doesn't bring it back.
    over: HashMap<String, u64>,
}

impl Global for Desk {}

/// What a round of writing left: the title of what couldn't be, and why.
type Failures = Vec<(String, String)>;

impl Notes {
    /// Write all that waits. This blocks.
    fn write(&self, data: &Path) -> Failures {
        let _writing = hold(&self.writing);
        let mut tried = HashMap::new();
        let mut failures = Vec::new();
        loop {
            let next = hold(&self.by_name).iter().find_map(|(name, note)| {
                let due = note.unwritten && tried.get(name) != Some(&note.stamp);
                due.then(|| {
                    let what = (note.edits.clone(), note.only.clone());
                    (name.clone(), note.stamp, what)
                })
            });
            let Some((name, stamp, (edits, only))) = next else {
                return failures;
            };
            tried.insert(name.clone(), stamp);
            let written = match only {
                Some(mark) => settle_edits(data, &name, &mark),
                None => keep_edits(data, &name, edits.clone()),
            };
            // There is nothing to take away from one that isn't there.
            let written = match written {
                Err(error) if edits.is_none() && error.kind() == io::ErrorKind::NotFound => Ok(()),
                written => written,
            };
            let mut notes = hold(&self.by_name);
            let Some(note) = notes.get_mut(&name) else {
                continue;
            };
            let known = note.failed.is_some();
            match written {
                Ok(()) => {
                    note.failed = None;
                    note.unwritten &= note.stamp != stamp;
                }
                Err(error) => {
                    // One taken out of the library never will be.
                    note.unwritten &= error.kind() != io::ErrorKind::NotFound;
                    note.failed = Some(error.to_string());
                    if note.last {
                        notes.remove(&name);
                    } else if !known {
                        failures.push((note.title.clone(), error.to_string()));
                    }
                }
            }
        }
    }
}

impl Desk {
    /// `edits` are those of the record `name` from now on.
    fn say(&mut self, name: &str, title: &str, edits: Option<Value>, only: Option<Mark>) {
        self.stamp += 1;
        let mut notes = hold(&self.notes.by_name);
        let failed = notes.get(name).and_then(|note| note.failed.clone());
        let note = Note {
            edits,
            only,
            title: title.to_string(),
            stamp: self.stamp,
            unwritten: true,
            failed,
            last: false,
        };
        notes.insert(name.to_string(), note);
    }

    fn cross_out(&mut self, mark: &Mark) {
        let last = self.over.entry(mark.series.clone()).or_default();
        *last = (*last).max(mark.nth);
    }

    fn is_over(&self, edits: &Value) -> bool {
        let mark = Mark::of(edits);
        mark.is_some_and(|mark| self.over.get(&mark.series).is_some_and(|n| mark.nth <= *n))
    }
}

/// `edits` are the user's of the record called `name`, of what is called
/// `title`; with none, `mark` says the last ones there were.
pub fn leave(name: &str, title: &str, edits: Option<Value>, mark: &Mark, cx: &mut App) {
    if !cx.has_global::<Desk>() {
        // Quitting exits with nothing on its way.
        cx.on_app_quit(|cx| {
            flush(cx);
            async {}
        })
        .detach();
    }
    cx.default_global::<Desk>();
    cx.update_global::<Desk, _>(|desk, _| {
        if edits.is_none() {
            desk.cross_out(mark);
        }
        desk.say(name, title, edits, None);
    });
    write(cx);
}

/// A live surface has those of `mark`, and its own file does: the record
/// needs them no more. Others made since stay.
pub fn settle(name: &str, mark: &Mark, cx: &mut App) {
    cx.default_global::<Desk>();
    cx.update_global::<Desk, _>(|desk, _| {
        desk.cross_out(mark);
        let newer = hold(&desk.notes.by_name).get(name).is_some_and(|note| {
            let its = note.edits.as_ref().and_then(Mark::of);
            its.is_some_and(|its| !its.is_in(mark))
        });
        if !newer {
            desk.say(name, "", None, Some(mark.clone()));
        }
    });
    write(cx);
}

/// The user closes what couldn't be written for the record `name`, knowing it.
pub fn try_last(name: &str, cx: &mut App) {
    if !cx.has_global::<Desk>() {
        return;
    }
    if let Some(note) = hold(&cx.global::<Desk>().notes.by_name).get_mut(name) {
        note.last = true;
    }
    write(cx);
}

/// Forget what waits for the record `name`: the user takes it out.
pub fn forget(name: &str, cx: &App) {
    if let Some(desk) = cx.try_global::<Desk>() {
        hold(&desk.notes.by_name).remove(name);
    }
}

/// The changes the record `name` has, when the disk says `read`.
pub fn current(name: &str, read: Option<Value>, cx: &App) -> Option<Value> {
    let Some(desk) = cx.try_global::<Desk>() else {
        return read;
    };
    let notes = hold(&desk.notes.by_name);
    match notes.get(name).filter(|note| note.unwritten) {
        Some(note) => note.edits.clone(),
        None => read.filter(|edits| !desk.is_over(edits)),
    }
}

/// Why the changes of the record `name` aren't in it, if they should.
pub fn has_failed(name: &str, cx: &App) -> bool {
    let desk = cx.try_global::<Desk>();
    desk.is_some_and(|desk| {
        let notes = hold(&desk.notes.by_name);
        notes.get(name).is_some_and(|note| note.failed.is_some())
    })
}

/// What was left since the last call with this `seen` for the records that
/// are `wanted`, by their names.
pub fn left_since(seen: &mut u64, wanted: impl Fn(&str) -> bool, cx: &App) -> Vec<(String, Value)> {
    let Some(desk) = cx.try_global::<Desk>() else {
        return Vec::new();
    };
    let last = std::mem::replace(seen, desk.stamp);
    let notes = hold(&desk.notes.by_name);
    let new = notes.iter();
    let new = new.filter(|(name, note)| note.stamp > last && wanted(name));
    new.filter_map(|(name, note)| Some((name.clone(), note.edits.clone()?)))
        .collect()
}

/// Have what waits written in the background, and say what can't be.
fn write(cx: &mut App) {
    let (Some(data), notes) = (data_dir(cx), cx.global::<Desk>().notes.clone()) else {
        return;
    };
    cx.spawn(async move |cx| {
        let work = async move { notes.write(&data) };
        let failures = cx.background_executor().spawn(work).await;
        if !failures.is_empty() {
            cx.update(|cx| tell(failures, cx));
        }
    })
    .detach();
}

/// Write what waits now: the app quits.
pub fn flush(cx: &App) {
    if let (Some(data), Some(desk)) = (data_dir(cx), cx.try_global::<Desk>()) {
        desk.notes.write(&data);
    }
}

fn tell(failures: Failures, cx: &mut App) {
    let text = language::text(cx, "genui.saved.not_kept");
    let Some(main) = ui::main_window(cx) else {
        return;
    };
    let _ = main.update(cx, |_, window, cx| {
        for (title, error) in failures {
            let said = text.replace("{name}", &title).replace("{error}", &error);
            window.push_notification(Notification::warning(said), cx);
        }
    });
}
