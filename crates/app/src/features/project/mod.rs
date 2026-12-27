//! The project's screen: what a folder gives its agents, what it takes of the
//! context, and turning it on and off. The rules are `gentle_core`'s
//! (`project_inventory`); [`data`] reads and writes the files, never on the
//! UI thread.

pub mod data;
