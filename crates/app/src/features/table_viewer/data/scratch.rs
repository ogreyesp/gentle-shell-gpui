//! The folder of a table: its copy, and what doesn't fit in the memory of a
//! question. It goes away with the table; the ones a crash left, when the
//! next table is opened.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

const LOCK: &str = "lock";
const NAME: &str = "table-";
/// How long the lock of a folder of folders is waited for: it is taken only
/// while one is made or the ones of a crash go away.
const PATIENCE: Duration = Duration::from_secs(1);
/// The folders of folders that are tried.
const ROOTS: usize = 50;

/// The folder of the folders: in the app's own, or the system's temporary one.
/// Not the one of the conversations' tables, that others may read.
pub(super) fn root() -> PathBuf {
    crate::shared::data_dir::app().map_or_else(
        || std::env::temp_dir().join("gentle-shell-gpui-tables"),
        |app| app.join("table-copies"),
    )
}

/// A folder in use: whoever opens another table sees that its lock is taken.
pub(super) struct Scratch {
    path: PathBuf,
    lock: Option<File>,
}

impl Scratch {
    /// In `root`, or in another beside it when it isn't only ours or somebody
    /// holds its lock.
    pub(super) fn new(root: &Path) -> io::Result<Self> {
        if let Some(parent) = root.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut roots = roots(root);
        let mut own = None;
        for root in roots.by_ref() {
            match make(&root) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if !is_ours(&root) {
                        continue;
                    }
                }
                Err(error) => return Err(error),
            }
            // Held until the new one has its lock: nobody sees it without.
            let gate = take(&root, PATIENCE)?;
            if !matches!(gate, Gate::Taken) {
                own = Some((root, gate));
                break;
            }
        }
        let (root, gate) = own.ok_or_else(|| io::Error::other("no folder for the copy"))?;
        if matches!(gate, Gate::Held(_)) {
            sweep_one(&root);
        }
        let scratch = Self::within(&root)?;
        drop(gate);
        // Those used while this one was held.
        sweep_all(roots);
        Ok(scratch)
    }

    fn within(root: &Path) -> io::Result<Self> {
        /// Never twice the same name: who closes a table removes its folder by
        /// it, when another may be open already.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = loop {
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("{NAME}{}-{next}", std::process::id()));
            match make(&path) {
                Ok(()) => break path,
                // Of another process that had this number, and is in use.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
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
        // Windows may not remove a file that is open.
        if cfg!(windows) {
            self.lock = None;
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// `root`, and the ones beside it for when it can't be used.
fn roots(root: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let root = root.to_path_buf();
    (0..ROOTS).map(move |at| {
        if at == 0 {
            return root.clone();
        }
        let mut name = root.file_name().unwrap_or_default().to_os_string();
        name.push(format!("-{at}"));
        root.with_file_name(name)
    })
}

/// What the tables hold is the user's: nobody else enters.
fn make(folder: &Path) -> io::Result<()> {
    #[allow(unused_mut)]
    let mut new = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut new, 0o700);
    new.create(folder)
}

/// Whether a folder that was there is one, not a link, and only this user's.
fn is_ours(folder: &Path) -> bool {
    let Ok(found) = fs::symlink_metadata(folder) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: it only gives a number.
        if found.uid() != unsafe { libc::geteuid() } || found.mode() & 0o077 != 0 {
            return false;
        }
    }
    found.is_dir()
}

/// The lock of a folder of folders.
enum Gate {
    /// Ours while the file is open.
    Held(#[allow(dead_code)] File),
    /// There are no locks on that disk.
    None,
    Taken,
}

fn take(root: &Path, patience: Duration) -> io::Result<Gate> {
    let gate = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(LOCK))?;
    let start = Instant::now();
    loop {
        match gate.try_lock() {
            Ok(()) => return Ok(Gate::Held(gate)),
            Err(fs::TryLockError::Error(_)) => return Ok(Gate::None),
            Err(fs::TryLockError::WouldBlock) if start.elapsed() >= patience => {
                return Ok(Gate::Taken);
            }
            Err(fs::TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// Removes what a crash left in `root` and the ones beside it, those that are
/// there and free; it makes none.
pub(super) fn sweep(root: &Path) {
    sweep_all(roots(root));
}

fn sweep_all(roots: impl Iterator<Item = PathBuf>) {
    for root in roots.take_while(|root| fs::symlink_metadata(root).is_ok()) {
        if is_ours(&root) && matches!(take(&root, Duration::ZERO), Ok(Gate::Held(_))) {
            sweep_one(&root);
        }
    }
}

/// Removes the folders nobody uses: only the ones with a name of ours.
fn sweep_one(root: &Path) {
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

/// The bytes that this user can still write in a folder, or where it will be.
pub(super) fn free(folder: &Path) -> Option<u64> {
    free_of(folder.ancestors().find(|folder| folder.is_dir())?)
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
