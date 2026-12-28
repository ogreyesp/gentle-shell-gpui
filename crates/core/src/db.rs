//! Databases as the app sees them: what a server holds ([`model`]), what may
//! run there ([`guard`], over the words of [`lex`]) and how its values are
//! written ([`values`]), and what the editor of queries offers
//! ([`complete`]), without any driver, and how its tables point to each other
//! ([`graph`]). What a connection can't have in its parts is [`places`]'s.
//! `crates/app` talks to them (`features/database`).

pub mod complete;
pub mod graph;
pub mod guard;
pub mod lex;
pub mod model;
pub mod places;
pub mod values;
