//! Measuring, off the UI thread: the process table, whose each process is
//! (`gentle_core::resource_meter`) and which one is this computer's server.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gentle_core::diagnostics::Process;
use gentle_core::resource_meter::{Meter, Reading, Roots, core_percent};

use crate::features::diagnostics::processes::{self, ProcessTable};
use crate::shared::data_dir;

/// The server's program, and the variable that says where its state is.
const SERVER: &str = "gentle-shell-server";
const SERVER_DIR: &str = "GENTLE_SHELL_SERVER_DIR";
/// Without it the state is under this one's folder.
const HOME: &str = if cfg!(windows) {
    "LOCALAPPDATA"
} else {
    "HOME"
};
/// Linux keeps this much of a process's name.
const SHORT_NAME: usize = 15;

/// The computer the figures are a share of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Computer {
    pub cores: usize,
    /// Bytes.
    pub memory: u64,
}

pub(super) struct Sample {
    pub reading: Reading,
    /// CPU use takes two readings: the first one has none.
    pub cpu_known: bool,
    pub computer: Computer,
}

/// Measures one time after another; it is dropped while nobody looks.
pub(super) struct Sampler {
    system: Source,
    meter: Meter,
    /// It measured once.
    before: bool,
}

pub(super) enum Source {
    Computer(Box<Local>),
    /// What a test says there is.
    #[cfg(test)]
    Told(super::tests::Told),
}

impl Default for Source {
    fn default() -> Self {
        Self::Computer(Box::default())
    }
}

impl Sampler {
    pub fn new(system: Source) -> Self {
        Self {
            system,
            meter: Meter::default(),
            before: false,
        }
    }

    /// Measure now. `known` are the processes the app can name; `unnamed`,
    /// that the server doesn't say which its agents are.
    pub fn sample(&mut self, known: Vec<u32>, unnamed: bool) -> Sample {
        let (app, server, table, computer) = match &mut self.system {
            Source::Computer(local) => {
                let table = local.processes();
                let server = local.server(&table);
                (std::process::id(), server, table, local.computer())
            }
            #[cfg(test)]
            Source::Told(told) => told.read(),
        };
        let roots = Roots {
            app,
            server,
            known,
            unnamed,
        };
        Sample {
            reading: self.meter.read(&table, &roots, computer.cores),
            cpu_known: std::mem::replace(&mut self.before, true),
            computer,
        }
    }
}

/// This computer's processes.
pub(super) struct Local {
    table: ProcessTable,
    /// On macOS, all the CPU time each process had used by the last reading,
    /// with when it started, and when that was.
    used: HashMap<u32, (u64, Duration)>,
    read_at: Option<Instant>,
    /// Which processes of the server's program are this app's server, by pid
    /// and start.
    servers: HashMap<(u32, u64), bool>,
    computer: Option<Computer>,
}

impl Default for Local {
    fn default() -> Self {
        // macOS tells more than the table does (`pi_rpc::process_use`).
        let table = if cfg!(target_os = "macos") {
            ProcessTable::bare()
        } else {
            ProcessTable::new()
        };
        Self {
            table,
            used: HashMap::new(),
            read_at: None,
            servers: HashMap::new(),
            computer: None,
        }
    }
}

impl Local {
    fn computer(&mut self) -> Computer {
        *self.computer.get_or_insert_with(|| Computer {
            cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
            memory: processes::total_memory(),
        })
    }

    /// Every process with what it used since the last reading. On macOS the
    /// memory is Activity Monitor's (its footprint), and the CPU counts
    /// what started and ran between two readings too; elsewhere it is the
    /// resident memory, and the CPU of what both readings saw.
    fn processes(&mut self) -> Vec<Process> {
        self.table.refresh();
        let mut table = self.table.list();
        if !cfg!(target_os = "macos") {
            return table;
        }
        let now = Instant::now();
        let elapsed = self.read_at.replace(now).map(|before| now - before);
        let mut used = HashMap::with_capacity(table.len());
        for process in &mut table {
            let Some(uses) = pi_rpc::process_use(process.pid) else {
                continue;
            };
            let before = self.used.get(&process.pid);
            let before = before.filter(|(started, _)| *started == process.started);
            process.rss = uses.memory;
            process.cpu = elapsed.map_or(0., |elapsed| {
                core_percent(before.map(|(_, cpu)| *cpu), uses.cpu, elapsed)
            });
            used.insert(process.pid, (process.started, uses.cpu));
        }
        self.used = used;
        table
    }

    /// The server this app's agents run in: a process of its own, that isn't
    /// always under the app. Another copy of the app has its own, with its
    /// state elsewhere.
    fn server(&mut self, table: &[Process]) -> Option<u32> {
        let found: Vec<(u32, u64)> = table
            .iter()
            .filter(|process| is_server(&process.name))
            .map(|process| (process.pid, process.started))
            .collect();
        self.servers.retain(|server, _| found.contains(server));
        found
            .into_iter()
            .find(|server| {
                *self
                    .servers
                    .entry(*server)
                    .or_insert_with(|| is_ours(server.0))
            })
            .map(|(pid, _)| pid)
    }
}

fn is_server(name: &str) -> bool {
    let name = name.strip_suffix(".exe").unwrap_or(name);
    name == SERVER || (name.len() == SHORT_NAME && SERVER.starts_with(name))
}

/// Whether process `pid`, of the server's program, is the server this app
/// joins: this user's, it runs as one, not as a bridge to it, and keeps its
/// state where this app's does.
fn is_ours(pid: u32) -> bool {
    let ours = if data_dir::overridden() {
        data_dir::app().map(|dir| dir.join("server").into_os_string())
    } else {
        std::env::var_os(SERVER_DIR)
    };
    let ours = [ours, std::env::var_os(HOME)];
    processes::launch(pid, [SERVER_DIR, HOME])
        .is_some_and(|(arguments, its)| serves(&arguments, its, ours))
}

/// `its` and `ours` are the state's folder and the home of each.
fn serves(arguments: &[OsString], its: [Option<OsString>; 2], ours: [Option<OsString>; 2]) -> bool {
    let said = |dir: Option<OsString>| dir.filter(|dir| !dir.is_empty()).map(PathBuf::from);
    let ([dir, home], [our_dir, our_home]) = (its.map(said), ours.map(said));
    // A home that can't be read says nothing against it.
    let same_home = home.is_none() || our_home.is_none() || home == our_home;
    arguments.get(1).is_some_and(|action| action == "run")
        && dir == our_dir
        && (dir.is_some() || same_home)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_is_the_one_that_runs_with_this_apps_state() {
        assert!(is_server("gentle-shell-server"));
        assert!(is_server("gentle-shell-server.exe"));
        assert!(is_server("gentle-shell-se"), "Linux cuts it");
        assert!(!is_server("gentle-shell-gpui"));
        assert!(!is_server("gentle-shell"));

        let run = ["/bin/gentle-shell-server", "run", "--port", "1"].map(OsString::from);
        let bridge = ["/bin/gentle-shell-server", "stdio"].map(OsString::from);
        let dir = |dir: &str| Some(OsString::from(dir));
        let (none, copy) = ([None, None], [dir("/copy/server"), None]);
        assert!(serves(&run, none.clone(), none.clone()));
        assert!(serves(&run, [dir(""), None], none.clone()));
        assert!(serves(&run, copy.clone(), copy.clone()));
        assert!(!serves(&bridge, none.clone(), none.clone()));
        let its = copy.clone();
        assert!(!serves(&run, its, none.clone()), "another copy's");
        assert!(!serves(&run, none.clone(), copy.clone()));
        assert!(!serves(&[], none.clone(), none.clone()));

        // With no folder said, it is under each one's home.
        let (me, other) = ([None, dir("/home/me")], [None, dir("/tmp/other")]);
        assert!(serves(&run, me.clone(), me.clone()));
        assert!(!serves(&run, other.clone(), me.clone()));
        assert!(serves(&run, none, me), "one that can't be read");
        let [_, home] = other;
        assert!(serves(&run, [copy[0].clone(), home], copy));
    }

    /// The real system: this process and a child of it, with what both hold,
    /// and how this one was started.
    #[test]
    fn this_computer_is_measured() {
        // One process, with none of its own: killed, nothing is left.
        let (program, arguments): (_, &[&str]) = if cfg!(windows) {
            ("ping", &["-n", "30", "127.0.0.1"])
        } else {
            ("sleep", &["30"])
        };
        let mut child = pi_rpc::command(program)
            .args(arguments)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut sampler = Sampler::new(Source::default());
        let first = sampler.sample(vec![child.id()], false);
        let second = sampler.sample(vec![child.id()], false);
        let _ = child.kill();
        let _ = child.wait();
        assert!(!first.cpu_known && second.cpu_known);
        assert!(first.computer.cores > 0 && first.computer.memory > 1 << 30);
        use gentle_core::resource_meter::Owner;
        let row = |owner| second.reading.rows.iter().find(|row| row.owner == owner);
        let own = row(Owner::App).expect("this process");
        let named = row(Owner::Known(0)).expect("its child");
        assert!(own.memory > 1 << 20, "{own:?}");
        assert!(named.memory > 0 && named.memory < own.memory, "{named:?}");
        // All of them can add up to more than there is, with some of it kept
        // on the disk.
        assert!(second.reading.memory >= own.memory + named.memory);

        // Windows doesn't write that name the same everywhere.
        let (arguments, [path]) = processes::launch(std::process::id(), ["PATH"]).unwrap();
        assert!(!arguments.is_empty());
        assert!(path.is_some() || cfg!(windows));
        // Process 1 is the system's: another user's.
        #[cfg(unix)]
        // SAFETY: it only says who runs this.
        if unsafe { libc::geteuid() } != 0 {
            assert!(processes::launch(1, ["PATH"]).is_none());
        }
    }

    /// What the meter itself takes, for the report:
    /// `cargo test --release … -- --ignored --nocapture the_meters_own_cost`.
    #[test]
    #[ignore = "measures, checks nothing"]
    fn the_meters_own_cost() {
        let own = || pi_rpc::process_use(std::process::id());
        let before = own();
        let mut sampler = Sampler::new(Source::default());
        sampler.sample(Vec::new(), false);
        let warm = own();
        let started = Instant::now();
        const TIMES: u32 = 200;
        let mut last = None;
        for _ in 0..TIMES {
            last = Some(sampler.sample(Vec::new(), false));
        }
        let wall = started.elapsed() / TIMES;
        let after = own();
        eprintln!("processes: {}", sampler_len(&sampler));
        eprintln!("wall per reading: {wall:?}");
        if let (Some(before), Some(warm), Some(after)) = (before, warm, after) {
            eprintln!("cpu per reading: {:?}", (after.cpu - warm.cpu) / TIMES);
            eprintln!(
                "memory: {} kB",
                (after.memory.saturating_sub(before.memory)) / 1024
            );
        }
        eprintln!("server found: {:?}", last.map(|last| last.reading.rows));
    }

    fn sampler_len(sampler: &Sampler) -> usize {
        match &sampler.system {
            Source::Computer(local) => local.table.list().len(),
            Source::Told(_) => 0,
        }
    }
}
