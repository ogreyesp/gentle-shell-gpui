//! Writing what is seen of a table to another file, with this app's own code:
//! the engine can't write any.

use super::store::{Put, Store, problem};
use duckdb::{
    arrow::array::{Array, StringArray},
    params_from_iter,
};
use gentle_core::table_query::{Problem, Query, csv, sql::Bound};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Written when it gets to this size.
const BUFFER: usize = 1 << 20;

pub(super) fn export(
    store: &Store,
    query: &Query,
    open: Option<&Path>,
    to: &Path,
) -> Result<u64, Problem> {
    let said = |text: &str| Problem::Other(text.into());
    let failed = |error: io::Error| Problem::Other(error.to_string());
    if open.is_some_and(|open| is_same(open, to)) {
        return Err(said("that is the file that is open"));
    }
    if to.is_dir() {
        return Err(said("that is a folder"));
    }
    let condition = store.condition(query)?;
    let order = store.order(query)?;
    let format = store.format();
    let tabs = to
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("tsv"));
    let delimiter = match format.map(|format| format.delimiter) {
        _ if tabs => b'\t',
        // A `.csv` with tabs would open as one column elsewhere.
        None | Some(b'\t') => b',',
        Some(delimiter) => delimiter,
    };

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
    let mut written = 0;
    if !columns.is_empty() {
        let db = store.own()?;
        let sql = format!(
            "SELECT {} FROM t WHERE {} ORDER BY {order}",
            store.cells().trim_start_matches(", "),
            condition.sql
        );
        let mut asked = db.prepare(&sql).map_err(problem)?;
        let values = condition.bound.iter().map(|value| match value {
            Bound::Text(text) => Put::Text(Some(text)),
            Bound::Number(number) => Put::Number(*number),
        });
        // As it comes: all the rows of a large file don't fit in memory.
        let found = asked
            .stream_arrow(params_from_iter(values))
            .map_err(problem)?;
        for rows in found {
            let rows = rows.map_err(problem)?;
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
    file.finish(to).map_err(failed)?;
    Ok(written)
}

/// Whether both are the same file, by whatever names.
fn is_same(open: &Path, to: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let place = |path| fs::metadata(path).map(|file| (file.dev(), file.ino())).ok();
        if place(open).is_some() && place(open) == place(to) {
            return true;
        }
    }
    // Though it isn't there any more: its place is still its own.
    let whole = |path: &Path| {
        path.canonicalize().ok().or_else(|| {
            let folder = path.parent()?.canonicalize().ok()?;
            Some(folder.join(path.file_name()?))
        })
    };
    open == to || whole(open).is_some() && whole(open) == whole(to)
}

/// A file with another name until it is whole; it goes away if it never is.
struct Unfinished {
    path: PathBuf,
    file: Option<File>,
}

impl Unfinished {
    fn beside(to: &Path) -> io::Result<Self> {
        let name = to.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let mut next = 0;
        loop {
            let mut own = std::ffi::OsString::from(".");
            own.push(name);
            own.push(format!(".{}-{next}.tmp", std::process::id()));
            let path = to.with_file_name(own);
            match File::create_new(&path) {
                Ok(file) => {
                    let file = Some(file);
                    return Ok(Self { path, file });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => next += 1,
                Err(error) => return Err(error),
            }
        }
    }

    fn write(&mut self, text: &[u8]) -> io::Result<()> {
        self.file
            .as_mut()
            .map_or(Ok(()), |file| file.write_all(text))
    }

    fn finish(mut self, to: &Path) -> io::Result<()> {
        if let Some(file) = &self.file {
            file.sync_all()?;
        }
        // Windows renames no file that is open.
        self.file = None;
        fs::rename(&self.path, to)?;
        self.path = PathBuf::new();
        Ok(())
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        self.file = None;
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}
