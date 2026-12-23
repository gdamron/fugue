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

use crate::invention::score::{Score, SCORE_SCHEMA_V1};
use crate::modules::{Step, MAX_GRACE_NOTES};
use crate::music::{note_value_name, Rat};

use dynamics::{build_dynamic_curve, velocity_at};
use lanes::{assign_lanes, emit_lane, merge_ties};
use metadata::extract_metadata;
use part::convert_part;
use pedal::build_pedal_lane;
use tempo::build_tempo_map;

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
    let mut parts = Vec::new();
    for part in root.children().filter(|n| n.has_tag_name("part")) {
        let id = part.attribute("id").unwrap_or("?").to_string();
        parts.push(convert_part(part, id, &mut report)?);
    }
    let first = parts.first().ok_or("MusicXML document has no parts")?;
    if first.capacities.is_empty() {
        return Err("MusicXML document has no measures".to_string());
    }
    for other in &parts[1..] {
        if other.capacities != first.capacities {
            return Err(format!(
                "parts '{}' and '{}' disagree on measure lengths",
                first.id, other.id
            ));
        }
    }
    report.measures = first.capacities.len();

    // The grid is the GCD of every onset, duration, and measure length, so
    // every event lands on an integer step index.
    let mut grid: Option<Rat> = None;
    let mut fold = |value: Rat| {
        if !value.is_zero() {
            grid = Some(match grid {
                Some(current) => current.gcd(value),
                None => value,
            });
        }
    };
    for capacity in &first.capacities {
        fold(*capacity);
    }
    for part in &parts {
        for events in part.voices.values() {
            for event in events {
                fold(event.onset);
                fold(event.duration);
            }
        }
    }
    // Fold tempo-mark onsets in too, so every mark lands on an integer step
    // (metric modulations sit on bar/beat boundaries, so in practice this
    // never refines the grid; it only guarantees exactness).
    for (onset, _) in &first.tempo_events {
        fold(*onset);
    }
    let grid = grid.ok_or("MusicXML document has no notes")?;
    let total: Rat = first
        .capacities
        .iter()
        .fold(Rat::new(0, 1), |sum, c| sum + *c);
    let steps_per_cell = total
        .div_exact(grid)
        .ok_or("internal: grid does not divide the piece length")?;
    report.steps_per_cell = steps_per_cell as usize;
    report.rhythm_grid = note_value_name(grid);

    // Merge ties, split voices into lanes, and emit step cells.
    let mut cells: Vec<Vec<Step>> = Vec::new();
    let multi_part = parts.len() > 1;
    for part in &parts {
        // The part's dynamic curve; each merged note samples it at its onset
        // (a tie chain keeps the level struck at its first note).
        let dynamics = build_dynamic_curve(&part.dynamic_events, &mut report);
        for (key, events) in &part.voices {
            let mut merged = merge_ties(events.clone(), &mut report);
            for event in &mut merged {
                event.velocity = velocity_at(&dynamics, event.onset);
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
            let lanes = assign_lanes(merged);
            let label = if multi_part {
                format!("part {} voice {}", part.id, key.1)
            } else {
                format!("voice {}", key.1)
            };
            report.lanes.push((label.clone(), lanes.len()));
            for lane in lanes {
                cells.push(emit_lane(&lane, grid, steps_per_cell as usize, &label)?);
            }
        }
    }

    // Compile each part's pedal events into a gate lane on the same grid.
    let mut pedal: Vec<Vec<Step>> = Vec::new();
    for part in &parts {
        if part.pedal_events.is_empty() {
            continue;
        }
        pedal.push(build_pedal_lane(
            &part.pedal_events,
            grid,
            steps_per_cell as usize,
            &part.id,
            &mut report,
        )?);
    }
    report.pedal_lanes = pedal.len();

    // Compile positioned tempo marks (first part is authoritative, matching
    // measure lengths) into an ordered tempo map on the step grid.
    let (tempo, tempo_map) = build_tempo_map(&first.tempo_events, grid)?;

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

fn child_text<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    node.children()
        .find(|n| n.has_tag_name(name))
        .and_then(|n| n.text())
        .map(str::trim)
}

#[cfg(test)]
mod tests;
