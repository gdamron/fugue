//! Exact times, within what [`Rat`] can hold.

use crate::music::Rat;

/// The most `<divisions>` in a quarter note. MusicXML advises 16383, but
/// scores are written with more (20160, 27720) to divide by many tuplets.
pub(super) const MAX_DIVISIONS: i64 = u32::MAX as i64;

/// The longest piece, in quarter notes: some 14 hours at 120 to the minute.
const MAX_QUARTERS: i64 = 100_000;

/// The largest common denominator of a document's times. Every time is then
/// a multiple of `1/MAX_DENOMINATOR` or coarser and at most `2 *
/// MAX_QUARTERS` long, so adding two makes no product or sum above
/// `4 * MAX_QUARTERS * MAX_DENOMINATOR^2`, which an `i64` holds.
const MAX_DENOMINATOR: i64 = 4_000_000;

const _: () = assert!(MAX_DENOMINATOR < i64::MAX / (4 * MAX_QUARTERS * MAX_DENOMINATOR));
// Nor does a least common multiple, taken before it is held to the limit.
const _: () = assert!(MAX_DENOMINATOR < i64::MAX / u32::MAX as i64);

/// Makes every time a document is read into, all parts together.
pub(super) struct Times {
    /// The least common denominator of those made so far.
    denominator: i64,
}

impl Times {
    pub(super) fn new() -> Self {
        Self { denominator: 1 }
    }

    /// `num / den` quarter notes, `den` positive and within a `u32`.
    pub(super) fn quarters(&mut self, num: i64, den: i64) -> Result<Rat, String> {
        let time = within_piece(Rat::new(num, den))?;
        // Their least common multiple: `a / gcd(a, b) * b`.
        let common = Rat::new(self.denominator, time.den()).num() * time.den();
        if common > MAX_DENOMINATOR {
            return Err("the note lengths so far share no rhythm grid coarse enough".to_string());
        }
        self.denominator = common;
        Ok(time)
    }
}

/// `time`, unless it is past the longest piece.
pub(super) fn within_piece(time: Rat) -> Result<Rat, String> {
    if time.num() / time.den() >= MAX_QUARTERS {
        return Err(format!("the piece runs past {MAX_QUARTERS} quarter notes"));
    }
    Ok(time)
}
