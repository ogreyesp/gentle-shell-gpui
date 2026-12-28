//! Databases as the app sees them: what a server holds ([`model`]), without
//! any driver, and how its tables point to each other ([`graph`]).
//! `crates/app` talks to them (`features/database`).

pub mod graph;
pub mod model;
