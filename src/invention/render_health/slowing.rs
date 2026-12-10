//! The forced-slow hook's spin (see [`ForcedSlow`]).

use crate::ForcedSlow;

/// What the hook owes across renders. Audio thread: arithmetic and clock
/// reads only.
#[derive(Clone, Debug, Default)]
pub(crate) struct Slowing {
    /// The hook it last spun for; a change starts afresh.
    slow: ForcedSlow,
    /// Milliseconds still owed (negative: spun over, to take off the next).
    owed: f64,
    /// Frames since the last stall.
    since_stall: u64,
}

impl Slowing {
    /// After a render of `frames` frames at `sample_rate` that started at
    /// `started` (milliseconds on `now`'s clock): spins until it has taken
    /// what `slow` asks. A share spins from the render's start, so it
    /// covers the render's own time; a stall spins its extra milliseconds
    /// after it, on one render per second of audio. What one spin overshoots
    /// (a coarse clock steps past the mark) the next spins less, by at
    /// most one render's due. A clock that goes back (a wall clock set
    /// back, as `Date.now()` can be) ends the spin and what it owes, rather
    /// than waiting for the clock to catch up.
    pub(crate) fn spin(
        &mut self,
        slow: ForcedSlow,
        started: f64,
        frames: usize,
        sample_rate: u32,
        mut now: impl FnMut() -> f64,
    ) {
        if slow != self.slow {
            *self = Self {
                slow,
                ..Self::default()
            };
        }
        let rate = u64::from(sample_rate.max(1));
        let (from, due) = match slow {
            ForcedSlow::Off => return,
            ForcedSlow::Share(share) => {
                let duration = frames as f64 * 1000.0 / rate as f64;
                (started, f64::from(share).max(0.0) * duration)
            }
            ForcedSlow::StallEverySecond { ms } => {
                self.since_stall += frames as u64;
                let stalls = self.since_stall / rate;
                if stalls == 0 {
                    return;
                }
                self.since_stall %= rate;
                (now(), f64::from(ms).max(0.0) * stalls as f64)
            }
        };
        self.owed += due;
        let mut last = from;
        loop {
            let at = now();
            if at < last {
                self.owed = 0.0;
                return;
            }
            let spent = at - from;
            if spent >= self.owed {
                self.owed = (self.owed - spent).max(-due);
                return;
            }
            last = at;
            std::hint::spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A clock in whole milliseconds, as a browser's `Date.now()`, that
    /// moves on `step` ms each time it is read.
    struct Coarse {
        ms: Cell<f64>,
        step: f64,
    }

    impl Coarse {
        fn read(&self) -> f64 {
            let at = self.ms.get();
            self.ms.set(at + self.step);
            at.floor()
        }
    }

    /// A 128-frame quantum at 48 kHz lasts 2.67 ms: at 90% on a whole-ms
    /// clock each render spins 2 or 3 ms, and they average 90%.
    #[test]
    fn a_share_on_a_whole_millisecond_clock_averages_out() {
        let clock = Coarse {
            ms: Cell::new(0.0),
            step: 0.01,
        };
        let mut slowing = Slowing::default();
        let renders = 48_000 / 128;
        let begun = clock.read();
        for _ in 0..renders {
            let started = clock.read();
            slowing.spin(ForcedSlow::Share(0.9), started, 128, 48_000, || {
                clock.read()
            });
        }
        let spent = clock.read() - begun;
        assert!((890.0..=912.0).contains(&spent), "{spent} ms for 900 owed");
    }

    #[test]
    fn a_stall_comes_once_a_second_of_audio() {
        let clock = Coarse {
            ms: Cell::new(0.0),
            step: 0.01,
        };
        let mut slowing = Slowing::default();
        let mut long = 0;
        for _ in 0..3 * 48_000 / 128 {
            let started = clock.read();
            slowing.spin(
                ForcedSlow::StallEverySecond { ms: 25.0 },
                started,
                128,
                48_000,
                || clock.read(),
            );
            if clock.read() - started >= 25.0 {
                long += 1;
            }
        }
        assert_eq!(long, 3);
    }

    /// The clock is set back an hour mid-spin: the spin ends instead of
    /// spinning out the hour, and owes nothing after.
    #[test]
    fn a_clock_set_back_ends_the_spin() {
        let reads = Cell::new(0u32);
        let clock = || {
            let n = reads.get() + 1;
            reads.set(n);
            assert!(n < 10_000, "spun on after the clock went back");
            match n {
                ..=10 => f64::from(n) * 0.1,
                _ => f64::from(n) * 0.1 - 3_600_000.0,
            }
        };
        let mut slowing = Slowing::default();
        let stall = ForcedSlow::StallEverySecond { ms: 25.0 };
        slowing.spin(stall, 0.0, 48_000, 48_000, clock);
        assert_eq!(slowing.owed, 0.0);
    }

    #[test]
    fn off_reads_no_clock() {
        let mut slowing = Slowing::default();
        slowing.spin(ForcedSlow::Off, 0.0, 128, 48_000, || {
            panic!("read the clock")
        });
    }
}
