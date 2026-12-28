//! The user's databases, only to look at them: their tables and what each one
//! has, their diagram, and queries whose rows the viewer of tables shows.
//! What a database is, and what the editor offers, is `gentle_core::db`'s.
//!
//! [`drivers`] speaks to each engine, [`secrets`] keeps the passwords and
//! [`store`] the rest of a connection; [`link`] has the one thread of each
//! open connection, and [`kept`] what comes back the next time, where nothing
//! connects nor runs by itself. [`DatabaseView`] draws it, in a pane or in a
//! window of its own ([`open_window`]); where it is, is
//! `workspace/databases.rs`'s.

use std::rc::Rc;

use gpui_kit::{App, AppContext as _, Entity};

use crate::shared::language;
use crate::shared::pane::{PaneItem, PaneKind};

mod diagram;
mod drivers;
mod editor;
mod fill;
mod kept;
mod link;
mod secrets;
mod store;
#[cfg(test)]
pub(crate) mod tests;
mod view;
mod window;

pub use view::{DatabaseEvent, DatabaseView, Place};
pub use window::{close as close_window, open as open_window};

/// A pane with the databases of this app.
pub fn open(cx: &mut App) -> PaneItem {
    let view = cx.new(DatabaseView::new);
    pane_item(view, cx)
}

/// The pane that shows `view`.
pub fn pane_item(view: Entity<DatabaseView>, cx: &App) -> PaneItem {
    PaneItem {
        kind: PaneKind::Database,
        focus: view.read(cx).focus(),
        view: view.into(),
        title: Rc::new(|cx| language::text(cx, "workspace.pane_kind.database").into()),
        // What is written is kept as it is written.
        unsaved: None,
    }
}
