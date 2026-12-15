//! Falling silent. Damped, the strings fall far under hearing within a
//! second or so, but a loop of feedback never reaches zero by itself. So
//! once nothing sent into the strings has reached [`SILENT`] for a whole
//! pass round them, with nothing moving the bridge, they are silenced to
//! exactly zero, on a grid of frames that no block size moves.
//!
//! The `bridge` input may be taken in a few frames after the strings play
//! (see `super::play`), so what it brings counts only once every way of
//! running the loop has taken it in: `back` frames on. Motion the bridge
//! takes in up to the frame they fall silent goes with them, however they
//! run: the strings drop it, and it is no longer counted.

/// Under this, in the strings' own units (about 146 dB under a loud
/// note's `audio`), a wave is silence.
pub(super) const SILENT: f32 = 1.0e-6;

/// The most frames the `bridge` input may be taken in late: the frame
/// history below holds twice as many.
pub(super) const MOST_BACK: usize = 32;

/// When the strings last carried anything, counted in frames played.
#[derive(Clone, Copy, Debug)]
pub(super) struct Quiet {
    /// Frames played since the module was built.
    pub now: u64,
    /// The frame count at frame 0 of the run under way.
    pub base: u64,
    /// The last frame something at least [`SILENT`] was sent into the
    /// strings, or the bridge moved by that much.
    pub loud_at: u64,
    /// Whether the strings were silenced, and nothing reached them since.
    pub silenced: bool,
    /// The first frame after they were last silenced: bridge motion before
    /// it went with them.
    heard_from: u64,
    /// Frames, by their count modulo 64, whose bridge motion was taken in
    /// but not yet counted: any at all, and at least [`SILENT`].
    moved: u64,
    loud: u64,
    /// Frames, by their count modulo 64, after which the strings were
    /// silent.
    hushed: u64,
}

impl Default for Quiet {
    fn default() -> Self {
        Self {
            now: 0,
            base: 0,
            loud_at: 0,
            silenced: true,
            heard_from: 0,
            moved: 0,
            loud: 0,
            hushed: 0,
        }
    }
}

impl Quiet {
    /// The bridge moved by `moved` at frame `frame` of the run.
    #[inline]
    pub fn took_in(&mut self, frame: usize, moved: f32) {
        let at = self.base + frame as u64;
        if at < self.heard_from {
            return;
        }
        let bit = 1u64 << (at % 64);
        if moved != 0.0 {
            self.moved |= bit;
        }
        if moved.abs() >= SILENT {
            self.loud |= bit;
        }
    }

    /// Frame `now` plays, sending at most `sent` into the strings: counts
    /// the bridge motion `back` frames ago, which every block size has
    /// taken in by now.
    #[inline]
    pub fn played(&mut self, sent: f32, back: usize) {
        if let Some(then) = self.now.checked_sub(back as u64) {
            let bit = 1u64 << (then % 64);
            if self.moved & bit != 0 {
                self.silenced = false;
            }
            if self.loud & bit != 0 {
                self.loud_at = self.loud_at.max(then);
            }
            self.moved &= !bit;
            self.loud &= !bit;
        }
        if sent != 0.0 {
            self.silenced = false;
        }
        if sent >= SILENT {
            self.loud_at = self.now;
        }
    }

    /// The strings were silenced at frame `now`, with the bridge motion
    /// taken in up to it.
    #[inline]
    pub fn hush(&mut self) {
        self.silenced = true;
        self.heard_from = self.now + 1;
        self.moved = 0;
        self.loud = 0;
    }

    /// Frame `now` has played: notes whether the strings are silent after
    /// it.
    #[inline]
    pub fn mark(&mut self) {
        let bit = 1u64 << (self.now % 64);
        match self.silenced {
            true => self.hushed |= bit,
            false => self.hushed &= !bit,
        }
    }

    /// Whether the strings were silent after frame `frame` of the run.
    #[inline]
    pub fn hushed_at(&self, frame: usize) -> bool {
        self.hushed & (1u64 << ((self.base + frame as u64) % 64)) != 0
    }

    /// The hammer was thrown at frame `now`: however softly, the strings
    /// are not silent until a whole pass after it has left them.
    #[inline]
    pub fn struck(&mut self) {
        self.silenced = false;
        self.loud_at = self.now;
    }

    /// Whether bridge motion was taken in that is not yet counted.
    pub fn pending(&self) -> bool {
        self.moved != 0
    }

    /// Whether the strings, not yet silenced, have carried nothing loud for
    /// `pass` frames, counting the bridge only to `back` frames ago.
    #[inline]
    pub fn fallen(&self, pass: usize, back: usize) -> bool {
        !self.silenced && self.now >= self.loud_at + (pass + back) as u64
    }
}
