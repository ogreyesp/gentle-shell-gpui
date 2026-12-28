//! Stopping what runs, from another thread: no sooner than it runs, and never
//! what comes after it.

use super::locked;
use std::{
    sync::{Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// How often the server is told again, and how many times.
const AGAIN: Duration = Duration::from_millis(250);
const TIMES: usize = 20;

#[derive(Default)]
pub(super) struct Stopper {
    state: Mutex<State>,
    ended: Condvar,
    /// Held while the server is told: nothing else begins meanwhile, or it
    /// could be what stops.
    telling: Mutex<()>,
}

#[derive(Default)]
struct State {
    /// The number of what runs.
    now: Option<u64>,
    last: u64,
    asked: bool,
    /// When the server was told of it, each time.
    told: Vec<Instant>,
}

/// Something that runs, until it is dropped.
pub(super) struct Running<'a>(&'a Stopper);

impl Stopper {
    pub(super) fn begin(&self) -> Running<'_> {
        let mut state = locked(&self.state);
        state.last += 1;
        state.now = Some(state.last);
        state.asked = false;
        state.told.clear();
        Running(self)
    }

    /// Tells the server until what runs now is over. It may be told before it
    /// began there, where nothing hears it.
    pub(super) fn cancel(&self, tell: impl Fn()) {
        let Some(now) = locked(&self.state).now else {
            return;
        };
        for _ in 0..TIMES {
            let telling = locked(&self.telling);
            {
                let mut state = locked(&self.state);
                if state.now != Some(now) {
                    return;
                }
                state.asked = true;
            }
            let at = Instant::now();
            tell();
            locked(&self.state).told.push(at);
            drop(telling);
            let state = locked(&self.state);
            let waited = self
                .ended
                .wait_timeout_while(state, AGAIN, |state| state.now == Some(now));
            if waited.unwrap_or_else(PoisonError::into_inner).0.now != Some(now) {
                return;
            }
        }
    }
}

impl Running<'_> {
    /// Whether it was told to stop.
    pub(super) fn is_asked(&self) -> bool {
        locked(&self.0.state).asked
    }

    /// It ends, and until when a stop of it may still be on its way to the
    /// server: one at most was `heard`, and no other takes longer to get
    /// there than the first one did.
    pub(super) fn echo(self, heard: bool) -> Option<Instant> {
        let _telling = locked(&self.0.telling);
        let mut state = locked(&self.0.state);
        state.now = None;
        let (first, last) = (state.told.first()?, state.told.last()?);
        let more = state.told.len() > usize::from(heard);
        more.then(|| *last + first.elapsed() + AGAIN)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let _telling = locked(&self.0.telling);
        locked(&self.0.state).now = None;
        self.0.ended.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    };

    #[test]
    fn nothing_is_told_when_nothing_runs() {
        let stopper = Stopper::default();
        stopper.cancel(|| panic!("told"));
        drop(stopper.begin());
        stopper.cancel(|| panic!("told"));
        assert!(!stopper.begin().is_asked());
    }

    #[test]
    fn it_is_told_again_until_it_is_over() {
        let stopper = Stopper::default();
        let told = AtomicUsize::new(0);
        let running = stopper.begin();
        thread::scope(|scope| {
            scope.spawn(|| {
                stopper.cancel(|| {
                    told.fetch_add(1, Ordering::SeqCst);
                });
            });
            // The first time nothing heard it.
            while told.load(Ordering::SeqCst) < 2 {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(running.is_asked());
            drop(running);
        });
        // What comes next isn't what was stopped.
        assert!(!stopper.begin().is_asked());
    }

    #[test]
    fn it_is_known_whether_one_is_still_on_its_way() {
        let stopper = Stopper::default();
        assert!(stopper.begin().echo(false).is_none());
        // Told `times`, before it ends.
        let ended = |times: usize, heard: bool| {
            let running = stopper.begin();
            let told = AtomicUsize::new(0);
            thread::scope(|scope| {
                scope.spawn(|| {
                    stopper.cancel(|| {
                        told.fetch_add(1, Ordering::SeqCst);
                    });
                });
                while told.load(Ordering::SeqCst) < times {
                    thread::sleep(Duration::from_millis(5));
                }
                running.echo(heard)
            })
        };
        assert!(ended(1, true).is_none());
        assert!(ended(1, false).is_some());
        // As long as the first one took, after the last one.
        let until = ended(2, true).expect("the second is of nobody");
        assert!(until > Instant::now() + AGAIN / 2);
        assert!(stopper.begin().echo(true).is_none());
    }
}
