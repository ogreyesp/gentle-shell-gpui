//! What a process of this computer is doing now, read from the system.

#[cfg(unix)]
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::time::Duration;

/// The folder process `pid` works in now (a shell's, after its `cd`), as
/// the system tells it: Linux's `/proc/<pid>/cwd`, macOS's `proc_pidinfo`.
/// `None` when it can't be read (the process is gone or another user's),
/// when that folder was deleted (macOS still gives its old path), and on
/// every other system, where callers keep the folder it started in.
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    cwd(pid).filter(|path| path.is_absolute() && path.is_dir())
}

/// The folder of the program in the foreground of the terminal whose master
/// side is `master`: the one the terminal's foreground process group runs
/// (`tcgetpgrp`); when no group can be read, process `shell`, the shell
/// typed into. `None` as for [`process_cwd`].
#[cfg(unix)]
pub fn foreground_cwd(master: RawFd, shell: u32) -> Option<PathBuf> {
    process_cwd(foreground(master, shell))
}

/// The process of the terminal's foreground process group, or the shell's.
#[cfg(unix)]
fn foreground(master: RawFd, shell: u32) -> u32 {
    // SAFETY: `tcgetpgrp` only reads the group of `master`'s terminal.
    let group = unsafe { libc::tcgetpgrp(master) };
    u32::try_from(group).unwrap_or(shell)
}

/// Linux names a deleted folder `<path> (deleted)`: no folder to show.
#[cfg(target_os = "linux")]
fn cwd(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;

    let path = std::fs::read_link(format!("/proc/{pid}/cwd")).ok()?;
    (!path.as_os_str().as_bytes().ends_with(b" (deleted)")).then_some(path)
}

#[cfg(target_os = "macos")]
fn cwd(pid: u32) -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr, c_int, c_void};
    use std::os::unix::ffi::OsStrExt as _;

    unsafe extern "C" {
        /// `<libproc.h>`, in libSystem.
        fn proc_pidinfo(
            pid: c_int,
            flavor: c_int,
            arg: u64,
            buffer: *mut c_void,
            size: c_int,
        ) -> c_int;
    }
    // <sys/proc_info.h>: `struct proc_vnodepathinfo` is the working
    // folder's `vnode_info_path` (a 152-byte `vnode_info`, then its path,
    // `MAXPATHLEN` bytes ending in NUL), then the root folder's.
    const PROC_PIDVNODEPATHINFO: c_int = 9;
    const VNODE_INFO: usize = 152;
    const MAXPATHLEN: usize = 1024;
    const SIZE: usize = 2 * (VNODE_INFO + MAXPATHLEN);

    let pid = c_int::try_from(pid).ok()?;
    let mut info = [0u8; SIZE];
    // SAFETY: the call writes at most `SIZE` bytes into `info`.
    let written = unsafe {
        proc_pidinfo(
            pid,
            PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            SIZE as c_int,
        )
    };
    if usize::try_from(written).ok()? != SIZE {
        return None;
    }
    let path = CStr::from_bytes_until_nul(&info[VNODE_INFO..VNODE_INFO + MAXPATHLEN]).ok()?;
    Some(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn cwd(_: u32) -> Option<PathBuf> {
    None
}

/// What a process uses, as the system counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessUse {
    /// The memory Activity Monitor shows for it: its physical footprint, what
    /// it holds in RAM or compressed, without what it shares with others.
    pub memory: u64,
    /// All the CPU time it has used since it started, on every core.
    pub cpu: Duration,
}

/// What process `pid` uses, on macOS (`proc_pid_rusage`). `None` when it
/// can't be read (it is gone or another user's) and on every other system.
pub fn process_use(pid: u32) -> Option<ProcessUse> {
    #[cfg(target_os = "macos")]
    {
        // <mach/mach_time.h>: how many nanoseconds a tick of the machine's
        // clock is, which the CPU times below count in.
        #[repr(C)]
        struct Timebase {
            numer: u32,
            denom: u32,
        }
        unsafe extern "C" {
            fn mach_timebase_info(info: *mut Timebase) -> std::ffi::c_int;
        }
        static TICK: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
        let (numer, denom) = *TICK.get_or_init(|| {
            let mut tick = Timebase { numer: 1, denom: 1 };
            // SAFETY: it only fills in `tick`.
            unsafe { mach_timebase_info(&mut tick) };
            (tick.numer, tick.denom.max(1))
        });
        let pid = std::ffi::c_int::try_from(pid).ok()?;
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
        // SAFETY: that flavor writes one `rusage_info_v2`, which `info` is.
        let info = unsafe {
            if libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, info.as_mut_ptr().cast()) != 0 {
                return None;
            }
            info.assume_init()
        };
        let ticks = u128::from(info.ri_user_time) + u128::from(info.ri_system_time);
        let nanos = ticks * u128::from(numer) / u128::from(denom);
        Some(ProcessUse {
            memory: info.ri_phys_footprint,
            cpu: Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX)),
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        None
    }
}

/// Whether Windows' RedirectionGuard is on for this process
/// (`ProcessRedirectionTrustPolicy`, `EnforceRedirectionTrust`). It is
/// inherited: Inno Setup 6.7 turns it on for Setup unless the script says
/// otherwise, a per-user Setup passes it on to the app it starts at the end,
/// and the app to the server it starts and to every agent and tool in it
/// (as do other programs, a terminal started by its installer, PowerToys'
/// Command Palette). Such a process can't follow a junction or a symbolic
/// link a standard user made (error 448, "untrusted mount point"), which is
/// how pnpm lays out the self-contained install's `versions\<id>\node_modules`:
/// its launcher then finds no `gentle-pi` and says there is no active Gentle
/// Shell version. No process can turn it off for itself or for the ones it
/// starts. Always `false` elsewhere, and on a Windows too old to know the
/// policy.
pub fn redirection_guard() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{
            GetCurrentProcess, GetProcessMitigationPolicy, ProcessRedirectionTrustPolicy,
        };
        // PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY is one DWORD of flags:
        // EnforceRedirectionTrust is bit 0, AuditRedirectionTrust (it only
        // logs) bit 1.
        let mut flags = 0u32;
        // SAFETY: the pseudo handle of this process needs no closing, and
        // the buffer is `flags`, with its size.
        let read = unsafe {
            GetProcessMitigationPolicy(
                GetCurrentProcess(),
                ProcessRedirectionTrustPolicy,
                (&raw mut flags).cast(),
                size_of::<u32>(),
            )
        };
        read.is_ok() && flags & 1 != 0
    }
    #[cfg(not(windows))]
    false
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::process::{Command, Stdio};

    /// A shell that `cd`s reports its new folder, not the one it started in;
    /// once it is gone, nothing.
    #[test]
    fn a_process_reports_the_folder_it_moved_to() {
        let dir = std::env::temp_dir().join(format!("pi-rpc-cwd-{}", std::process::id()));
        let moved = dir.join("moved here");
        std::fs::create_dir_all(&moved).unwrap();
        let mut shell = Command::new("/bin/sh")
            .args(["-c", "cd \"$1\" && echo ready && exec sleep 30", "sh"])
            .arg(&moved)
            .current_dir(&dir)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(shell.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line, "ready\n");
        let pid = shell.id();
        let found = super::process_cwd(pid);
        let _ = shell.kill();
        let _ = shell.wait();
        let gone = super::process_cwd(pid);
        let expected = moved.canonicalize().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, Some(expected));
        assert_eq!(gone, None);
    }

    /// This process' own memory, and its CPU time in real nanoseconds
    /// whatever the clock of the machine ticks in; none for one that is gone.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_process_says_the_memory_and_cpu_it_uses() {
        use std::time::{Duration, Instant};

        let own = std::process::id();
        let before = super::process_use(own).expect("this process");
        // Mapped, not allocated: the allocator may give again what another
        // test let go of, which counts already.
        const HELD: usize = 64 << 20;
        // SAFETY: memory of this test alone, never unmapped.
        let held = unsafe {
            let held = libc::mmap(
                std::ptr::null_mut(),
                HELD,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            assert_ne!(held, libc::MAP_FAILED);
            std::slice::from_raw_parts_mut(held.cast::<u8>(), HELD)
        };
        held.fill(1);
        let until = Instant::now() + Duration::from_millis(200);
        while Instant::now() < until {
            std::hint::black_box(
                held.iter()
                    .step_by(4096)
                    .map(|n| u64::from(*n))
                    .sum::<u64>(),
            );
        }
        let after = super::process_use(own).expect("this process");
        // Other tests of this process may give some back meanwhile.
        assert!(
            after.memory >= before.memory + (32 << 20),
            "{before:?} {after:?}"
        );
        // At least some of those 200 ms on a busy machine; other tests of
        // this process may run on every other core.
        let used = after.cpu - before.cpu;
        let cores = std::thread::available_parallelism().unwrap().get() as u32;
        assert!(used > Duration::from_millis(20), "{used:?}");
        assert!(used < Duration::from_secs(2) * cores, "{used:?}");

        let mut gone = Command::new("/usr/bin/true").spawn().unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        assert_eq!(super::process_use(pid), None);
    }

    /// A terminal whose foreground process group can't be read (a master
    /// side that is no terminal) gives the shell's own folder.
    #[cfg(unix)]
    #[test]
    fn a_terminal_without_a_readable_group_gives_the_shells_folder() {
        let found = super::foreground_cwd(-1, std::process::id());
        assert_eq!(found, std::env::current_dir().unwrap().canonicalize().ok());
    }

    /// A shell whose folder was deleted works nowhere that can be shown:
    /// nothing is reported (Linux would read `<path> (deleted)`).
    #[test]
    fn a_deleted_folder_is_not_reported() {
        let dir = std::env::temp_dir().join(format!("pi-rpc-gone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut shell = Command::new("/bin/sh")
            .args(["-c", "cd \"$1\" && echo ready && exec sleep 30", "sh"])
            .arg(&dir)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(shell.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        std::fs::remove_dir(&dir).unwrap();
        let found = super::process_cwd(shell.id());
        let _ = shell.kill();
        let _ = shell.wait();
        assert_eq!(found, None);
    }
}
