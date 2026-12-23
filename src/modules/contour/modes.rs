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
    /// Each choice under the name the control gives it, in the order it
    /// lists them.
    pub(super) const CHOICES: [(&'static str, Self); 3] = [
        ("ad", Self::Ad),
        ("looping", Self::Looping),
        ("ar", Self::Ar),
    ];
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
    /// Each choice under the name the control gives it, in the order it
    /// lists them.
    pub(super) const CHOICES: [(&'static str, Self); 2] =
        [("control", Self::Control), ("audio", Self::Audio)];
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
    /// Each choice under the name the control gives it, in the order it
    /// lists them.
    pub(super) const CHOICES: [(&'static str, Self); 4] = [
        ("envelope", Self::Envelope),
        ("amplitude", Self::Amplitude),
        ("phase", Self::Phase),
        ("ratio", Self::Ratio),
    ];
}
