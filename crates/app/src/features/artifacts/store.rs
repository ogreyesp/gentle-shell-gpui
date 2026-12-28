//! The records of the library, `<data>/artifacts/<folder>/<which>.json`. Its
//! calls block.
//!
//! This one only stands in for the real one (B2's), with the same functions
//! and types: enough for the screen and its tests.

use std::io;
use std::path::{Path, PathBuf};

use gentle_core::artifacts::{Artifact, Key};
use gpui_kit::{App, Global};
use serde_json::Value;

use crate::features::workspaces;

/// Why one wasn't kept.
#[allow(dead_code)]
#[derive(Debug)]
pub enum Refusal {
    TooBig { size: u64 },
    Io(io::Error),
}

/// Grows with every change this app makes.
#[derive(Default)]
pub struct Changed(pub u64);

impl Global for Changed {}

/// Tell whoever shows the library that it changed.
pub fn changed(cx: &mut App) {
    cx.default_global::<Changed>().0 += 1;
}

/// The app's folder, or a test's own.
pub fn data_dir(cx: &App) -> Option<PathBuf> {
    crate::features::genui::data_dir(cx)
}

/// FNV-1a, 64 bits.
fn hex(text: &str) -> String {
    let fold = |hash: u64, byte: u8| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325, fold);
    format!("{hash:016x}")
}

fn shelf(data: &Path, folder: &Path) -> PathBuf {
    let folder = workspaces::root_key(folder.to_path_buf());
    data.join("artifacts").join(hex(&folder.to_string_lossy()))
}

fn record(data: &Path, which: &Key) -> PathBuf {
    let name = hex(&format!("{}\n{}", which.file, which.id));
    shelf(data, &which.folder).join(format!("{name}.json"))
}

fn read(path: &Path) -> Option<Artifact> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn write(path: &Path, artifact: &Artifact) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, serde_json::to_vec(artifact)?)
}

/// The project's, the last updated first.
pub fn list(data: &Path, folder: &Path) -> Vec<Artifact> {
    let files = std::fs::read_dir(shelf(data, folder));
    let files = files.into_iter().flatten().flatten();
    let mut all: Vec<Artifact> = files.filter_map(|file| read(&file.path())).collect();
    all.sort_by_key(|artifact| std::cmp::Reverse(artifact.updated));
    all
}

pub fn get(data: &Path, which: &Key) -> Option<Artifact> {
    read(&record(data, which))
}

/// Keep `artifact`, with the `created` and the edits of the one there was.
#[allow(dead_code)]
pub fn save(data: &Path, artifact: &Artifact) -> Result<(), Refusal> {
    let path = record(data, &artifact.key());
    let mut artifact = artifact.clone();
    if let Some(before) = read(&path) {
        artifact.created = before.created;
        artifact.edits = artifact.edits.or(before.edits);
    }
    write(&path, &artifact).map_err(Refusal::Io)
}

pub fn remove(data: &Path, which: &Key) -> io::Result<()> {
    std::fs::remove_file(record(data, which))
}

/// Keep the user's edits with the record (none: forget them).
pub fn keep_edits(data: &Path, which: &Key, edits: Option<Value>) -> io::Result<()> {
    let path = record(data, which);
    let missing = || io::Error::from(io::ErrorKind::NotFound);
    let mut artifact = read(&path).ok_or_else(missing)?;
    artifact.edits = edits;
    write(&path, &artifact)
}
