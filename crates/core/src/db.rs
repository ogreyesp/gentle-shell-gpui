//! Databases as the app sees them: what a server holds ([`model`]), what may
//! run there ([`guard`], over the words of [`lex`]) and how its values are
//! written ([`values`]), without any driver. `crates/app` talks to them
//! (`features/database`).

pub mod guard;
pub mod lex;
pub mod model;
pub mod values;
