//! Stands for the list of connections, in `<data>/database/connections.json`.
//! Never a password.

use std::io;
use std::path::{Path, PathBuf};

use gentle_core::db::model::Connection;

fn file(data: &Path) -> PathBuf {
    data.join("database").join("connections.json")
}

pub fn connections(data: &Path) -> Vec<Connection> {
    let text = std::fs::read_to_string(file(data)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn write(data: &Path, all: &[Connection]) -> io::Result<()> {
    std::fs::create_dir_all(data.join("database"))?;
    std::fs::write(file(data), serde_json::to_string_pretty(all)?)
}

pub fn save_connection(data: &Path, connection: &Connection) -> io::Result<()> {
    let mut all = connections(data);
    match all.iter_mut().find(|one| one.id == connection.id) {
        Some(one) => *one = connection.clone(),
        None => all.push(connection.clone()),
    }
    write(data, &all)
}

pub fn remove_connection(data: &Path, id: &str) -> io::Result<()> {
    let mut all = connections(data);
    all.retain(|one| one.id != id);
    write(data, &all)
}
