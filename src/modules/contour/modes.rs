//! The contour's choices.

/// How the ramp runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RampMode {
    /// Attack then decay, once per trigger.
    Ad,
    /// Cycles continuously.
    Looping,
    /// Attack while the gate is high, release when it falls.
    Ar,
}

impl RampMode {
    /// The choice at `position` in the control's list.
    pub(super) fn from_position(position: u32) -> Option<Self> {
        match position {
            0 => Some(Self::Ad),
            1 => Some(Self::Looping),
            2 => Some(Self::Ar),
            _ => None,
        }
    }
}

/// The speed the ramp is tuned for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Range {
    /// Envelopes and LFOs: asymmetric attack-decay curves.
    Control,
    /// Oscillators: band-limited, with symmetric curves.
    Audio,
}

impl Range {
    /// The choice at `position` in the control's list.
    pub(super) fn from_position(position: u32) -> Option<Self> {
        match position {
            0 => Some(Self::Control),
            1 => Some(Self::Audio),
            _ => None,
        }
    }
}

/// What the four outputs carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutputMode {
    /// The shaped ramp, the raw ramp, and end-of-attack and end-of-cycle
    /// gates.
    Envelope,
    /// One ramp panned across the outputs.
    Amplitude,
    /// Copies offset in phase (or, for envelopes, in slope).
    Phase,
    /// Copies at related frequencies.
    Ratio,
}

impl OutputMode {
    /// The choice at `position` in the control's list.
    pub(super) fn from_position(position: u32) -> Option<Self> {
        match position {
            0 => Some(Self::Envelope),
            1 => Some(Self::Amplitude),
            2 => Some(Self::Phase),
            3 => Some(Self::Ratio),
            _ => None,
        }
    }
}
