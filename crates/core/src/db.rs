//! Databases as the app sees them: what a server holds ([`model`]), without
//! any driver. `crates/app` talks to them (`features/database`).

pub mod model;
