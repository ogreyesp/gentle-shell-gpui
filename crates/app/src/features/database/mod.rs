//! The user's databases, only to look at them: what they hold and what a
//! query gives. [`drivers`] talks to each engine, [`secrets`] keeps the
//! passwords in the system's keychain and [`store`] the rest of a connection.
//! What a database is, and what may run in it, is `gentle_core::db`'s.

pub mod drivers;
pub mod secrets;
pub mod store;
