//! Exact rhythmic time and note-value naming.
//!
//! [`Rat`] measures musical time as a reduced fraction of a quarter note, so
//! onsets, durations, and grids stay exact — no float rounding can move a
//! note off its true position. [`note_value_name`] names a duration in
//! notation terms (`quarter_note`, `16th_note`, `8th_triplet`, …), the
//! vocabulary used by `rhythm_grid` in `fugue.score.v1` assets.

/// An exact time value in quarter notes. Always reduced, denominator >= 1.
///
/// Comparing never overflows. A sum, difference or [`gcd`](Self::gcd) whose
/// reduced fraction does not fit two `i64`s panics rather than wrap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rat {
    num: i64,
    den: i64,
}

impl Rat {
    /// Creates a reduced rational.
    ///
    /// # Panics
    ///
    /// When `den` is not positive.
    pub fn new(num: i64, den: i64) -> Self {
        assert!(den > 0, "Rat denominator must be positive");
        let g = gcd(num.unsigned_abs().into(), den.unsigned_abs().into()).max(1) as i64;
        Self {
            num: num / g,
            den: den / g,
        }
    }

    /// Numerator of the reduced fraction.
    pub fn num(self) -> i64 {
        self.num
    }

    /// Denominator of the reduced fraction (always positive).
    pub fn den(self) -> i64 {
        self.den
    }

    /// GCD of two rationals: gcd(a/b, c/d) = gcd(ad, cb) / bd, never negative,
    /// and the other one's size when one is 0.
    ///
    /// The GCD of a set of onsets/durations is the coarsest grid every value
    /// sits on exactly — how importers infer a piece's rhythm grid.
    pub fn gcd(self, other: Rat) -> Rat {
        let (a, b) = self.crossed(other);
        let num = gcd(a.unsigned_abs(), b.unsigned_abs());
        Rat::reduced(num as i128, self.shared_den(other))
    }

    /// Both numerators over [`Self::shared_den`]. Products of two `i64`s, so
    /// their sum always fits.
    fn crossed(self, other: Rat) -> (i128, i128) {
        (
            i128::from(self.num) * i128::from(other.den),
            i128::from(other.num) * i128::from(self.den),
        )
    }

    /// The product of the denominators.
    fn shared_den(self, other: Rat) -> i128 {
        i128::from(self.den) * i128::from(other.den)
    }

    /// `num / den`, with `den` above 0, reduced.
    fn reduced(num: i128, den: i128) -> Rat {
        let shared = gcd(num.unsigned_abs(), den.unsigned_abs()) as i128;
        let part =
            |part: i128| i64::try_from(part / shared).expect("a fraction that fits two i64s");
        Rat {
            num: part(num),
            den: part(den),
        }
    }

    /// `self / grid` when it is an exact non-negative integer — the step
    /// index (or step count) of this time value on a rhythm grid.
    pub fn div_exact(self, grid: Rat) -> Option<i64> {
        let num = i128::from(self.num) * i128::from(grid.den);
        let den = i128::from(self.den) * i128::from(grid.num);
        let exact = den != 0 && num % den == 0;
        exact
            .then(|| i64::try_from(num / den).ok())
            .flatten()
            .filter(|steps| *steps >= 0)
    }

    /// Whether the value is 0.
    pub fn is_zero(self) -> bool {
        self.num == 0
    }

    /// Whether the value is below 0.
    pub fn is_negative(self) -> bool {
        self.num < 0
    }

    /// Whether the value is above 0.
    pub fn is_positive(self) -> bool {
        self.num > 0
    }
}

impl std::ops::Add for Rat {
    type Output = Rat;

    fn add(self, other: Rat) -> Rat {
        let (a, b) = self.crossed(other);
        Rat::reduced(a + b, self.shared_den(other))
    }
}

impl std::ops::Sub for Rat {
    type Output = Rat;

    fn sub(self, other: Rat) -> Rat {
        let (a, b) = self.crossed(other);
        Rat::reduced(a - b, self.shared_den(other))
    }
}

impl PartialOrd for Rat {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Rat {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let (a, b) = self.crossed(*other);
        a.cmp(&b)
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The named note values, by how many of them make a whole note.
const NOTE_VALUES: [(i64, &str); 13] = [
    (1, "whole_note"),
    (2, "half_note"),
    (4, "quarter_note"),
    (8, "8th_note"),
    (16, "16th_note"),
    (32, "32nd_note"),
    (64, "64th_note"),
    (128, "128th_note"),
    (3, "half_triplet"),
    (6, "quarter_triplet"),
    (12, "8th_triplet"),
    (24, "16th_triplet"),
    (48, "32nd_triplet"),
];

/// Names a duration (in quarter notes) as a note value, e.g. `16th_note` or
/// `8th_triplet`: the vocabulary `fugue.score.v1` uses for `rhythm_grid`.
///
/// Any other duration is named as a fraction, `{num}/{den}_whole_note`.
pub fn note_value_name(quarters: Rat) -> String {
    // Four quarters to a whole note, in i128 so any duration has a name.
    let (num, den) = (i128::from(quarters.num), i128::from(quarters.den) * 4);
    let shared = gcd(num.unsigned_abs(), den.unsigned_abs()) as i128;
    let (num, den) = (num / shared, den / shared);
    let named = NOTE_VALUES
        .iter()
        .find(|(per_whole, _)| num == 1 && den == i128::from(*per_whole));
    match named {
        Some((_, name)) => name.to_string(),
        None => format!("{num}/{den}_whole_note"),
    }
}

/// The duration in quarter notes of a name [`note_value_name`] gives, or
/// `None` for any other name and for a fraction too large to hold.
pub fn note_value_from_name(name: &str) -> Option<Rat> {
    if let Some((per_whole, _)) = NOTE_VALUES.iter().find(|(_, named)| *named == name) {
        return Some(Rat::new(4, *per_whole));
    }
    let (num, den) = name.strip_suffix("_whole_note")?.split_once('/')?;
    let num = num.parse::<i64>().ok().filter(|&n| n > 0)?;
    let den = den.parse::<i64>().ok().filter(|&d| d > 0)?;
    let whole = Rat::new(num, den);
    Some(Rat::new(whole.num.checked_mul(4)?, whole.den))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduces_and_compares_exactly() {
        assert_eq!(Rat::new(4, 8), Rat::new(1, 2));
        assert!(Rat::new(1, 3) < Rat::new(1, 2));
        assert_eq!(Rat::new(1, 4) + Rat::new(1, 4), Rat::new(1, 2));
        assert_eq!(Rat::new(1, 2) - Rat::new(1, 4), Rat::new(1, 4));
    }

    #[test]
    fn gcd_finds_the_coarsest_common_grid() {
        // A dotted eighth (3/4 quarter) and a sixteenth (1/4) share a 16th grid.
        assert_eq!(Rat::new(3, 4).gcd(Rat::new(1, 4)), Rat::new(1, 4));
        assert_eq!(Rat::new(4, 1).gcd(Rat::new(1, 2)), Rat::new(1, 2));
    }

    #[test]
    fn gcd_takes_zero_negative_and_huge_values() {
        let quarter = Rat::new(1, 4);
        assert_eq!(Rat::new(0, 1).gcd(quarter), quarter);
        assert_eq!(quarter.gcd(Rat::new(0, 1)), quarter);
        assert_eq!(Rat::new(0, 1).gcd(Rat::new(0, 1)), Rat::new(0, 1));
        assert_eq!(Rat::new(-3, 4).gcd(Rat::new(1, 2)), quarter);
        // Their products do not fit an i64, but their grid does.
        let huge = Rat::new(3 << 60, 5);
        assert_eq!(huge.gcd(Rat::new(1, 1 << 40)), Rat::new(1, 5 << 40));
    }

    #[test]
    fn arithmetic_takes_values_whose_products_pass_an_i64() {
        let (big, small) = (Rat::new(i64::MAX, 3), Rat::new(1, i64::MAX));
        assert!(small < big);
        assert!(Rat::new(i64::MAX, i64::MAX - 1) < Rat::new(i64::MAX - 1, i64::MAX - 2));
        assert_eq!(big - big, Rat::new(0, 1));
        assert_eq!(small + small, Rat::new(2, i64::MAX));
        assert_eq!(big.div_exact(Rat::new(1, 3)), Some(i64::MAX));
        assert_eq!(big.div_exact(small), None, "more steps than an i64 counts");
        assert_eq!(
            note_value_name(small),
            format!("1/{}_whole_note", i128::from(i64::MAX) * 4)
        );
    }

    #[test]
    #[should_panic(expected = "a fraction that fits two i64s")]
    fn a_sum_no_i64_holds_is_refused_rather_than_wrapped() {
        let _ = Rat::new(i64::MAX, 1) + Rat::new(1, 1);
    }

    #[test]
    fn div_exact_yields_grid_steps_only_when_exact() {
        assert_eq!(Rat::new(3, 2).div_exact(Rat::new(1, 2)), Some(3));
        assert_eq!(Rat::new(1, 3).div_exact(Rat::new(1, 2)), None);
        assert_eq!(Rat::new(-1, 2).div_exact(Rat::new(1, 2)), None);
        assert_eq!(Rat::new(1, 2).div_exact(Rat::new(0, 1)), None);
        assert_eq!(Rat::new(0, 1).div_exact(Rat::new(1, 2)), Some(0));
    }

    #[test]
    fn note_value_names_round_trip() {
        let named = NOTE_VALUES.map(|(per_whole, _)| Rat::new(4, per_whole));
        let dotted_eighth = Rat::new(3, 4);
        for quarters in named.into_iter().chain([dotted_eighth]) {
            let name = note_value_name(quarters);
            assert_eq!(
                note_value_from_name(&name),
                Some(quarters),
                "round trip failed for {}",
                name
            );
        }
        assert_eq!(note_value_from_name("not_a_value"), None);
        assert_eq!(note_value_from_name("0/4_whole_note"), None);
        assert_eq!(note_value_from_name("-1/4_whole_note"), None);
        assert_eq!(note_value_from_name("1/0_whole_note"), None);
        // Four quarters to each whole note would not fit.
        let huge = format!("{}/1_whole_note", i64::MAX);
        assert_eq!(note_value_from_name(&huge), None);
    }

    #[test]
    fn names_binary_and_triplet_note_values() {
        assert_eq!(note_value_name(Rat::new(4, 1)), "whole_note");
        assert_eq!(note_value_name(Rat::new(1, 1)), "quarter_note");
        assert_eq!(note_value_name(Rat::new(1, 4)), "16th_note");
        assert_eq!(note_value_name(Rat::new(1, 8)), "32nd_note");
        assert_eq!(note_value_name(Rat::new(1, 3)), "8th_triplet");
        assert_eq!(note_value_name(Rat::new(2, 3)), "quarter_triplet");
        assert_eq!(note_value_name(Rat::new(3, 4)), "3/16_whole_note");
    }
}
