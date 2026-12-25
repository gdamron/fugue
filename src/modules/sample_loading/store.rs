//! How a decoded sample's frames are held: at the file's own rate, a 16-bit
//! or 8-bit file as 16-bit integers, any other as 32-bit floats, and a mono
//! file once.
//!
//! A held integer reads back as exactly the float the decoder would have
//! made of it (`value / 32768`, a power-of-two scale), so holding the
//! smaller type changes no value read. Reads are allocation-free and run on
//! the audio thread.

/// A file's frames: its first channel and, for a file of two or more
/// channels, its second, both held the same way.
pub(crate) enum Frames {
    F32(Channels<f32>),
    I16(Channels<i16>),
}

/// One or two channels of the same length.
pub(crate) struct Channels<T> {
    pub(super) left: Box<[T]>,
    /// `None` for a mono file, whose one channel reads on both sides.
    pub(super) right: Option<Box<[T]>>,
}

/// The scale from a 16-bit integer to a float: `1 / 32768`, exact.
const I16_SCALE: f32 = 1.0 / 32768.0;

/// A held sample value.
pub(crate) trait Held: Copy {
    fn value(self) -> f32;
}

impl Held for f32 {
    #[inline]
    fn value(self) -> f32 {
        self
    }
}

impl Held for i16 {
    #[inline]
    fn value(self) -> f32 {
        f32::from(self) * I16_SCALE
    }
}

impl<T: Held> Channels<T> {
    /// Channels from a decoder, trimmed to the shorter one's length.
    pub(super) fn new(left: Vec<T>, right: Option<Vec<T>>) -> Self {
        let mut left = left;
        let right = right.map(|mut right| {
            let frames = left.len().min(right.len());
            left.truncate(frames);
            right.truncate(frames);
            right.into_boxed_slice()
        });
        Self {
            left: left.into_boxed_slice(),
            right,
        }
    }

    #[inline]
    fn len(&self) -> usize {
        self.left.len()
    }

    #[inline]
    fn frame(&self, frame: usize) -> (f32, f32) {
        let left = self.left[frame].value();
        let right = self
            .right
            .as_ref()
            .map_or(left, |right| right[frame].value());
        (left, right)
    }

    /// Both channels at fractional frame `pos`: the 4-point cubic kernel over
    /// the frames around it, with edge-clamped neighbors.
    ///
    /// Always inlined: runs once a frame for each fractional read of a file at
    /// the engine's rate, and four times for one at another rate. A whole-frame
    /// read runs it once at another rate, and never at the engine's.
    #[inline(always)]
    fn cubic(&self, pos: f64) -> (f32, f32) {
        let n = self.left.len();
        if n == 0 {
            return (0.0, 0.0);
        }
        let base = pos.floor() as isize;
        let frac = (pos - base as f64) as f32;
        let last = n as isize - 1;
        let at = |i: isize| i.clamp(0, last) as usize;
        let taps = taps(base).map(at);
        let left = cubic_read(&self.left, taps, frac);
        let right = (self.right.as_deref()).map_or(left, |right| cubic_read(right, taps, frac));
        (left, right)
    }
}

impl<T: Held> Channels<T> {
    /// Both channels at fractional engine-rate frame `pos` of a file at
    /// another rate, `ratio` source frames per engine frame and `len` engine
    /// frames long: the kernel over the four engine-rate frames around `pos`,
    /// each itself a kernel read of the file. The values a conversion of the
    /// whole file at load, then a read of it, gave.
    ///
    /// Never inlined: beside the read at the file's own rate, it would make
    /// that one save registers only this one needs.
    #[inline(never)]
    fn cubic_converted(&self, pos: f64, len: usize, ratio: f64) -> (f32, f32) {
        if len == 0 {
            return (0.0, 0.0);
        }
        let base = pos.floor() as isize;
        let frac = (pos - base as f64) as f32;
        let last = len as isize - 1;
        // Each kernel read is a call by name, so that `cubic` is inlined here:
        // inside the `map` it would be part of a closure the compiler may call.
        let [p0, p1, p2, p3] = taps(base).map(|i| i.clamp(0, last) as f64 * ratio);
        let (y0, y1) = (self.cubic(p0), self.cubic(p1));
        let (y2, y3) = (self.cubic(p2), self.cubic(p3));
        let left = cubic_hermite(y0.0, y1.0, y2.0, y3.0, frac);
        let right = if self.right.is_some() {
            cubic_hermite(y0.1, y1.1, y2.1, y3.1, frac)
        } else {
            left
        };
        (left, right)
    }
}

impl Frames {
    pub(crate) fn empty() -> Self {
        Self::F32(Channels::new(Vec::new(), None))
    }

    /// Length in the file's frames.
    #[inline]
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::F32(channels) => channels.len(),
            Self::I16(channels) => channels.len(),
        }
    }

    /// Both channels at `frame`; a mono file reads the same on both sides.
    #[inline]
    pub(crate) fn frame(&self, frame: usize) -> (f32, f32) {
        match self {
            Self::F32(channels) => channels.frame(frame),
            Self::I16(channels) => channels.frame(frame),
        }
    }

    /// Both channels at fractional frame `pos` with the shared cubic kernel.
    #[inline]
    pub(crate) fn cubic(&self, pos: f64) -> (f32, f32) {
        match self {
            Self::F32(channels) => channels.cubic(pos),
            Self::I16(channels) => channels.cubic(pos),
        }
    }

    /// See [`Channels::cubic_converted`].
    #[inline]
    pub(crate) fn cubic_converted(&self, pos: f64, len: usize, ratio: f64) -> (f32, f32) {
        match self {
            Self::F32(channels) => channels.cubic_converted(pos, len, ratio),
            Self::I16(channels) => channels.cubic_converted(pos, len, ratio),
        }
    }
}

/// One channel `frac` of the way between its middle two `taps`. Always
/// inlined: a read at another rate makes eight a frame, and a call to each
/// costs it about a fifth.
#[inline(always)]
fn cubic_read<T: Held>(channel: &[T], taps: [usize; 4], frac: f32) -> f32 {
    let [y0, y1, y2, y3] = taps.map(|i| channel[i].value());
    cubic_hermite(y0, y1, y2, y3, frac)
}

/// The four frames a cubic read at `base` uses. The offsets saturate, so a
/// position at the far end of the longest length a sample may have cannot
/// overflow before the taps are clamped to the sample.
#[inline]
fn taps(base: isize) -> [isize; 4] {
    [
        base.saturating_sub(1),
        base,
        base.saturating_add(1),
        base.saturating_add(2),
    ]
}

/// 4-point (Catmull-Rom) cubic Hermite interpolation between `y1` and `y2`,
/// where `t` is the fractional position in `[0, 1)`.
#[inline]
fn cubic_hermite(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + c0
}

/// Whether integer samples `bits` deep are held as 16-bit integers: 16-bit
/// files as they are, 8-bit ones widened by 8 bits. Other depths do not fit
/// a 16-bit integer's scale exactly and are held as floats.
pub(super) fn holds_as_i16(bits: u32) -> bool {
    bits == 16 || bits == 8
}

/// A decoded `bits`-deep integer sample (8 or 16 bits) as the 16-bit integer
/// that reads back as the same float.
#[inline]
pub(super) fn to_i16(value: i32, bits: u32) -> i16 {
    let widened = value << (16 - bits);
    // A valid file never leaves the range; a corrupt one is held at its edge.
    widened.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}
