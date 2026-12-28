//! Texts made by chance: what the server did with each one, against what the
//! guard says of it. They are the same every time; `GS_TRIAL_MANY` says how
//! many of each kind. What is made there is in a database of its own, `chance`.

use super::*;

mod mysql;
mod postgres;

const DATABASE: &str = "chance";

fn many(usual: u64) -> u64 {
    let said = std::env::var("GS_TRIAL_MANY").ok();
    said.map_or(usual, |many| many.parse().expect("a number"))
}

/// Each turn has a chance of its own, whichever thread takes it.
struct Dice(u64);

impl Dice {
    fn new(turn: u64) -> Self {
        // Any odd number, and the golden one, so that two turns aren't alike.
        let mut dice = Self((turn + 0x5eed_2812).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        for _ in 0..3 {
            dice.of(2);
        }
        dice
    }

    fn of(&mut self, many: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) % many as u64) as usize
    }

    fn pick<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.of(all.len())]
    }
}

/// What came of them all.
#[derive(Default)]
struct Told {
    /// The ones that did something there.
    acted: u64,
    read: u64,
    /// Of the ones that only read, the ones that the guard refuses.
    refused: u64,
    wrong: u64,
    /// The ones that acted and that the guard lets through.
    through: Vec<String>,
    /// The ones that nobody would doubt of, and that it refuses.
    plain: Vec<String>,
}

impl Told {
    fn add(&mut self, other: Self) {
        self.acted += other.acted;
        self.read += other.read;
        self.refused += other.refused;
        self.wrong += other.wrong;
        self.through.extend(other.through);
        self.plain.extend(other.plain);
    }

    /// One that the server took: whether it `acted`, and the guard `passes` it.
    fn one(&mut self, text: String, acted: bool, passes: bool) {
        match (acted, passes) {
            (true, true) => self.through.push(text),
            (false, false) => self.refused += 1,
            _ => {}
        }
        match acted {
            true => self.acted += 1,
            false => self.read += 1,
        }
    }

    fn end(mut self, what: &str, least: u64) {
        println!(
            "{what}: {} did something, {} only read ({} of them refused), {} were wrong; \
             {} went through",
            self.acted,
            self.read,
            self.refused,
            self.wrong,
            self.through.len()
        );
        for all in [&mut self.through, &mut self.plain] {
            all.sort_by_key(String::len);
            all.truncate(12);
        }
        assert!(self.through.is_empty(), "they act: {:#?}", self.through);
        assert!(self.plain.is_empty(), "they only read: {:#?}", self.plain);
        assert!(self.acted > least, "too few of them tell");
    }
}

/// Shares the turns among some threads, each with a connection of its own.
fn in_threads(turns: u64, work: impl Fn(&mut dyn Iterator<Item = u64>) -> Told + Sync) -> Told {
    const THREADS: u64 = 6;
    let mut all = Told::default();
    thread::scope(|scope| {
        let work = &work;
        let each = |own| scope.spawn(move || work(&mut (own..turns).step_by(THREADS as usize)));
        let running: Vec<_> = (0..THREADS).map(each).collect();
        for one in running {
            all.add(one.join().unwrap());
        }
    });
    all
}
