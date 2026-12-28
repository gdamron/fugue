//! A control range missing a bound, named by the development that holds it.
//!
//! A derived `Deserialize` reports a range missing a bound as serde's bare
//! "missing field `min`", which names neither the development nor the
//! control. Reading a control keeps its fields as the derive reads them, so
//! a field written twice, an unknown field and a `null` are handled as ever,
//! but a range with a missing or `null` bound parses, holding NaN there. Where a development's definition is resolved, which knows the
//! development's name, [`refuse_partial_ranges`] fails the load with it; so
//! does a build of a document whose own controls hold one.

use serde::{Deserialize, Deserializer};

use super::{ControlRange, DevelopmentControl, Invention};

/// A range as written, with either bound possibly absent. It is named for
/// the type it becomes, since an error says what struct it expected.
mod written {
    use serde::Deserialize;

    #[derive(Deserialize)]
    pub(super) struct ControlRange {
        pub(super) min: Option<f64>,
        pub(super) max: Option<f64>,
    }
}

impl<'de> Deserialize<'de> for DevelopmentControl {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Written {
            name: String,
            module: String,
            control: String,
            range: Option<written::ControlRange>,
            // Defaulted, so the array form of an entry written before
            // these existed still parses.
            #[serde(default)]
            target_range: Option<written::ControlRange>,
            #[serde(default)]
            description: Option<String>,
            #[serde(default)]
            unit: Option<String>,
            #[serde(default)]
            scale: Option<String>,
        }
        let Written {
            name,
            module,
            control,
            range,
            target_range,
            description,
            unit,
            scale,
        } = Written::deserialize(deserializer)?;
        Ok(Self {
            name,
            module,
            control,
            range: range.map(ControlRange::from),
            target_range: target_range.map(ControlRange::from),
            description,
            unit,
            scale,
        })
    }
}

impl From<written::ControlRange> for ControlRange {
    fn from(written: written::ControlRange) -> Self {
        Self {
            min: written.min.unwrap_or(f64::NAN),
            max: written.max.unwrap_or(f64::NAN),
        }
    }
}

/// Reads a shown control's `range`, a bound it lacks as NaN, for the build
/// to refuse naming the control.
pub(in crate::invention) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ControlRange>, D::Error> {
    let written = Option::<written::ControlRange>::deserialize(deserializer)?;
    Ok(written.map(ControlRange::from))
}

/// Reads a `target_range` its entry must have, as [`deserialize`] does.
pub(in crate::invention) fn deserialize_required<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<ControlRange, D::Error> {
    Ok(deserialize(deserializer)?.unwrap_or_else(unwritten))
}

/// A range written with neither bound.
pub(in crate::invention) fn unwritten() -> ControlRange {
    ControlRange {
        min: f64::NAN,
        max: f64::NAN,
    }
}

impl ControlRange {
    /// The bounds it was written without, if any.
    pub(in crate::invention) fn missing(self) -> Option<&'static str> {
        match (self.min.is_nan(), self.max.is_nan()) {
            (false, false) => None,
            (true, true) => Some("`min` and `max`"),
            (true, false) => Some("`min`"),
            (false, true) => Some("`max`"),
        }
    }
}

/// Fails the load of `definition`, the controls of a development or of a
/// document built as it is, when a control declares a range without both its
/// bounds. `whose` begins the message: the development (`Development 'voice':
/// `) or the document's file, or nothing when there is neither to name.
pub(crate) fn refuse_partial_ranges(
    whose: &str,
    definition: &Invention,
) -> Result<(), Box<dyn std::error::Error>> {
    for control in &definition.controls {
        let ranges = [
            ("range", control.range),
            ("target_range", control.target_range),
        ];
        for (field, range) in ranges {
            if let Some(missing) = range.and_then(ControlRange::missing) {
                return Err(format!(
                    "{whose}control '{}': {field} is missing {missing}: \
                     a range needs both `min` and `max`",
                    control.name
                )
                .into());
            }
        }
    }
    for entry in &definition.shown_controls {
        if let Some(missing) = entry.range.and_then(ControlRange::missing) {
            return Err(format!(
                "{whose}{}: range is missing {missing}: a range needs both `min` and `max`",
                entry.named()
            )
            .into());
        }
        for setting in entry.moves.iter().flatten() {
            if let Some(missing) = setting.target_range.missing() {
                return Err(format!(
                    "{whose}{} moving '{}.{}': target_range is missing {missing}: \
                     a range needs both `min` and `max`",
                    entry.named(),
                    setting.module,
                    setting.control
                )
                .into());
            }
        }
    }
    Ok(())
}
