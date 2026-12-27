//! Writing what is seen of a table to another file, with this app's own code:
//! the engine can't write any.

use super::{
    reading::{Origin, place_at},
    store::{Alone, Put, Store, problem},
};
use duckdb::{
    Connection,
    arrow::array::{Array, StringArray},
    params_from_iter,
};
use gentle_core::table_query::{Problem, Query, csv, sql::Bound};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// Written when it gets to this size.
const BUFFER: usize = 1 << 20;
/// How the name of a file begins, and ends, until it is whole.
const HALF: (&str, &str) = (".gentle-table-", ".tmp");
/// The links that are followed one after another, as systems do.
const LINKS: usize = 40;

/// `open` is where the file that was read was, and which one it is.
pub(super) fn export(
    store: &Store,
    query: &Query,
    open: Option<(&Path, Option<&Origin>)>,
    to: &Path,
) -> Result<u64, Problem> {
    let said = |text: &str| Problem::Other(text.into());
    let failed = |error: io::Error| Problem::Other(error.to_string());
    let to = &pointed(to).map_err(failed)?;
    if open.is_some_and(|(path, origin)| {
        is_same(path, to) || origin.is_some_and(|origin| origin.is_at(to))
    }) {
        return Err(said("that is the file that is open"));
    }
    if to.is_dir() {
        return Err(said("that is a folder"));
    }
    // Among the questions to stop from before there is any file.
    store.alone(|db, asking| write(store, query, to, db, asking))
}

fn write(
    store: &Store,
    query: &Query,
    to: &Path,
    db: &Connection,
    asking: &Alone,
) -> Result<u64, Problem> {
    let said = |text: &str| Problem::Other(text.into());
    let failed = |error: io::Error| Problem::Other(error.to_string());
    let condition = store.condition(query)?;
    let order = store.order(query)?;
    let format = store.format();
    let tabs = to
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("tsv"));
    let delimiter = match format.map(|format| format.delimiter) {
        _ if tabs => b'\t',
        // A `.csv` with tabs would open as one column elsewhere.
        None | Some(b'\t' | csv::NONE) => b',',
        Some(delimiter) => delimiter,
    };

    remove_dead(to);
    let mut file = Unfinished::beside(to).map_err(failed)?;
    let mut text = Vec::new();
    if format.is_some_and(|format| format.mark) {
        text.extend_from_slice("\u{feff}".as_bytes());
    }
    let columns = &store.meta().columns;
    if format.is_none_or(|format| format.header) && !columns.is_empty() {
        let names: Vec<_> = columns.iter().map(|column| Some(&*column.name)).collect();
        csv::write(&names, delimiter, &mut text);
    }
    let sql = format!(
        "SELECT {} FROM t WHERE {} ORDER BY {order}",
        store.cells().trim_start_matches(", "),
        condition.sql
    );
    let values = condition.bound.iter().map(|value| match value {
        Bound::Text(text) => Put::Text(Some(text)),
        Bound::Number(number) => Put::Number(*number),
    });
    let mut written = 0;
    if !columns.is_empty() {
        let mut asked = db.prepare(&sql).map_err(problem)?;
        // As it comes: all the rows of a large file don't fit in memory.
        let found = asked
            .stream_arrow(params_from_iter(values))
            .map_err(problem)?;
        for rows in found {
            let rows = rows.map_err(problem)?;
            if asking.is_stopped() {
                return Err(Problem::Superseded);
            }
            let columns: Option<Vec<&StringArray>> = rows
                .columns()
                .iter()
                .map(|column| column.as_any().downcast_ref())
                .collect();
            let columns = columns.ok_or_else(|| said("the engine gave no text"))?;
            let mut cells = Vec::with_capacity(columns.len());
            for at in 0..rows.num_rows() {
                cells.clear();
                let all = columns.iter().copied();
                cells.extend(all.map(|column| column.is_valid(at).then(|| column.value(at))));
                csv::write(&cells, delimiter, &mut text);
                if text.len() > BUFFER {
                    file.write(&text).map_err(failed)?;
                    text.clear();
                }
            }
            written += rows.num_rows() as u64;
        }
    }
    file.write(&text).map_err(failed)?;
    if asking.is_stopped() {
        return Err(Problem::Superseded);
    }
    file.finish(to).map_err(failed)?;
    Ok(written)
}

/// Where a link leads, there or not: the link stays, and that is written.
fn pointed(to: &Path) -> io::Result<PathBuf> {
    let mut to = to.to_path_buf();
    for _ in 0..LINKS {
        if !fs::symlink_metadata(&to).is_ok_and(|there| there.is_symlink()) {
            return Ok(to);
        }
        let next = fs::read_link(&to)?;
        // From the folder of the link, when it doesn't say it whole.
        to = to.parent().map_or(next.clone(), |folder| folder.join(next));
    }
    Err(io::Error::other("the link leads to itself"))
}

/// Whether both are the same place, by whatever names.
fn is_same(open: &Path, to: &Path) -> bool {
    // Though nothing is there any more: its place is still its own.
    let whole = |path: &Path| {
        path.canonicalize().ok().or_else(|| {
            let folder = path.parent()?.canonicalize().ok()?;
            Some(folder.join(path.file_name()?))
        })
    };
    let place = place_at(open);
    open == to
        || place.is_some() && place == place_at(to)
        || whole(open).is_some() && whole(open) == whole(to)
}

/// How a file for `to` is called while the process writes it: short, however
/// long that name is.
pub(super) fn half_name(to: &Path, process: u32, next: u64) -> String {
    format!("{}{process}-{next}{}", half_of(to), HALF.1)
}

/// What every such name for `to` begins with.
fn half_of(to: &Path) -> String {
    let name = to.file_name().unwrap_or_default().as_encoded_bytes();
    // FNV-1a: the same in every version of the app.
    let hash = name.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{}{hash:016x}-", HALF.0)
}

/// Removes what a process that is gone left half written for this very file:
/// one that lives has it locked.
fn remove_dead(to: &Path) {
    let begins = half_of(to);
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let own = std::process::id().to_string();
    let folder = to.parent().filter(|folder| !folder.as_os_str().is_empty());
    let all = fs::read_dir(folder.unwrap_or(Path::new(".")));
    for entry in all.into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_str().and_then(|name| name.strip_prefix(&*begins));
        let name = name.and_then(|name| name.strip_suffix(HALF.1)?.split_once('-'));
        let dead = name.is_some_and(|(process, next)| {
            // This one's may be about to be locked.
            number(process) && number(next) && process != own
        });
        if !dead || !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let half = File::options().write(true).open(entry.path());
        if half.is_ok_and(|half| half.try_lock().is_ok()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// A new file beside `to`; `private` when nobody else may read it.
fn create(to: &Path, private: bool) -> io::Result<(PathBuf, File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut new = File::options();
    new.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    loop {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = to.with_file_name(half_name(to, std::process::id(), next));
        match new.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

/// A file with another name until it is whole; it goes away if it never is.
struct Unfinished {
    path: PathBuf,
    file: Option<File>,
}

impl Unfinished {
    fn beside(to: &Path) -> io::Result<Self> {
        to.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let (path, file) = create(to, true)?;
        // Until it ends, or its process does: see `remove_dead`.
        let _ = file.try_lock();
        let file = Some(file);
        Ok(Self { path, file })
    }

    fn write(&mut self, text: &[u8]) -> io::Result<()> {
        self.file
            .as_mut()
            .map_or(Ok(()), |file| file.write_all(text))
    }

    fn finish(mut self, to: &Path) -> io::Result<()> {
        if let Some(file) = &self.file {
            #[cfg(unix)]
            permit(file, to);
            file.sync_all()?;
        }
        // Windows may not rename a file that is open.
        self.file = None;
        fs::rename(&self.path, to)
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        self.file = None;
        // Whole, it isn't there any more.
        let _ = fs::remove_file(&self.path);
    }
}

/// The permissions of the file it takes the place of, or the ones of any new
/// one. Where the disk has none they stay as they are.
#[cfg(unix)]
fn permit(file: &File, to: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let usual = || {
        let (path, _) = create(to, false)?;
        let there = fs::metadata(&path);
        fs::remove_file(path)?;
        there
    };
    if let Ok(there) = fs::metadata(to).or_else(|_| usual()) {
        let mode = there.permissions().mode() & 0o777;
        let _ = file.set_permissions(fs::Permissions::from_mode(mode));
    }
}
