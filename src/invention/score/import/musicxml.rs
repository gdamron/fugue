//! MusicXML → `fugue.score.v1` conversion.
//!
//! This is the deterministic reference path for score ingest: it reads a
//! `score-partwise` MusicXML document and produces the same asset shape the
//! agent PDF-import skill emits, so its output can serve as ground truth for
//! the import-accuracy harness.
//!
//! Mapping model:
//! - Time is tracked as exact rationals in quarter notes; the rhythm grid is
//!   the GCD of every onset, duration, and measure length, so quantization is
//!   lossless by construction (inputs that don't share a grid keep an exact,
//!   finer one).
//! - Each MusicXML voice becomes one or more cells ("lanes"): chords and
//!   overlapping sustains within a voice are split across lanes by a greedy
//!   interval coloring (higher pitches claim lower lanes first).
//! - Ties merge into a single note event and render as `{ "held": true }`
//!   continuation steps; rests are `{ "note": null }` steps.
//! - Note offsets are relative to a fixed `root_note` of middle C (60).
//! - Grace notes (`<grace>`) attach to the following pitched note in the
//!   same voice as the step's `grace` offset chain, in played order; they
//!   occupy no grid time. Cue notes are skipped.
//! - Dynamic marks and hairpin wedges become per-step `velocity` on note
//!   onsets, using the canonical mark → velocity table documented on
//!   [`crate::invention::score`]. Dynamics are tracked per part (a piano
//!   `p` governs both staves) and hairpins interpolate linearly across
//!   their span toward the next explicit mark.

mod dynamics;
mod lanes;
mod metadata;
mod part;
mod pedal;
mod tempo;
mod times;

use crate::invention::score::{Score, SCORE_SCHEMA_V1};
use crate::invention::TimeSignature;
use crate::modules::MAX_GRACE_NOTES;
use crate::music::{note_value_name, Rat};

use dynamics::{build_dynamic_curve, velocity_at, DynamicSegment};
use lanes::{assign_lanes, emit_lane, merge_ties, NoteEvent};
use metadata::extract_metadata;
use part::{read_part, PartEvents};
use pedal::{build_pedal_lane, PedalEvent};
use tempo::build_tempo_map;
use times::Times;

/// Base MIDI note all step offsets are relative to. Middle C keeps every
/// valid MIDI pitch (0..=127) within the sequencers' `i8` offset range.
pub const BASE_NOTE: i64 = 60;

/// Non-fatal observations gathered during conversion, for the CLI report.
#[derive(Debug, Default)]
pub struct ConvertReport {
    /// Measures converted (from the first part).
    pub measures: usize,
    /// Steps in every cell.
    pub steps_per_cell: usize,
    /// Human-readable rhythm grid name written to the score.
    pub rhythm_grid: String,
    /// Cells per `(part id, voice)` in output order, as `(label, lanes)`.
    pub lanes: Vec<(String, usize)>,
    /// Tie stop events merged into a preceding note.
    pub ties_merged: usize,
    /// Grace notes captured onto the step they decorate.
    pub grace_notes: usize,
    /// Cue notes and unattachable/overflow grace notes skipped.
    pub grace_notes_skipped: usize,
    /// Dynamic marks (pp…fff) captured as step velocities.
    pub dynamic_marks: usize,
    /// Hairpin wedges (cresc./dim.) captured as velocity ramps.
    pub hairpins: usize,
    /// Pedal events (`<pedal>` start/stop/change) captured into pedal lanes.
    pub pedal_events: usize,
    /// Pedal gate lanes emitted (one per part with pedal events).
    pub pedal_lanes: usize,
    /// Warnings to surface to the user.
    pub warnings: Vec<String>,
}

/// The most steps an imported score may hold, its cells and pedal lanes
/// together. One grid serves the whole piece, so ordinary music asks for
/// many: 40 bars of piano that mix triplets, quintuplets, septuplets and
/// 32nds over 8 lanes need over a million. A step takes a few tens of bytes
/// here, some hundreds of megabytes at the limit; written as JSON it takes
/// far more, which is for the caller to weigh. Without a limit a small file
/// could ask for more memory than any host has.
pub const MAX_SCORE_STEPS: usize = 16_000_000;

/// Converts a MusicXML string into a validated-shape [`Score`].
pub fn convert_musicxml(xml: &str) -> Result<(Score, ConvertReport), String> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(xml, options)
        .map_err(|err| format!("invalid MusicXML: {}", err))?;
    let root = doc.root_element();
    if root.has_tag_name("score-timewise") {
        return Err("score-timewise MusicXML is not supported; export partwise".to_string());
    }
    if !root.has_tag_name("score-partwise") {
        return Err(format!(
            "expected a <score-partwise> MusicXML document, found <{}>",
            root.tag_name().name()
        ));
    }

    let mut report = ConvertReport::default();
    let mut times = Times::new();
    let parts = root
        .children()
        .filter(|n| n.has_tag_name("part"))
        .map(|part| read_part(part, &mut times, &mut report))
        .collect::<Result<Vec<_>, _>>()?;
    let first = parts.first().ok_or("MusicXML document has no parts")?;
    if first.capacities.is_empty() {
        return Err("MusicXML document has no measures".to_string());
    }
    if let Some(other) = parts.iter().find(|p| p.capacities != first.capacities) {
        return Err(format!(
            "parts '{}' and '{}' disagree on measure lengths",
            first.id, other.id
        ));
    }

    if parts.iter().all(|part| part.voices.is_empty()) {
        return Err("MusicXML document has no pitched notes".to_string());
    }

    let mut voices = Vec::new();
    for part in &parts {
        let dynamics = build_dynamic_curve(&part.dynamic_events, &mut report);
        for ((_, voice), events) in &part.voices {
            let events = resolve_notes(events.clone(), &dynamics, &mut report);
            let label = if parts.len() > 1 {
                format!("part {} voice {}", part.id, voice)
            } else {
                format!("voice {}", voice)
            };
            voices.push((label, assign_lanes(events)));
        }
    }
    let pedaled: Vec<_> = (parts.iter())
        .filter(|part| !part.pedal_events.is_empty())
        .collect();

    let lanes: usize = voices.iter().map(|(_, lanes)| lanes.len()).sum();
    let grid = Grid::of(&parts, lanes + pedaled.len())?;
    report.measures = first.capacities.len();
    report.steps_per_cell = grid.steps;
    report.rhythm_grid = note_value_name(grid.step);

    let mut cells = Vec::with_capacity(lanes);
    for (label, lanes) in voices {
        for lane in &lanes {
            cells.push(emit_lane(lane, &grid, &label)?);
        }
        report.lanes.push((label, lanes.len()));
    }
    let mut pedal = Vec::with_capacity(pedaled.len());
    for part in pedaled {
        let lane = build_pedal_lane(&part.pedal_events, &grid, &part.id, &mut report)?;
        pedal.push(lane);
    }
    report.pedal_lanes = pedal.len();

    // The first part is authoritative for tempo, as for measure lengths.
    let (tempo, tempo_map) = build_tempo_map(&first.tempo_events, &grid)?;

    let metadata = extract_metadata(root);
    let score = Score {
        schema: Some(SCORE_SCHEMA_V1.to_string()),
        title: metadata.title,
        composer: metadata.composer,
        key: metadata.key,
        tempo,
        tempo_map,
        time_signature: metadata.time_signature,
        root_note: Some(BASE_NOTE),
        rhythm_grid: Some(report.rhythm_grid.clone()),
        cells,
        pedal,
    };
    Ok((score, report))
}

/// The step grid every part is written on.
struct Grid {
    /// A step's length in quarter notes.
    step: Rat,
    /// Steps in the whole piece.
    steps: usize,
}

impl Grid {
    /// The coarsest grid on which everything in `parts` (whose measures
    /// agree) falls on a step: the GCD of its times and lengths. Refused
    /// when `lanes` lanes on it would pass [`MAX_SCORE_STEPS`].
    fn of(parts: &[PartEvents], lanes: usize) -> Result<Self, String> {
        let first = &parts[0];
        let notes = parts.iter().flat_map(|part| part.voices.values().flatten());
        let pedal = parts.iter().flat_map(|part| &part.pedal_events);
        let step = (first.capacities.iter().copied())
            .chain(notes.flat_map(|note| [note.onset, note.duration]))
            .chain(first.tempo_events.iter().map(|(onset, _)| *onset))
            .chain(pedal.map(PedalEvent::onset))
            .filter(|time| !time.is_zero())
            .reduce(Rat::gcd)
            .ok_or("MusicXML document has no notes")?;
        let total = (first.capacities.iter()).fold(Rat::new(0, 1), |sum, c| sum + *c);
        let mut grid = Self { step, steps: 0 };
        grid.steps = grid.steps_in(total)?;
        if grid.steps > MAX_SCORE_STEPS / lanes.max(1) {
            return Err(format!(
                "the score's finest rhythm divides it into {} steps for each of its lanes \
                 ({lanes}), and a score may hold {MAX_SCORE_STEPS} in all; quantize it to a \
                 coarser grid",
                grid.steps
            ));
        }
        Ok(grid)
    }

    /// How many steps `time` spans.
    fn steps_in(&self, time: Rat) -> Result<usize, String> {
        let steps = time.div_exact(self.step);
        // More than a `usize` holds is more than any limit on it allows.
        let count = |steps| usize::try_from(steps).unwrap_or(usize::MAX);
        steps.map(count).ok_or_else(|| {
            let (num, den) = (time.num(), time.den());
            format!("internal: {num}/{den} quarter notes is off the rhythm grid")
        })
    }
}

/// A voice's notes with their ties merged, each at its dynamic level (a tie
/// chain keeps the one it was struck at) and with no more grace notes than a
/// step holds.
fn resolve_notes(
    events: Vec<NoteEvent>,
    dynamics: &[DynamicSegment],
    report: &mut ConvertReport,
) -> Vec<NoteEvent> {
    let mut merged = merge_ties(events, report);
    for event in &mut merged {
        event.velocity = velocity_at(dynamics, event.onset);
        if event.grace.len() > MAX_GRACE_NOTES {
            let excess = event.grace.len() - MAX_GRACE_NOTES;
            event.grace.truncate(MAX_GRACE_NOTES);
            report.grace_notes_skipped += excess;
            report.warnings.push(format!(
                "a chain of more than {} grace notes into pitch {} was truncated \
                 ({} skipped)",
                MAX_GRACE_NOTES, event.midi, excess
            ));
        }
        report.grace_notes += event.grace.len();
    }
    merged
}

/// The trimmed text of `node`'s first child element called `name`.
fn child_text<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    node.children()
        .find(|n| n.has_tag_name(name))
        .and_then(|n| n.text())
        .map(str::trim)
}

/// Reads a `<time>` element; `None` unless both numbers are positive
/// integers (an additive `3+2` is not read).
fn read_time_signature(time: roxmltree::Node) -> Option<TimeSignature> {
    let number = |name| {
        child_text(time, name)?
            .parse()
            .ok()
            .filter(|&n: &u32| n > 0)
    };
    Some(TimeSignature {
        beats_per_measure: number("beats")?,
        beat_unit: number("beat-type")?,
    })
}

#[cfg(test)]
mod tests;
