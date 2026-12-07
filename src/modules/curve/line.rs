//! The line a `curve` follows: points joined by straight segments, read
//! from the config and evaluated for one input at a time.

use serde_json::Value;

use crate::module_config::{finite_f32, ConfigError, ConfigKey, ConfigReader, NumberRefusal};

pub(super) const POINTS_KEY: ConfigKey = ConfigKey::json("points");

/// The fewest points that make a line.
pub(super) const MIN_POINTS: usize = 2;
/// The most points a curve holds, so a config cannot ask for a table of any
/// size.
pub(super) const MAX_POINTS: usize = 32;

/// The input unchanged: used when a config sets no `points`.
const DEFAULT_POINTS: [(f32, f32); 2] = [(0.0, 0.0), (1.0, 1.0)];

/// Points joined by straight segments, held flat past the first and last.
///
/// Built once on a control thread; reading it touches only what it holds,
/// so it never allocates.
pub(super) struct Line {
    xs: Box<[f32]>,
    ys: Box<[f32]>,
    /// The rise over each segment's run, so a read costs one multiply.
    slopes: Box<[f32]>,
    /// The segment the last read fell in. A signal moves a little between
    /// samples, so the next read starts here.
    segment: usize,
}

impl Line {
    /// The line through `points` (2 to 32, `x` strictly rising, all finite).
    fn new(points: &[(f32, f32)]) -> Result<Self, (usize, NumberRefusal)> {
        let mut slopes = Vec::with_capacity(points.len() - 1);
        for (index, pair) in points.windows(2).enumerate() {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            let slope = (f64::from(y1) - f64::from(y0)) / (f64::from(x1) - f64::from(x0));
            // A run that overflows would make `x - x0` overflow on a read.
            if !((x1 - x0).is_finite() && (slope as f32).is_finite()) {
                let expected = "two points whose run and slope are finite numbers".to_string();
                let got = format!("({x0}, {y0}) then ({x1}, {y1})");
                return Err((index + 1, NumberRefusal { expected, got }));
            }
            slopes.push(slope as f32);
        }
        Ok(Self {
            xs: points.iter().map(|point| point.0).collect(),
            ys: points.iter().map(|point| point.1).collect(),
            slopes: slopes.into_boxed_slice(),
            segment: 0,
        })
    }

    /// The output for `x`: the first point's value for one that is not a
    /// number or is at or below the first point, the last point's value at
    /// or past the last point, and the straight line between.
    #[inline]
    pub(super) fn at(&mut self, x: f32) -> f32 {
        let last = self.xs.len() - 1;
        if !(x > self.xs[0] && x.is_finite()) {
            return self.ys[0];
        }
        if x >= self.xs[last] {
            return self.ys[last];
        }
        // `x` lies inside the line, so both walks stop before the ends.
        let mut i = self.segment;
        while x < self.xs[i] {
            i -= 1;
        }
        while x >= self.xs[i + 1] {
            i += 1;
        }
        self.segment = i;
        let y = self.ys[i] + self.slopes[i] * (x - self.xs[i]);
        // Rounding at the edge of the float range must not reach a sink.
        y.clamp(f32::MIN, f32::MAX)
    }
}

/// The line the config's `points` describe, or the input unchanged when it
/// sets none.
pub(super) fn read_line(reader: &ConfigReader) -> Result<Line, ConfigError> {
    let Some(value) = reader.get(POINTS_KEY.key) else {
        return Ok(Line::new(&DEFAULT_POINTS).expect("the default line is steady"));
    };
    let points = read_points(reader, value)?;
    Line::new(&points)
        .map_err(|(index, refusal)| reader.refuse(&format!("{}[{index}]", POINTS_KEY.key), refusal))
}

/// The pairs in `value`, each finite, with `x` strictly rising.
fn read_points(reader: &ConfigReader, value: &Value) -> Result<Vec<(f32, f32)>, ConfigError> {
    let key = POINTS_KEY.key;
    let pairs = value.as_array().map_or(0, Vec::len);
    if !value.is_array() || !(MIN_POINTS..=MAX_POINTS).contains(&pairs) {
        let got = match value.as_array() {
            Some(pairs) => format!("a list of {}", pairs.len()),
            None => value.to_string(),
        };
        let expected =
            format!("{MIN_POINTS} to {MAX_POINTS} pairs of numbers, as [[0, 0], [1, 1]]");
        return Err(reader.refuse(key, NumberRefusal { expected, got }));
    }
    let mut points: Vec<(f32, f32)> = Vec::with_capacity(pairs);
    for (index, pair) in value.as_array().into_iter().flatten().enumerate() {
        let (x, y) = match pair.as_array().map(Vec::as_slice) {
            Some([x, y]) => (x, y),
            _ => {
                let expected = "a pair of numbers, as [x, y]".to_string();
                let got = pair.to_string();
                return Err(
                    reader.refuse(&format!("{key}[{index}]"), NumberRefusal { expected, got })
                );
            }
        };
        let number = |value: &Value, part: usize| {
            finite_f32(value)
                .map_err(|refusal| reader.refuse(&format!("{key}[{index}][{part}]"), refusal))
        };
        let (x, y) = (number(x, 0)?, number(y, 1)?);
        if let Some(&(before, _)) = points.last() {
            if x <= before {
                let expected = format!("a number above {before}, the one before it");
                let got = NumberRefusal {
                    expected,
                    got: x.to_string(),
                };
                return Err(reader.refuse(&format!("{key}[{index}][0]"), got));
            }
        }
        points.push((x, y));
    }
    Ok(points)
}
