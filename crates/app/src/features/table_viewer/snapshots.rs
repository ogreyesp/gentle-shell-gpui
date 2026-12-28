//! The tables of conversations, kept: a table opened from one is written as a
//! CSV in the app's own folder (`<data>/tables/`), so its pane comes back
//! after a restart. Only the files with a name of [`is_ours`]'s form are the
//! app's, and only those are ever taken away.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gentle_core::table_query::Source;
use gentle_core::tabular::Plain;
use gpui_kit::App;
#[cfg(test)]
use gpui_kit::Global;

use crate::features::workspaces;
use crate::shared::language;

/// One that no pane names is kept this long, for a pane closed by mistake or
/// a viewer in a window of its own.
const SPARED: Duration = Duration::from_secs(24 * 60 * 60);
/// What the name of one has at its end while it is being written.
const HALF: &str = ".part";

/// The app's folder instead of the real one.
#[cfg(test)]
pub(crate) struct DataDir(pub PathBuf);

#[cfg(test)]
impl Global for DataDir {}

/// The app's folder.
pub(super) fn data(cx: &App) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(dir) = cx.try_global::<DataDir>() {
        return Some(dir.0.clone());
    }
    let _ = cx;
    crate::shared::data_dir::app()
}

/// Where they are.
fn folder(data: &Path) -> PathBuf {
    data.join("tables")
}

/// Whether `name` is one of a file of the app's: `table-`, 16 digits in
/// base 16 and `.csv`, or that and [`HALF`].
fn is_ours(name: &str) -> bool {
    let name = name.strip_suffix(HALF).unwrap_or(name);
    let digits = name.strip_prefix("table-");
    digits
        .and_then(|name| name.strip_suffix(".csv"))
        .is_some_and(|digits| {
            let digit = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
            digits.len() == 16 && digits.bytes().all(digit)
        })
}

/// Write `table`, whole or not at all; its file.
pub fn save(table: &Plain, cx: &App) -> io::Result<PathBuf> {
    let data = data(cx).ok_or_else(|| io::Error::other("no data folder"))?;
    write(&folder(&data), table)
}

fn write(folder: &Path, table: &Plain) -> io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let mut stamp = now.map_or(0, |now| now.as_nanos() as u64);
    loop {
        let path = folder.join(format!("table-{stamp:016x}.csv"));
        let half = folder.join(format!("table-{stamp:016x}.csv{HALF}"));
        let file = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&half);
        let mut file = match file {
            Ok(file) if !path.exists() => file,
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            // Another one has this name.
            taken => {
                if taken.is_ok() {
                    let _ = std::fs::remove_file(&half);
                }
                stamp = stamp.wrapping_add(1);
                continue;
            }
        };
        // On the disk before it has its name: a power cut can't leave it empty.
        let written = file
            .write_all(table.to_csv().as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        let written = written.and_then(|()| std::fs::rename(&half, &path));
        if let Err(error) = written {
            let _ = std::fs::remove_file(&half);
            return Err(error);
        }
        return Ok(path);
    }
}

/// What a viewer of `path` reads: its rows, when it is a table the app kept,
/// else the file.
pub(super) fn source(path: PathBuf, cx: &App) -> Source {
    let ours = data(cx).is_some_and(|data| path.parent() == Some(&folder(&data)))
        && path
            .file_name()
            .is_some_and(|name| is_ours(&name.to_string_lossy()));
    let table = ours
        .then(|| Plain::from_csv(&std::fs::read_to_string(&path).ok()?))
        .flatten();
    match table {
        Some(Plain { columns, rows }) => Source::Rows {
            // Whoever knows its conversation calls it as that.
            title: language::text(cx, "tables.conversation"),
            columns,
            rows,
        },
        None => Source::File(path),
    }
}

/// Take away, in the background, those that nobody needs any more: the ones
/// over a day old that no saved pane names.
pub(super) fn sweep(cx: &App) {
    let Some(data) = data(cx) else { return };
    let clean = async move {
        // Without the list nobody knows what is needed: they stay.
        if let Ok(panes) = workspaces::written(&data) {
            clean(&folder(&data), &panes, SystemTime::now());
        }
    };
    cx.background_executor().spawn(clean).detach();
}

/// Take away from `folder` the app's own files that `panes` doesn't name and
/// are old by `now`; nothing else in it, and nothing that isn't in it.
fn clean(folder: &Path, panes: &str, now: SystemTime) {
    let real = |path: &Path| std::fs::symlink_metadata(path).ok();
    if !real(folder).is_some_and(|it| it.is_dir()) {
        return;
    }
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| is_ours(name)) else {
            continue;
        };
        let path = entry.path();
        let old = real(&path).filter(|it| it.is_file()).is_some_and(|it| {
            let age = it
                .modified()
                .ok()
                .and_then(|then| now.duration_since(then).ok());
            age.is_some_and(|age| age > SPARED)
        });
        if panes.contains(name) {
            // Its day begins when no pane names it any more.
            let named = std::fs::File::options().append(true).open(path);
            let _ = named.and_then(|file| file.set_modified(now));
        } else if old {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    const HOUR: Duration = Duration::from_secs(60 * 60);

    fn table(cell: &str) -> Plain {
        Plain::new(vec!["a".into()], vec![vec![cell.into()]])
    }

    fn names(folder: &Path) -> Vec<String> {
        let files = std::fs::read_dir(folder).into_iter().flatten();
        let name = |file: io::Result<std::fs::DirEntry>| file.unwrap().file_name();
        let mut names: Vec<String> = files
            .map(|file| name(file).to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn each_is_a_file_of_its_own_written_whole() {
        let dir = crate::TestDir::new();
        let folder = folder(&dir.0);
        let files: Vec<PathBuf> = ["x", "x", "y, \"z\"\n"]
            .map(|cell| write(&folder, &table(cell)).unwrap())
            .into();
        assert_eq!(names(&folder).len(), 3, "and nothing half written");
        for (file, cell) in files.iter().zip(["x", "x", "y, \"z\"\n"]) {
            let text = std::fs::read_to_string(file).unwrap();
            assert_eq!(Plain::from_csv(&text), Some(table(cell)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn one_a_pane_named_has_its_day_since_it_stopped_being_named() {
        let dir = crate::TestDir::new();
        let folder = folder(&dir.0);
        let file = write(&folder, &table("x")).unwrap();
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let start = SystemTime::now();
        clean(&folder, &name, start + HOUR * 100);
        clean(&folder, "", start + HOUR * 110);
        assert!(file.exists(), "closed ten hours ago");
        clean(&folder, "", start + HOUR * 125);
        assert!(!file.exists());
    }

    #[test]
    fn one_that_cant_be_written_leaves_nothing() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::TestDir::new();
        let folder = folder(&dir.0);
        std::fs::create_dir(&folder).unwrap();
        let allow = |mode| {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        allow(0o500);
        let written = write(&folder, &table("x"));
        allow(0o700);
        assert!(written.is_err());
        assert_eq!(names(&folder), [""; 0]);
    }

    #[test]
    fn only_its_own_old_ones_that_no_pane_names_go() {
        let dir = crate::TestDir::new();
        let folder = folder(&dir.0);
        let [old, named, new] = [30, 30, 1].map(|hours| {
            let file = write(&folder, &table("x")).unwrap();
            let then = SystemTime::now() - HOUR * hours;
            let handle = std::fs::File::options().write(true).open(&file).unwrap();
            handle.set_modified(then).unwrap();
            file
        });
        let ancient = |path: PathBuf| {
            std::fs::write(&path, "mine").unwrap();
            let handle = std::fs::File::options().write(true).open(&path).unwrap();
            handle
                .set_modified(SystemTime::now() - HOUR * 1000)
                .unwrap();
            path
        };
        // One left halfway is its own too.
        let half = ancient(old.with_extension("csv.part"));
        let others = [
            "sales.csv",
            "table-2026.csv",
            "table-.csv",
            "table-18d2f0a1b2c3d4e5.csv.bak",
            "table-18D2F0A1B2C3D4E5.csv",
            "my-table-18d2f0a1b2c3d4e5.csv",
        ];
        let others = others.map(|name| ancient(folder.join(name)));
        let outside = ancient(dir.0.join("table-18d2f0a1b2c3d4e5.csv"));
        let inner = folder.join("table-18d2f0a1b2c3d4e6.csv");
        std::fs::create_dir(&inner).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, folder.join("table-18d2f0a1b2c3d4e7.csv")).unwrap();
        // Whatever kind of pane says it, and wherever.
        let name = named.file_name().unwrap().to_string_lossy();
        let panes = format!(r#"{{"kind":"from_a_newer_build","path":"/elsewhere/{name}"}}"#);
        clean(&folder, &panes, SystemTime::now());
        assert!(!old.exists() && !half.exists());
        assert!(named.exists() && new.exists());
        assert!(others.iter().all(|other| other.exists()));
        assert!(outside.exists() && inner.is_dir());
        #[cfg(unix)]
        assert!(
            folder
                .join("table-18d2f0a1b2c3d4e7.csv")
                .symlink_metadata()
                .is_ok()
        );
        // With no folder there is nothing to do, nor to make.
        let none = dir.0.join("none");
        clean(&none, "", SystemTime::now());
        assert!(!none.exists());
    }

    /// At the start, on what the app saved; a list of panes that can't be
    /// read says nothing of what is needed.
    #[gpui_kit::test]
    fn the_app_cleans_them_as_it_starts(cx: &mut gpui_kit::TestAppContext) {
        let dir = crate::TestDir::new();
        let folder = folder(&dir.0);
        let [one, two] = ["1", "2"].map(|cell| write(&folder, &table(cell)).unwrap());
        let aged = |file: &Path| {
            let handle = std::fs::File::options().write(true).open(file).unwrap();
            handle.set_modified(SystemTime::now() - HOUR * 30).unwrap();
        };
        aged(&one);
        aged(&two);
        let list = dir.0.join("workspaces.json");
        cx.update(|cx| cx.set_global(DataDir(dir.0.clone())));
        let start = || {
            cx.update(super::super::init);
            cx.run_until_parked();
            (one.exists(), two.exists())
        };
        std::fs::create_dir(&list).unwrap();
        assert_eq!(start(), (true, true));
        std::fs::remove_dir(&list).unwrap();
        // One it couldn't read was put aside: it may be mended by hand.
        let named = |path: &Path| serde_json::json!([path]).to_string();
        std::fs::write(&list, named(&two)).unwrap();
        std::fs::write(dir.0.join("workspaces.json.unreadable"), named(&one)).unwrap();
        assert_eq!(start(), (true, true));
        std::fs::remove_file(dir.0.join("workspaces.json.unreadable")).unwrap();
        // Named until now, it has its day.
        assert_eq!(start(), (true, true));
        aged(&one);
        assert_eq!(start(), (false, true));
    }

    #[gpui_kit::test]
    fn a_list_cut_short_takes_nothing_away(cx: &mut gpui_kit::TestAppContext) {
        let dir = crate::TestDir::new();
        let file = write(&folder(&dir.0), &table("1")).unwrap();
        let handle = std::fs::File::options().write(true).open(&file).unwrap();
        handle.set_modified(SystemTime::now() - HOUR * 30).unwrap();
        cx.update(|cx| cx.set_global(DataDir(dir.0.clone())));
        let start = |list: Option<&str>| {
            if let Some(list) = list {
                std::fs::write(dir.0.join("workspaces.json"), list).unwrap();
            }
            cx.update(super::super::init);
            cx.run_until_parked();
            file.exists()
        };
        assert!(start(None), "there is no list");
        for list in ["", r#"{"version":1,"workspaces":[{"name":"a","ta"#] {
            assert!(start(Some(list)), "{list:?}");
        }
        assert!(!start(Some(r#"{"version":1,"workspaces":[]}"#)));
    }
}
