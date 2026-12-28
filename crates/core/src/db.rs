//! Databases as the app sees them: what a server holds ([`model`]) and what
//! the editor of queries offers ([`complete`]), without any driver.
//! `crates/app` talks to them (`features/database`).

pub mod complete;
pub mod model;
