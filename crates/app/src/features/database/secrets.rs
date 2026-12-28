//! Stands for the system's keychain: there is none here.

use gentle_core::db::model::{Connection, DbProblem};

use super::drivers::Secret;

fn none() -> DbProblem {
    DbProblem::NoSecret("this build has no keychain".into())
}

pub fn keep(_: &str, _: &Secret) -> Result<(), DbProblem> {
    Err(none())
}

pub fn read(_: &str) -> Result<Option<Secret>, DbProblem> {
    Err(none())
}

pub fn forget(_: &str) -> Result<(), DbProblem> {
    Ok(())
}

/// A pasted address as a connection, with its password apart.
pub fn parse_address(_: &str) -> Option<(Connection, Option<Secret>)> {
    None
}
