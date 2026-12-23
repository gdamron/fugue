//! The 1 s windows a paced render's time is measured over, and whether it
//! is short of time.

/// A window's duration, in milliseconds.
const WINDOW_MS: f64 = 1000.0;
/// A window's share over which a render becomes short of time.
const SHORT_OVER: f64 = 0.70;
/// A window's share under which it counts as calm while short of time.
const CALM_UNDER: f64 = 0.50;
/// Calm windows in a row after which a render is no longer short of time.
const CALM_WINDOWS: u8 = 5;

/// Tumbling windows of one second of audio each, from the first render
/// measured: the render time spent on each window's frames over their
/// duration is its share. Short of time once a share is over [`SHORT_OVER`];
/// no longer after [`CALM_WINDOWS`] in a row each under [`CALM_UNDER`] (any
/// other starts the count again). Audio thread: plain arithmetic.
#[derive(Clone, Debug)]
pub(crate) struct TimeWindows {
    /// Frames in a window: the sample rate.
    window: u64,
    /// Frames in the window filling now.
    frames: u64,
    /// Render milliseconds spent on them.
    ms: f64,
    short: bool,
    /// Calm windows in a row while short.
    calm: u8,
    /// The last completed window's share.
    share: Option<f64>,
}

impl TimeWindows {
    /// Windows of one second at `sample_rate`.
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            window: u64::from(sample_rate.max(1)),
            frames: 0,
            ms: 0.0,
            short: false,
            calm: 0,
            share: None,
        }
    }

    /// Whether the render is short of time.
    pub(crate) fn short(&self) -> bool {
        self.short
    }

    /// The last completed window's share of its duration spent rendering.
    pub(crate) fn share(&self) -> Option<f64> {
        self.share
    }

    /// Whether a render of `frames` frames would close a window.
    pub(crate) fn closes_with(&self, frames: u64) -> bool {
        frames >= self.window - self.frames
    }

    /// Counts a render of `frames` frames that took `ms` milliseconds. A
    /// render that straddles windows is shared between them by frames.
    /// A negative `ms`, from a clock that stepped back, counts as none.
    /// Returns whether a window closed.
    pub(crate) fn add(&mut self, frames: u64, ms: f64) -> bool {
        let ms = ms.max(0.0);
        let (mut left, mut ms_left, mut closed) = (frames, ms, false);
        while left > 0 {
            let take = left.min(self.window - self.frames);
            let part = if take == left {
                ms_left
            } else {
                ms * take as f64 / frames as f64
            };
            self.frames += take;
            self.ms += part;
            left -= take;
            ms_left -= part;
            if self.frames == self.window {
                self.close();
                closed = true;
            }
        }
        closed
    }

    fn close(&mut self) {
        let share = self.ms / WINDOW_MS;
        self.share = Some(share);
        self.frames = 0;
        self.ms = 0.0;
        if !self.short {
            self.short = share > SHORT_OVER;
            self.calm = 0;
        } else if share < CALM_UNDER {
            self.calm += 1;
            if self.calm >= CALM_WINDOWS {
                self.short = false;
                self.calm = 0;
            }
        } else {
            self.calm = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One window at `share` of its duration, in 128-frame renders.
    fn second(windows: &mut TimeWindows, share: f64) -> bool {
        let render_ms = 128.0 * 1000.0 / 48_000.0 * share;
        let mut closed = false;
        for _ in 0..48_000 / 128 {
            closed |= windows.add(128, render_ms);
        }
        assert!(closed);
        windows.short()
    }

    #[test]
    fn short_over_70_percent_and_back_after_five_calm_windows_in_a_row() {
        let mut windows = TimeWindows::new(48_000);
        assert_eq!(windows.share(), None);
        assert!(!second(&mut windows, 0.69));
        assert!(second(&mut windows, 0.71));
        assert!((windows.share().unwrap() - 0.71).abs() < 1e-9);
        for _ in 0..4 {
            assert!(second(&mut windows, 0.3));
        }
        assert!(second(&mut windows, 0.51), "not calm: the count restarts");
        for _ in 0..4 {
            assert!(second(&mut windows, 0.49));
        }
        assert!(!second(&mut windows, 0.49));
    }

    #[test]
    fn a_render_straddling_windows_is_shared_by_frames() {
        let mut windows = TimeWindows::new(1000);
        assert!(!windows.add(750, 600.0));
        // 250 frames of this render finish the first window, with a quarter
        // of its time: 600 + 200 ms over 1000 ms.
        assert!(windows.add(1000, 800.0));
        assert!((windows.share().unwrap() - 0.8).abs() < 1e-9);
        assert!(windows.short());
        // The other 750 frames and 600 ms open the next window.
        assert!(windows.add(250, 0.0));
        assert!((windows.share().unwrap() - 0.6).abs() < 1e-9);
    }

    #[test]
    fn a_clock_that_steps_back_adds_no_time_to_either_window() {
        let mut windows = TimeWindows::new(1000);
        assert!(!windows.add(750, 600.0));
        // The straddling render reads as negative: neither window may lose
        // time already spent, nor gain time that never was.
        assert!(windows.add(1000, -800.0));
        assert!((windows.share().unwrap() - 0.6).abs() < 1e-9);
        assert!(!windows.short());
        assert!(windows.add(250, 0.0));
        assert_eq!(windows.share(), Some(0.0));
    }
}
