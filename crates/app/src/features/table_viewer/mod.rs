//! The viewer of tables: a CSV of any size, or a table of a conversation,
//! seen through a search, filters and an order, with a summary of each
//! column and its groups. What is asked and answered, and what goes in
//! words, is `gentle_core`'s (`table_query`, `table_ask`); [`TableView`]
//! draws it over whoever gives the rows ([`TableData`]): [`engine`], over
//! DuckDB ([`data`]).

use std::rc::Rc;

use gpui_kit::{App, Entity};

use crate::shared::pane::{PaneItem, PaneKind};

mod data;
pub mod engine;
#[cfg(test)]
pub(crate) mod tests;
mod view;

pub use view::{Place, TableData, TableEvent, TableView, Told};

/// The pane that shows `view`, of the kind the workspace has for tables.
pub fn pane_item(view: Entity<TableView>, kind: PaneKind, cx: &App) -> PaneItem {
    let titled = view.clone();
    PaneItem {
        kind,
        focus: view.read(cx).focus(),
        view: view.into(),
        title: Rc::new(move |cx| titled.read(cx).title()),
        unsaved: None,
    }
}
