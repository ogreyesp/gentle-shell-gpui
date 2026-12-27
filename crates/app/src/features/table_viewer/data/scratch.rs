//! The folder of a table: its copy, and what doesn't fit in the memory of a
//! question. It goes away with the table; the ones a crash left, when the
//! next table is opened.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

const LOCK: &str = "lock";
const NAME: &str = "table-";

/// The folder of the folders: the app's own, or the system's temporary one.
pub(super) fn root() -> PathBuf {
    crate::shared::data_dir::app().map_or_else(
        || std::env::temp_dir().join("gentle-shell-gpui-tables"),
        |app| app.join("tables"),
    )
}

/// A folder in use: whoever opens another table sees that its lock is taken.
pub(super) struct Scratch {
    path: PathBuf,
    lock: Option<File>,
}

impl Scratch {
    pub(super) fn new(root: &Path) -> io::Result<Self> {
        make(root)?;
        let gate = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(LOCK))?;
        // One at a time: a folder isn't seen before its lock is taken.
        if gate.lock().is_ok() {
            sweep(root);
        }
        let mut next = 0;
        let path = loop {
            let path = root.join(format!("{NAME}{}-{next}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => next += 1,
                Err(error) => return Err(error),
            }
        };
        let mut scratch = Self { path, lock: None };
        let lock = File::create_new(scratch.path.join(LOCK))?;
        // Where there are no locks nobody can take the other one to sweep.
        let _ = lock.try_lock();
        scratch.lock = Some(lock);
        Ok(scratch)
    }

    pub(super) fn copy(&self) -> PathBuf {
        self.path.join("table.duckdb")
    }

    /// Where the engine puts what doesn't fit in its memory.
    pub(super) fn spill(&self) -> PathBuf {
        self.path.join("spill")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Windows removes no file that is open.
        drop(self.lock.take());
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// What the tables hold is the user's: nobody else enters.
fn make(root: &Path) -> io::Result<()> {
    let mut folder = fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.create(root)
}

/// Removes the folders nobody uses: only the ones with a name of ours.
fn sweep(root: &Path) {
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let own = name.to_str().and_then(|name| name.strip_prefix(NAME));
        let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        let own = own.and_then(|rest| rest.split_once('-'));
        let own = own.is_some_and(|(process, next)| number(process) && number(next));
        // Not a link to somewhere else.
        if !own || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let free = match File::options().write(true).open(entry.path().join(LOCK)) {
            Ok(lock) => lock.try_lock().is_ok(),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        };
        if free {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// The bytes that this user can still write there, if the system says.
pub(super) fn free(root: &Path) -> Option<u64> {
    make(root).ok()?;
    free_of(root)
}

#[cfg(unix)]
fn free_of(folder: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut disk = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path ends with a zero, and `disk` is only read once filled.
    let disk = unsafe {
        if libc::statvfs(path.as_ptr(), disk.as_mut_ptr()) != 0 {
            return None;
        }
        disk.assume_init()
    };
    // Their sizes are other on each system.
    #[allow(clippy::unnecessary_cast)]
    Some((disk.f_bavail as u64).saturating_mul(disk.f_frsize as u64))
}

#[cfg(windows)]
fn free_of(folder: &Path) -> Option<u64> {
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};
    let mut free = 0u64;
    // SAFETY: both live until it returns.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None) }.ok()?;
    Some(free)
}
