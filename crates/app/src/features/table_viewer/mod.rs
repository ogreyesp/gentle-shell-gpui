//! The viewer of tables: a CSV of any size, or a table of a conversation,
//! seen through a search, filters and an order, with a summary of each
//! column and its groups. What is asked and answered, and what goes in
//! words, is `gentle_core`'s (`table_query`, `table_ask`, `tabular`);
//! [`TableView`] draws it over whoever gives the rows ([`TableData`]), which
//! only `engine.rs` knows: DuckDB, in [`data`]. `snapshots.rs` keeps the tables of conversations;
//! where a viewer is, a pane or a window, is `workspace/tables.rs`'s.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gentle_core::table_query::Source;
use gpui_kit::{App, AppContext as _, Entity};

use crate::shared::pane::{PaneItem, PaneKind};

mod data;
pub mod engine;
pub mod settings;
pub mod snapshots;
#[cfg(test)]
pub(crate) mod tests;
mod view;
mod window;

pub use view::{AskTo, Place, TableData, TableEvent, TableView, Told};
pub use window::{close as close_window, open as open_window};

/// Read what the app keeps of it, and clean what nobody needs any more.
pub fn init(cx: &mut App) {
    settings::init(cx);
    snapshots::sweep(cx);
    // Not in the tests: it looks at the real folder of the copies.
    #[cfg(not(test))]
    cx.background_executor()
        .spawn(async { data::sweep() })
        .detach();
}

/// A pane with a viewer of the file at `path`, whose rows `engine` gives.
pub fn open(
    path: PathBuf,
    engine: impl FnOnce(Source, Told) -> Arc<dyn TableData>,
    cx: &mut App,
) -> PaneItem {
    let source = snapshots::source(path, cx);
    let view = cx.new(|cx| {
        let mut view = TableView::new(source, engine, cx);
        view.set_panel(settings::summary(cx), cx);
        view
    });
    pane_item(view, cx)
}

/// The pane that shows `view`.
pub fn pane_item(view: Entity<TableView>, cx: &App) -> PaneItem {
    let titled = view.clone();
    PaneItem {
        kind: PaneKind::Table,
        focus: view.read(cx).focus(),
        view: view.into(),
        title: Rc::new(move |cx| titled.read(cx).title()),
        unsaved: None,
    }
}
