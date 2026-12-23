//! The `fugue.score.v1` score data asset.
//!
//! A score is a declarative, general-purpose container for the musical content
//! of a piece — a bank of `cells`, each a sequence of steps in the same
//! `{ note, gate_length, held, velocity, grace }` shape consumed by [`step_sequencer`] and
//! [`cell_sequencer`], plus light metadata (title, composer, key, tempo, an
//! optional tempo map for score-scheduled tempo changes, time signature,
//! root note, rhythm grid).
//!
//! A through-composed piece that is a single sequence is just a bank of one
//! cell (`cells: [[ ...steps... ]]`); a flat-sequence consumer can pull it via
//! the `$asset` path `/cells/0`. There is deliberately no separate flat `steps`
//! field — one canonical content shape keeps producers, validation, and the
//! import-accuracy harness simple.
//!
//! Scores are produced by score importers (e.g. an agent transcribing a PDF, or
//! a MusicXML/MIDI converter) and consumed via the invention `$asset`
//! mechanism, so the same asset file can be spliced directly into a sequencer's
//! `config`. The asset is intentionally kept general-purpose: piece-specific
//! data lives in the score file, not baked into any module.
//!
//! # Dynamics
//!
//! Notated dynamics are recorded per step as an optional `velocity` in
//! `0.0..=1.0` on note steps (the same field the sequencers read; scores
//! without dynamics stay valid). The canonical mark → velocity mapping is the
//! conventional MIDI velocity for each mark, normalized by 127:
//!
//! | mark | MIDI velocity | velocity |
//! |------|---------------|----------|
//! | pppp | 10            | 0.079    |
//! | ppp  | 16            | 0.126    |
//! | pp   | 33            | 0.260    |
//! | p    | 49            | 0.386    |
//! | mp   | 64            | 0.504    |
//! | mf   | 80            | 0.630    |
//! | f    | 96            | 0.756    |
//! | ff   | 112           | 0.882    |
//! | fff  | 126           | 0.992    |
//! | ffff | 127           | 1.000    |
//!
//! A mark holds until the next dynamic event. Hairpins (cresc./dim. wedges)
//! interpolate linearly across their span from the level at the wedge start
//! to the next explicit mark after the wedge; a hairpin with no following
//! mark (or one that contradicts its direction) moves one mark level. Only
//! note onsets carry `velocity` — held continuations and rests never do; how
//! a voice realizes the value (level, brightness) is an interpretation
//! concern, not the score's.
//!
//! # Pedal
//!
//! Notated sustain-pedal spans (`Ped.`/`*` marks, MusicXML `<pedal>`) are
//! recorded in the optional `pedal` field: one gate lane per part that has
//! pedal events, in the same step shape as `cells` (a v1-compatible
//! extension — scores without pedal stay valid and unchanged). Pedal-down is
//! a `{ "note": 0 }` onset followed by `{ "held": true }` continuations for
//! the span; pedal-up returns to rests; a retake (`change`) is a fresh onset,
//! whose release gap before the new onset is the pedal lift. The lane is
//! consumed like any other: splice it into a sequencer via `$asset` path
//! `/pedal/N` and patch the sequencer's `gate` output into a voice's
//! `pedal` input (the `sustain` module's pedal port). Text instructions
//! ("with pedal", "con pedale") name no
//! spans and are not encoded — realizing them is interpretation, which lives
//! in the invention.
//!
//! # Field names
//!
//! The format follows the module interface conventions: a step's level is
//! `velocity` (the sequencers' output name), its own gate length is
//! `gate_length` (the sequencers' default it overrides), the reference pitch
//! is `root_note` (the sequencers' config key), and a tempo glide is
//! `ramp_steps` (the `control_scheduler` entry key). The document, its steps
//! and its tempo-map points are closed: an unknown key is refused, so a score
//! written with an old name fails to load instead of losing data.
//!
//! # Grace notes
//!
//! Notated grace notes (acciaccaturas/appoggiaturas — the small slashed or
//! small-head notes) are recorded per step as an optional `grace` array on the
//! note step they decorate: integer offsets from the root note, in played
//! order, the last resolving into the step's principal note (a v1-compatible
//! extension — scores without graces stay valid and unchanged). Graces are off
//! the grid by definition: they never occupy a step of their own and never
//! consume grid time. At most four offsets per step; the object form
//! (`{"kind": ...}`) is reserved for future ornament types (trills, mordents,
//! turns). How a chain is realized — duration, whether it steals time from the
//! previous step or the decorated one, velocity scaling — is a performance
//! decision that lives in the sequencer's controls, not the score's.
//!
//! [`validate_score`] is the authoritative checker (mirroring the agent
//! module's `fugue.step_pattern.v1` validation in
//! `crate::agents`); the typed [`Score`] is a convenience model for producers
//! that want to build a score and serialize it.
//!
//! [`step_sequencer`]: crate::modules::StepSequencer
//! [`cell_sequencer`]: crate::modules::cell_sequencer

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::invention::format::TimeSignature;
use crate::modules::Step;

/// Current score schema identifier. A score document may carry this as its
/// `schema` field to opt into load-time validation; when absent, the document
/// is still treated as a v1 score.
pub const SCORE_SCHEMA_V1: &str = "fugue.score.v1";

/// A `fugue.score.v1` document: a piece's musical content plus light metadata.
///
/// Content is a bank of `cells`, each a sequence of steps in the shape the
/// sequencers share (see [`Step`]); a single-sequence piece is a bank of one cell.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Score {
    /// Schema id; when present, must equal [`SCORE_SCHEMA_V1`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,

    /// Piece title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,

    /// Composer or author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composer: Option<String>,

    /// Key signature, free-form (e.g. "C minor").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,

    /// Tempo in BPM; must be positive when present.
    ///
    /// The initial tempo of the piece. When a [`tempo_map`](Self::tempo_map) is
    /// present it should equal the map's first entry; consumers that ignore the
    /// map fall back to this single value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo: Option<f32>,

    /// Ordered tempo map: the notated tempo at each step where it changes.
    ///
    /// Entries are ordered by ascending `at_step`; the first entry is the
    /// piece's initial tempo (and should match [`tempo`](Self::tempo)). A score
    /// with a constant tempo omits the map entirely (existing `v1` scores stay
    /// valid). Tempos are the *notated* quarter-note BPM — how an invention
    /// realizes them (clock rate, subdivision) is an interpretation concern.
    #[serde(
        default,
        deserialize_with = "or_empty",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub tempo_map: Vec<TempoPoint>,

    /// Time signature (beats per measure + beat unit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_signature: Option<TimeSignature>,

    /// Root MIDI note (0..=127) that step offsets are relative to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_note: Option<i64>,

    /// Rhythmic grid the steps sit on (e.g. "16th_note"); a hint for consumers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rhythm_grid: Option<String>,

    /// Bank of cells, each a sequence of steps.
    pub cells: Vec<Vec<Step>>,

    /// Notated sustain-pedal gate lanes, one per part with pedal events, in
    /// the same step shape as `cells` (see the module docs). Empty when the
    /// score notates no pedal spans.
    #[serde(
        default,
        deserialize_with = "or_empty",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub pedal: Vec<Vec<Step>>,
}

/// A list that may be `null`, read as an empty one.
fn or_empty<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// One entry in a score's [`tempo_map`](Score::tempo_map): the notated tempo
/// that takes effect at a given step and holds until the next entry.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TempoPoint {
    /// Step index at which this tempo takes effect (0 = the first step).
    pub at_step: u64,
    /// Notated tempo in quarter-note BPM; must be finite and positive.
    pub bpm: f32,
    /// Optional gradual change (ritardando / accelerando): the number of steps
    /// over which the tempo glides from the previous entry's value to this
    /// `bpm`, reaching it at `at_step + ramp_steps`. Absent = an instantaneous
    /// change at `at_step`. Must be at least 1 when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ramp_steps: Option<u64>,
}

impl Score {
    /// Parses and validates a score from a JSON string.
    pub fn from_json(json: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(json).map_err(|err| err.to_string())?;
        validate_score(&value)?;
        serde_json::from_value(value).map_err(|err| err.to_string())
    }

    /// Serializes the score to a pretty JSON string.
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|err| err.to_string())
    }
}

pub mod compare;
#[cfg(feature = "score-import")]
pub mod import;
mod validate;

pub use compare::{compare_scores, CompareReport};
pub use validate::validate_score;

#[cfg(test)]
mod tests;
