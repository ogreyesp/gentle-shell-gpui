//! The library of a project: what was kept of its conversations' surfaces,
//! diagrams and tables, to open it without them. [`store`] reads and writes
//! the records; [`ArtifactsView`] lists them, in a pane of the workspace or in
//! a window of its own ([`open_window`]). The workspace moves it from one to
//! the other and opens what is asked of it (`workspace/artifacts.rs`); one
//! open without its conversation is drawn by `genui/saved.rs`.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gentle_core::artifacts::Artifact;
use gentle_core::usage::time;
use gpui_kit::{App, AppContext as _, Entity};

use crate::features::{usage, workspace};
use crate::shared::language;
use crate::shared::pane::{PaneItem, PaneKind};

pub mod store;
#[cfg(test)]
pub(crate) mod tests;
mod view;
mod window;

pub use view::{ArtifactsEvent, ArtifactsView, Place, Where, kind_name};
pub use window::{close as close_window, open as open_window};

/// The library of `folder`, in a pane.
pub fn open(folder: PathBuf, cx: &mut App) -> PaneItem {
    let view = cx.new(|cx| ArtifactsView::new(folder, cx));
    pane_item(view, cx)
}

/// The pane that shows `view`.
pub fn pane_item(view: Entity<ArtifactsView>, cx: &App) -> PaneItem {
    let titled = view.clone();
    PaneItem {
        kind: PaneKind::Artifacts,
        focus: view.read(cx).focus(),
        view: view.into(),
        title: Rc::new(move |cx| titled.read(cx).title(cx)),
        unsaved: None,
    }
}

/// What `artifact` is called: a thing without a title goes by its kind.
pub fn title(artifact: &Artifact, cx: &App) -> String {
    match artifact.title.trim() {
        "" => kind_name(&artifact.kind, cx),
        title => title.to_string(),
    }
}

/// What is known here of a conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conversation {
    /// It can be opened.
    Here,
    /// It isn't there any more.
    Gone,
    /// It is in the machine of this name, which isn't asked.
    Elsewhere(String),
    /// Its file is out of this computer's sight.
    Unseen,
}

/// What is known of the conversation of `artifact`.
pub fn conversation(artifact: &Artifact) -> Conversation {
    if let Some(machine) = &artifact.machine {
        return Conversation::Elsewhere(machine.name.clone());
    }
    match artifact.session.as_deref() {
        None => Conversation::Gone,
        Some(file) if workspace::may_resume(file, &artifact.folder) => Conversation::Here,
        Some(file) if is_deleted(file) => Conversation::Gone,
        Some(_) => Conversation::Unseen,
    }
}

/// Whether the conversation's file isn't there any more. One whose folder
/// isn't either is out of this computer's sight (WSL, a container).
pub fn is_deleted(file: &Path) -> bool {
    !file.exists() && file.parent().is_some_and(Path::is_dir)
}

/// `secs` since 1970 as the day and the time here: "28 dic 2026, 0:12".
pub fn written_on(secs: u64, cx: &App) -> String {
    let text = |key: &'static str| language::text(cx, key);
    let (ms, offset) = (secs as i64 * 1000, usage::local_offset_secs());
    let day = time::local_day(ms, offset);
    let (year, ..) = time::civil_from_days(day);
    let date = time::short_date(day, &text);
    let clock = time::clock_text(ms, offset, &text);
    format!("{date}{}{year}, {clock}", text("date.full.before_year"))
}
