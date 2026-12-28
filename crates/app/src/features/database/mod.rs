//! The user's databases, only to look at them: their tables and what each one
//! has, their diagram, and queries whose rows the viewer of tables shows.
//! What a database is, and what the editor offers, is `gentle_core::db`'s.
//!
//! [`drivers`] speaks to each engine, [`secrets`] keeps the passwords and
//! [`store`] the rest of a connection; [`link`] has the one thread of each
//! open connection, and [`kept`] what comes back the next time, where nothing
//! connects nor runs by itself. [`DatabaseView`] draws it, over the panes or
//! in a window of its own ([`open_window`]); where it is, is
//! `workspace/databases.rs`'s.

use gpui_kit::{App, AppContext as _, Entity};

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

pub use crate::features::table_viewer::AskTo;
pub use view::{DatabaseEvent, DatabaseView, Place};
pub use window::{close as close_window, open as open_window};

/// The databases of this app.
pub fn open(cx: &mut App) -> Entity<DatabaseView> {
    #[cfg(test)]
    if let Some(view) = tests::the_one(cx) {
        return view;
    }
    cx.new(DatabaseView::new)
}
