//! A zone's velocity range: which strikes, soft to hard, play its
//! recording. Zones on the same keys with different ranges are the
//! dynamics of one instrument, so a soft note plays a soft recording
//! rather than a loud one turned down.

use crate::module_config::{finite_f32, ConfigReader};

/// The velocities a zone covers, each bound from 0 to 1. A zone without
/// one covers every velocity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VelocityRange {
    pub low: f32,
    pub high: f32,
}

impl VelocityRange {
    /// Every velocity: a zone that names no range.
    pub const FULL: Self = Self {
        low: 0.0,
        high: 1.0,
    };

    /// How well this range fits `velocity` (held to 0..1), smaller first:
    /// how far it lies outside, then whether it sits on the range's top
    /// edge. A velocity on a boundary two ranges share goes to the higher,
    /// whose low edge it sits on, and one between two ranges equally far
    /// to the range above. Every velocity fits [`Self::FULL`] alike, so a
    /// zone with no range ranks as it did before ranges existed.
    pub(crate) fn fit(self, velocity: f32) -> (f32, bool) {
        let outside = (self.low - velocity).max(velocity - self.high).max(0.0);
        let at_or_above_top = velocity >= self.high && self.high < 1.0;
        (outside, at_or_above_top)
    }
}

/// Reads a zone's `velocity_range`, `[low, high]`, refusing a bound
/// outside 0 to 1 or a low above the high with the zone's path.
pub(super) fn parse_velocity_range(
    value: &serde_json::Value,
    index: usize,
    reader: &ConfigReader,
) -> Result<VelocityRange, String> {
    let range = value
        .as_array()
        .filter(|range| range.len() == 2)
        .ok_or_else(|| format!("zones[{index}]: 'velocity_range' must be [low, high]"))?;
    let bound = |at: usize| {
        let path = format!("zones[{index}].velocity_range[{at}]");
        let number = finite_f32(&range[at]).map_err(|r| reader.refuse(&path, r).to_string())?;
        if (0.0..=1.0).contains(&number) {
            Ok(number)
        } else {
            Err(format!(
                "zones[{index}]: 'velocity_range' bounds must be from 0 to 1, got {number}"
            ))
        }
    };
    let (low, high) = (bound(0)?, bound(1)?);
    if low > high {
        return Err(format!(
            "zones[{index}]: 'velocity_range' low ({low}) exceeds high ({high})"
        ));
    }
    Ok(VelocityRange { low, high })
}
