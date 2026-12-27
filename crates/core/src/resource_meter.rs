//! The CPU and memory meter: which processes are Gentle Shell's and whose
//! each one is, the figures and how they are written, their colour, the last
//! minutes, and how much of the meter the title bar has room for. The app
//! measures (`features/resource_meter`); nothing here reads the system.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use serde_json::{Value, json};

use crate::diagnostics::Process;

/// The `resourceMeter` key of the app's `settings.json`:
/// `{ "show": true, "cpu": true, "memory": true }`. Without it the meter is
/// off.
pub const KEY: &str = "resourceMeter";

/// What the title bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setting {
    pub show: bool,
    pub cpu: bool,
    pub memory: bool,
}

impl Default for Setting {
    fn default() -> Self {
        Self {
            show: false,
            cpu: true,
            memory: true,
        }
    }
}

/// One of the two figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Figure {
    Cpu,
    Memory,
}

impl Setting {
    /// The saved value; what is missing or unreadable is the default, off.
    pub fn from_json(value: Option<&Value>) -> Self {
        let default = Self::default();
        let read = |name: &str, default| {
            value
                .and_then(|value| value[name].as_bool())
                .unwrap_or(default)
        };
        Self {
            show: read("show", default.show),
            cpu: read("cpu", default.cpu),
            memory: read("memory", default.memory),
        }
    }

    pub fn to_json(self) -> Value {
        json!({ "show": self.show, "cpu": self.cpu, "memory": self.memory })
    }

    /// Whether the bar has a figure to show, so it is measured.
    pub fn measures(self) -> bool {
        self.show && (self.cpu || self.memory)
    }

    /// Turned on or off whole: on without a figure chosen is both.
    pub fn turned(self, show: bool) -> Self {
        let neither = !self.cpu && !self.memory;
        Self {
            show,
            cpu: self.cpu || neither,
            memory: self.memory || neither,
        }
    }

    /// With `figure` on or off. Without the last one there is no meter: it
    /// is off, and both are back when it is turned on.
    pub fn with(mut self, figure: Figure, on: bool) -> Self {
        match figure {
            Figure::Cpu => self.cpu = on,
            Figure::Memory => self.memory = on,
        }
        if self.cpu || self.memory {
            self
        } else {
            Self::default()
        }
    }
}

/// Where Gentle Shell's processes hang from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Roots {
    /// The app itself.
    pub app: u32,
    /// This computer's server, while one runs.
    pub server: Option<u32>,
    /// The processes the app can name: each conversation's agent and each
    /// terminal's shell.
    pub known: Vec<u32>,
    /// The server doesn't say which process is whose: everything under it
    /// is its agents'.
    pub unnamed: bool,
}

/// Whose a row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// The one at this place in [`Roots::known`].
    Known(usize),
    /// The agents of a server that doesn't tell them apart.
    Agents,
    App,
    Server,
}

/// What one of them uses, with everything that runs under it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub owner: Owner,
    /// Share of all the cores together, 0 to 100.
    pub cpu: f32,
    /// Bytes.
    pub memory: u64,
}

/// The whole of Gentle Shell at one moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    pub cpu: f32,
    pub memory: u64,
    /// The heaviest in memory first.
    pub rows: Vec<Row>,
}

/// Reads one process table after another.
#[derive(Debug, Default)]
pub struct Meter {
    /// When each known process started, as first seen: the system gives a
    /// pid again, and the next program with it is another one.
    since: HashMap<u32, u64>,
}

impl Meter {
    /// Add up `table`: each process once, for the nearest of `roots` it runs
    /// under. A known one that runs under neither the app nor the server is
    /// another program that got its pid.
    pub fn read(&mut self, table: &[Process], roots: &Roots, cores: usize) -> Reading {
        let by_pid: HashMap<u32, &Process> = table.iter().map(|p| (p.pid, p)).collect();
        self.since.retain(|pid, _| roots.known.contains(pid));
        let mut known: HashMap<u32, usize> = HashMap::new();
        for (place, pid) in roots.known.iter().enumerate() {
            if let Some(process) = by_pid.get(pid)
                && *self.since.entry(*pid).or_insert(process.started) == process.started
            {
                known.entry(*pid).or_insert(place);
            }
        }
        let owner = |process: &Process| {
            let mut nearest = None;
            let mut at = process;
            // No climb is longer than the table: two that name each other
            // as their parent end it.
            for _ in 0..table.len() {
                if nearest.is_none() {
                    nearest = known.get(&at.pid).map(|place| Owner::Known(*place));
                }
                if at.pid == roots.app {
                    return Some(nearest.unwrap_or(Owner::App));
                }
                if Some(at.pid) == roots.server {
                    let others = roots.unnamed && process.pid != at.pid;
                    let rest = if others { Owner::Agents } else { Owner::Server };
                    return Some(nearest.unwrap_or(rest));
                }
                // The pid a child kept of a parent that ended may be a
                // younger program's by now.
                at = by_pid
                    .get(&at.parent?)
                    .filter(|parent| parent.started <= at.started)?;
            }
            None
        };
        let mut rows: Vec<Row> = Vec::new();
        for process in table {
            let Some(owner) = owner(process) else {
                continue;
            };
            let at = rows.iter().position(|row| row.owner == owner);
            let row = match at {
                Some(at) => &mut rows[at],
                None => {
                    rows.push(Row {
                        owner,
                        cpu: 0.,
                        memory: 0,
                    });
                    rows.last_mut().expect("just pushed")
                }
            };
            row.cpu += process.cpu;
            row.memory += process.rss;
        }
        for row in &mut rows {
            row.cpu /= cores.max(1) as f32;
        }
        rows.sort_by_key(|row| std::cmp::Reverse(row.memory));
        Reading {
            cpu: rows.iter().map(|row| row.cpu).sum(),
            memory: rows.iter().map(|row| row.memory).sum(),
            rows,
        }
    }
}

/// Percent of one core a process used in `elapsed`, from all the CPU time it
/// had used `before` and has `now`; `None` before for one born since.
pub fn core_percent(before: Option<Duration>, now: Duration, elapsed: Duration) -> f32 {
    if elapsed.is_zero() {
        return 0.;
    }
    let used = now.saturating_sub(before.unwrap_or_default());
    (used.as_secs_f64() / elapsed.as_secs_f64() * 100.) as f32
}

/// How much of the computer something takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Normal,
    /// Over half of it.
    High,
    /// Over three quarters.
    Critical,
}

impl Level {
    /// Of a share from 0 to 100.
    pub fn of(share: f32) -> Self {
        match share {
            s if s > 75. => Self::Critical,
            s if s > 50. => Self::High,
            _ => Self::Normal,
        }
    }
}

/// `memory`'s share of `total`, 0 to 100.
pub fn share(memory: u64, total: u64) -> f32 {
    if total == 0 {
        return 0.;
    }
    (memory as f64 / total as f64 * 100.) as f32
}

/// The figure that takes the most room of those [`percent`] writes, and of
/// those [`memory`] does: a figure's place is as wide as them, so nothing
/// moves as it changes.
pub const WIDEST_SHARE: f32 = 100.;
pub const WIDEST_MEMORY: &str = "00.0\u{a0}GB";

/// A share as "9 %", the way the language writes it (`pattern`, "{} %").
pub fn percent(share: f32, pattern: &str) -> String {
    pattern.replace("{}", &format!("{:.0}", share.clamp(0., 100.)))
}

/// [`percent`] with a decimal while it is small: "7,6 %". `point` is the
/// language's.
pub fn percent_of_row(share: f32, pattern: &str, point: &str) -> String {
    let share = share.clamp(0., 100.);
    if share >= 9.95 {
        return percent(share, pattern);
    }
    let figure = format!("{share:.1}");
    let figure = figure.strip_suffix(".0").unwrap_or(&figure);
    pattern.replace("{}", &figure.replace('.', point))
}

/// Bytes as "174 MB" or "2,6 GB" (of 1024 MB, as Activity Monitor counts
/// them), with the language's decimal `point`. The space doesn't break.
pub fn memory(bytes: u64, point: &str) -> String {
    let mb = bytes as f64 / f64::from(1 << 20);
    let gb = mb / 1024.;
    if mb < 999.5 {
        format!("{mb:.0}\u{a0}MB")
    } else if gb < 99.95 {
        format!("{}\u{a0}GB", format!("{gb:.1}").replace('.', point))
    } else {
        format!("{gb:.0}\u{a0}GB")
    }
}

/// [`memory`] of what doesn't change, a computer's: "16 GB".
pub fn memory_whole(bytes: u64, point: &str) -> String {
    memory(bytes, point).replace(&format!("{point}0\u{a0}"), "\u{a0}")
}

/// How far back the detail's lines go.
pub const HISTORY: Duration = Duration::from_secs(5 * 60);

/// The least time the lines cover, so the first figures don't fill them.
pub const SHORTEST: Duration = Duration::from_secs(60);

/// The figures of the last minutes, each with when it was taken.
#[derive(Debug, Clone, Default)]
pub struct History(VecDeque<(Duration, f32, u64)>);

impl History {
    /// Add what was measured `at` (since any fixed moment, never going
    /// back), and forget what is older than [`HISTORY`].
    pub fn push(&mut self, at: Duration, cpu: f32, memory: u64) {
        self.0.push_back((at, cpu, memory));
        while let Some((first, ..)) = self.0.front()
            && at.saturating_sub(*first) > HISTORY
        {
            self.0.pop_front();
        }
    }

    /// Each CPU share with its place in those minutes: 1 is the last one and
    /// 0 the first, or [`SHORTEST`] before the last while there is less.
    pub fn cpu(&self) -> impl Iterator<Item = (f32, f32)> {
        self.places().map(|(place, cpu, _)| (place, cpu))
    }

    /// Each amount of memory with its place, as [`Self::cpu`].
    pub fn memory(&self) -> impl Iterator<Item = (f32, u64)> {
        self.places().map(|(place, _, memory)| (place, memory))
    }

    fn places(&self) -> impl Iterator<Item = (f32, f32, u64)> {
        let moment = |entry: Option<&(Duration, f32, u64)>| entry.map_or(Duration::ZERO, |e| e.0);
        let last = moment(self.0.back());
        let span = (last - moment(self.0.front())).max(SHORTEST);
        self.0.iter().map(move |(at, cpu, memory)| {
            let ago = (last - *at).as_secs_f32() / span.as_secs_f32();
            (1. - ago, *cpu, *memory)
        })
    }
}

/// How much of the meter the title bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    Full,
    /// Its icons, without the figures.
    Icons,
    #[default]
    Hidden,
}

/// How wide the meter is whole and with only its icons (px at 100 %).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Need {
    pub full: f32,
    pub icons: f32,
}

/// What stays free at the title bar's left for the workspace and its tabs
/// while the figures show, and while only the icons do (px at 100 %).
pub const ROOM_WITH_FIGURES: f32 = 300.;
pub const ROOM_WITH_ICONS: f32 = 160.;

/// What of the meter fits in a title bar `bar` wide whose other buttons take
/// `others` (px at 100 %): the figures yield first, then the icons, so no
/// button is ever pushed out by them.
pub fn fit(bar: f32, others: f32, need: Need) -> Fit {
    let room = bar - others;
    if room >= need.full + ROOM_WITH_FIGURES {
        Fit::Full
    } else if room >= need.icons + ROOM_WITH_ICONS {
        Fit::Icons
    } else {
        Fit::Hidden
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;
    const GB: u64 = 1 << 30;

    fn process(pid: u32, parent: u32, cpu: f32, mb: u64) -> Process {
        Process {
            pid,
            parent: (parent != 0).then_some(parent),
            name: String::new(),
            cpu,
            rss: mb * MB,
            started: 100,
        }
    }

    fn roots(known: &[u32]) -> Roots {
        Roots {
            app: 10,
            server: Some(20),
            known: known.to_vec(),
            unnamed: false,
        }
    }

    fn row(reading: &Reading, owner: Owner) -> Option<(f32, u64)> {
        let row = reading.rows.iter().find(|row| row.owner == owner)?;
        Some((row.cpu, row.memory / MB))
    }

    #[test]
    fn every_process_counts_once_for_the_nearest_of_its_roots() {
        // The app (10) with a terminal's shell (11), its command (12) and the
        // bridge (13) that started the server (20), whose agents are 21 and
        // 22; 21 has a subagent (23) that runs a build (24). 30 is another
        // program's.
        let table = [
            process(1, 0, 90., 900),
            process(10, 1, 20., 100),
            process(11, 10, 0., 5),
            process(12, 11, 10., 50),
            process(13, 10, 0., 1),
            process(20, 13, 0., 15),
            process(21, 20, 40., 200),
            process(22, 20, 0., 150),
            process(23, 21, 20., 300),
            process(24, 23, 100., 1500),
            process(30, 1, 100., 4000),
        ];
        let reading = Meter::default().read(&table, &roots(&[21, 22, 11]), 10);
        // Of all the cores together: 160 % of one core is 16 % of ten.
        assert_eq!(row(&reading, Owner::Known(0)), Some((16., 2000)));
        assert_eq!(row(&reading, Owner::Known(1)), Some((0., 150)));
        assert_eq!(row(&reading, Owner::Known(2)), Some((1., 55)));
        assert_eq!(row(&reading, Owner::App), Some((2., 101)));
        assert_eq!(row(&reading, Owner::Server), Some((0., 15)));
        // The heaviest first, and nothing in no row nor in two.
        let order: Vec<Owner> = reading.rows.iter().map(|row| row.owner).collect();
        assert_eq!(
            order,
            [
                Owner::Known(0),
                Owner::Known(1),
                Owner::App,
                Owner::Known(2),
                Owner::Server
            ]
        );
        assert_eq!(reading.memory, 2321 * MB);
        assert_eq!(reading.cpu, 19.);
        assert_eq!(
            reading.rows.iter().map(|row| row.memory).sum::<u64>(),
            reading.memory
        );
    }

    #[test]
    fn a_pid_used_again_by_another_program_is_not_the_agent() {
        let app = process(10, 1, 0., 100);
        let server = process(20, 1, 0., 15);
        let agent = process(21, 20, 0., 200);
        let mut meter = Meter::default();
        let first = [app.clone(), server.clone(), agent.clone()];
        let reading = meter.read(&first, &roots(&[21]), 4);
        assert_eq!(row(&reading, Owner::Known(0)), Some((0., 200)));

        // The agent ended and its pid is now something of another program.
        let elsewhere = Process {
            parent: Some(1),
            started: 200,
            ..process(21, 1, 50., 3000)
        };
        let reading = meter.read(&[app.clone(), server.clone(), elsewhere], &roots(&[21]), 4);
        assert_eq!(row(&reading, Owner::Known(0)), None);
        assert_eq!(reading.memory, 115 * MB);

        // Or of the app itself: it counts, but not as that agent.
        let ours = Process {
            started: 200,
            ..process(21, 10, 0., 7)
        };
        let reading = meter.read(&[app.clone(), server.clone(), ours], &roots(&[21]), 4);
        assert_eq!(row(&reading, Owner::Known(0)), None);
        assert_eq!(row(&reading, Owner::App), Some((0., 107)));

        // A process older than the one that has its parent's pid isn't its
        // child, and two that name each other end the climb.
        let orphan = Process {
            started: 50,
            ..process(40, 10, 0., 500)
        };
        let loops = [process(50, 51, 0., 500), process(51, 50, 0., 500)];
        let table: Vec<Process> = [app, server, orphan].into_iter().chain(loops).collect();
        assert_eq!(meter.read(&table, &roots(&[]), 4).memory, 115 * MB);
    }

    #[test]
    fn agents_an_older_server_does_not_tell_apart_go_in_one_row() {
        let table = [
            process(10, 1, 0., 100),
            process(20, 1, 0., 15),
            process(21, 20, 4., 200),
            process(22, 20, 4., 150),
            process(23, 22, 0., 50),
        ];
        let unnamed = Roots {
            unnamed: true,
            ..roots(&[])
        };
        let reading = Meter::default().read(&table, &unnamed, 4);
        assert_eq!(row(&reading, Owner::Agents), Some((2., 400)));
        assert_eq!(row(&reading, Owner::Server), Some((0., 15)));
        // A newer one's other processes are the server's own.
        let reading = Meter::default().read(&table, &roots(&[21]), 4);
        assert_eq!(row(&reading, Owner::Known(0)), Some((1., 200)));
        assert_eq!(row(&reading, Owner::Server), Some((1., 215)));
        assert_eq!(row(&reading, Owner::Agents), None);
    }

    #[test]
    fn without_a_server_the_agents_hang_from_the_app() {
        let table = [
            process(10, 1, 0., 100),
            process(11, 10, 0., 200),
            process(20, 1, 0., 15),
        ];
        let alone = Roots {
            server: None,
            ..roots(&[11, 99])
        };
        let reading = Meter::default().read(&table, &alone, 0);
        assert_eq!(row(&reading, Owner::Known(0)), Some((0., 200)));
        assert_eq!(row(&reading, Owner::Server), None);
        assert_eq!(row(&reading, Owner::Known(1)), None, "one that is gone");
        assert_eq!(reading.memory, 300 * MB);
    }

    #[test]
    fn a_processs_cpu_is_what_it_used_between_two_readings() {
        let ms = Duration::from_millis;
        assert_eq!(core_percent(Some(ms(500)), ms(1500), ms(2000)), 50.);
        // Born since: all it used. Its clock never goes back.
        assert_eq!(core_percent(None, ms(4000), ms(2000)), 200.);
        assert_eq!(core_percent(Some(ms(900)), ms(100), ms(2000)), 0.);
        assert_eq!(core_percent(None, ms(100), Duration::ZERO), 0.);
    }

    #[test]
    fn the_colour_changes_over_half_and_over_three_quarters() {
        for (share, level) in [
            (0., Level::Normal),
            (50., Level::Normal),
            (50.1, Level::High),
            (75., Level::High),
            (75.1, Level::Critical),
            (100., Level::Critical),
        ] {
            assert_eq!(Level::of(share), level, "{share}");
        }
        assert_eq!(Level::of(share(9 * GB, 16 * GB)), Level::High);
        assert_eq!(Level::of(share(13 * GB, 16 * GB)), Level::Critical);
        assert_eq!(share(GB, 0), 0.);
    }

    #[test]
    fn figures_are_written_short_in_each_language() {
        let (es, en) = ("{}\u{a0}%", "{}%");
        assert_eq!(percent(9.4, es), "9\u{a0}%");
        assert_eq!(percent(9.4, en), "9%");
        assert_eq!(percent(130., es), "100\u{a0}%");
        assert_eq!(percent_of_row(7.64, es, ","), "7,6\u{a0}%");
        assert_eq!(percent_of_row(1.2, en, "."), "1.2%");
        assert_eq!(percent_of_row(0.02, es, ","), "0\u{a0}%");
        assert_eq!(percent_of_row(3., es, ","), "3\u{a0}%");
        assert_eq!(percent_of_row(12.6, es, ","), "13\u{a0}%");

        let gb = |n: f64| (n * GB as f64) as u64;
        assert_eq!(memory(174 * MB, ","), "174\u{a0}MB");
        assert_eq!(memory(999 * MB, ","), "999\u{a0}MB");
        assert_eq!(memory(1000 * MB, ","), "1,0\u{a0}GB");
        assert_eq!(memory(gb(2.6), ","), "2,6\u{a0}GB");
        assert_eq!(memory(gb(2.6), "."), "2.6\u{a0}GB");
        assert_eq!(memory(gb(99.97), ","), "100\u{a0}GB");
        assert_eq!(memory_whole(16 * GB, ","), "16\u{a0}GB");
        assert_eq!(memory_whole(gb(7.5), ","), "7,5\u{a0}GB");
        // No figure is wider than the room kept for it.
        for n in [1, 9, 10, 100, 999, 1000, 9_999, 99_999, 101_000, 1_000_000] {
            let wide = memory(n * MB, ",").chars().count();
            assert!(wide <= WIDEST_MEMORY.chars().count(), "{n} MB");
        }
    }

    #[test]
    fn it_is_off_until_it_is_turned_on() {
        assert!(!Setting::from_json(None).measures());
        assert!(!Setting::from_json(Some(&json!("yes"))).measures());
        let on = Setting::from_json(None).turned(true);
        assert!(on.measures() && on.cpu && on.memory);
        assert_eq!(Setting::from_json(Some(&on.to_json())), on);

        // Each figure by itself; the last one turned off turns it all off,
        // and turning it on again brings both back.
        let memory = on.with(Figure::Cpu, false);
        assert_eq!(
            (memory.show, memory.cpu, memory.memory),
            (true, false, true)
        );
        assert_eq!(Setting::from_json(Some(&memory.to_json())), memory);
        let none = memory.with(Figure::Memory, false);
        assert!(!none.measures());
        assert_eq!(none.turned(true), on);
        // Off by its switch, it remembers the choice.
        assert_eq!(memory.turned(false).turned(true), memory);
        // One saved with no figure measures nothing either.
        let odd = json!({"show": true, "cpu": false, "memory": false});
        assert!(!Setting::from_json(Some(&odd)).measures());
    }

    #[test]
    fn it_keeps_the_last_minutes_only() {
        let mut history = History::default();
        let at = Duration::from_secs;
        for n in 0..=HISTORY.as_secs() / 60 + 2 {
            history.push(at(n * 60), n as f32, n * MB);
        }
        let cpu: Vec<f32> = history.cpu().map(|(_, cpu)| cpu).collect();
        assert_eq!(cpu, [2., 3., 4., 5., 6., 7.]);
        // Each one's place in those minutes, the last at the end.
        let places: Vec<f32> = history.memory().map(|(place, _)| place).collect();
        assert_eq!(places.first(), Some(&0.));
        assert_eq!(places.last(), Some(&1.));
        // A shorter past takes all the room, but the first moments don't.
        for (seconds, first) in [(120, 0.), (60, 0.), (15, 0.75)] {
            let mut short = History::default();
            short.push(at(0), 1., MB);
            short.push(at(seconds), 1., MB);
            let places: Vec<f32> = short.cpu().map(|(place, _)| place).collect();
            assert_eq!(places, [first, 1.], "{seconds} s");
        }
    }

    #[test]
    fn the_figures_go_before_the_icons_and_those_before_a_button() {
        let need = Need {
            full: 160.,
            icons: 60.,
        };
        let others = 200.;
        let full = others + need.full + ROOM_WITH_FIGURES;
        let icons = others + need.icons + ROOM_WITH_ICONS;
        assert!(icons < full);
        assert_eq!(fit(full, others, need), Fit::Full);
        assert_eq!(fit(full - 1., others, need), Fit::Icons);
        assert_eq!(fit(icons, others, need), Fit::Icons);
        assert_eq!(fit(icons - 1., others, need), Fit::Hidden);
        // Another button in the bar counts too.
        assert_eq!(fit(full, others + 32., need), Fit::Icons);
    }
}
