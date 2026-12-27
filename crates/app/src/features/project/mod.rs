//! The project's screen: what a folder gives its agents, what it takes of the
//! context, and turning it on and off. The rules are `gentle_core`'s
//! (`project_inventory`); [`data`] reads and writes the files, never on the
//! UI thread. [`ProjectView`] draws it, in a pane of the workspace or in a
//! window of its own ([`open_window`]); the workspace moves it from one to
//! the other and restarts its agents (`workspace/project_screen.rs`).

use std::rc::Rc;

use gpui_kit::{App, Entity};

use crate::shared::pane::{PaneItem, PaneKind};

pub mod data;
mod skills_off;
#[cfg(test)]
pub(crate) mod tests;
mod view;
mod window;

pub use skills_off::install_extension;
pub use view::{Conversation, Place, ProjectEvent, ProjectView};
pub use window::{close as close_window, open as open_window};

/// The pane that shows `view`.
pub fn pane_item(view: Entity<ProjectView>, cx: &App) -> PaneItem {
    let (titled, probed) = (view.clone(), view.clone());
    PaneItem {
        kind: PaneKind::Project,
        focus: view.read(cx).focus(),
        view: view.into(),
        title: Rc::new(move |cx| titled.read(cx).title(cx)),
        unsaved: Some(Rc::new(move |cx| probed.read(cx).unsaved())),
    }
}
