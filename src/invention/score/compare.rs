//! Note-level comparison of two `fugue.score.v1` documents.
//!
//! The accuracy metric for score ingest: a candidate transcription (e.g. an
//! agent's PDF import) is scored against a reference (e.g. the MusicXML
//! converter's ground truth). Both scores are flattened to absolute-pitch
//! note events on an exact time base, so the comparison is robust to
//! different cell/lane decompositions and different rhythm grids — only
//! *what sounds when* matters.
//!
//! Matching is exact on `(onset, pitch)`; among matched notes, durations are
//! compared separately. Unmatched notes are additionally classified into two
//! diagnostic buckets (octave errors, near-miss timing) to make transcription
//! failure modes legible in reports.
//!
//! Grace chains are step-attached annotations, so they compare like durations:
//! on each matched principal pair the two chains must agree (same absolute
//! pitches, same order). Graces never enter precision/recall/F1 — a wrong
//! ornament is not a wrong note, and historical F1 numbers stay comparable —
//! but any grace mismatch (or differing grace totals) breaks `exact`, so a
//! `--require-exact` gate demands grace fidelity.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::invention::score::Score;
use crate::modules::MAX_GRACE_NOTES;
use crate::music::{note_value_from_name, Rat};

/// Default base note when a score omits `root_note` (middle C, matching
/// the sequencers' convention).
const DEFAULT_BASE_NOTE: i64 = 60;

/// Result of comparing a candidate score against a reference.
#[derive(Debug, Clone, Serialize)]
pub struct CompareReport {
    /// Notes present in both scores at the same onset and pitch.
    pub matched: usize,
    /// Candidate notes with no reference counterpart (false positives).
    pub candidate_only: usize,
    /// Reference notes the candidate missed (false negatives).
    pub reference_only: usize,
    /// matched / candidate notes (1.0 when the candidate is empty).
    pub precision: f64,
    /// matched / reference notes (1.0 when the reference is empty).
    pub recall: f64,
    /// Harmonic mean of precision and recall.
    pub f1: f64,
    /// Matched notes whose durations are also exactly equal.
    pub duration_matches: usize,
    /// duration_matches / matched (1.0 when nothing matched).
    pub duration_accuracy: f64,
    /// Grace notes attached to candidate steps (total pitches).
    pub candidate_grace_notes: usize,
    /// Grace notes attached to reference steps (total pitches).
    pub reference_grace_notes: usize,
    /// Matched principal pairs whose grace chains agree exactly (same
    /// absolute pitches in the same order), counted over pairs where either
    /// side carries graces.
    pub grace_matches: usize,
    /// Matched principal pairs whose grace chains differ (including one side
    /// missing its chain entirely).
    pub grace_mismatches: usize,
    /// grace_matches / grace-bearing matched pairs (1.0 when none).
    pub grace_accuracy: f64,
    /// Unmatched pairs at the same onset whose pitches differ by octaves.
    pub octave_errors: usize,
    /// Unmatched pairs with the same pitch within one grid step.
    pub timing_near_misses: usize,
    /// Total sounding length of each score, in quarter notes, as a string
    /// fraction (e.g. "151" or "603/4").
    pub candidate_duration_quarters: String,
    pub reference_duration_quarters: String,
    /// Whether the two scores span the same total duration.
    pub total_duration_match: bool,
    /// Measure counts, when a score's time signature divides its length
    /// evenly (meter changes make this undefined from the asset alone).
    pub candidate_measures: Option<u64>,
    pub reference_measures: Option<u64>,
    /// Perfect transcription: F1 = 1, all durations equal, same total
    /// length, and every grace note the same: no matched pair's chains
    /// differ, and both scores hold as many.
    pub exact: bool,
}

/// A note event on the exact time base: onset and duration in quarter notes.
#[derive(Debug, Clone, Copy)]
struct NoteEvent {
    onset: Rat,
    duration: Rat,
    pitch: i64,
    grace: GracePitches,
}

/// A step's grace chain as absolute MIDI pitches (each side's
/// `root_note` already applied), so chains compare across scores with
/// different hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
struct GracePitches {
    len: u8,
    pitches: [i64; MAX_GRACE_NOTES],
}

impl GracePitches {
    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn count(&self) -> usize {
        self.len as usize
    }
}

/// The `(duration, grace chain)` of every note at each onset and pitch, in
/// order (chords across cells can double a pitch), so what is paired never
/// depends on which lane holds a note.
type NotesByPosition = BTreeMap<(Rat, i64), Vec<(Rat, GracePitches)>>;

fn by_position(events: &[NoteEvent]) -> NotesByPosition {
    let mut positions = NotesByPosition::new();
    for event in events {
        let notes = positions.entry((event.onset, event.pitch)).or_default();
        notes.push((event.duration, event.grace));
    }
    for notes in positions.values_mut() {
        notes.sort();
    }
    positions
}

/// Tallies of the notes matched so far.
#[derive(Default)]
struct Pairs {
    matched: usize,
    duration_matches: usize,
    grace_matches: usize,
    grace_mismatches: usize,
}

impl Pairs {
    /// Pairs off the notes at one onset and pitch, leaving what has no
    /// counterpart: first those that agree in full, then in duration, then
    /// in grace chain, then any.
    fn take(
        &mut self,
        candidates: &mut Vec<(Rat, GracePitches)>,
        references: &mut Vec<(Rat, GracePitches)>,
    ) {
        type Agrees = fn(&(Rat, GracePitches), &(Rat, GracePitches)) -> bool;
        let closest_first: [Agrees; 4] = [
            |a, b| a == b,
            |a, b| a.0 == b.0,
            |a, b| a.1 == b.1,
            |_, _| true,
        ];
        for agrees in closest_first {
            candidates.retain(|note| {
                let Some(index) = references.iter().position(|other| agrees(note, other)) else {
                    return true;
                };
                self.count(*note, references.remove(index));
                false
            });
        }
    }

    fn count(&mut self, note: (Rat, GracePitches), other: (Rat, GracePitches)) {
        self.matched += 1;
        self.duration_matches += usize::from(note.0 == other.0);
        if !(note.1.is_empty() && other.1.is_empty()) {
            if note.1 == other.1 {
                self.grace_matches += 1;
            } else {
                self.grace_mismatches += 1;
            }
        }
    }
}

/// Compares `candidate` against `reference` at the note level.
///
/// Fails only when a score carries an unparseable `rhythm_grid` (a missing
/// grid falls back to one quarter note per step, which is only meaningful if
/// both sides agree — importers always write the grid).
pub fn compare_scores(candidate: &Score, reference: &Score) -> Result<CompareReport, String> {
    let candidate_grid = score_grid(candidate, "candidate")?;
    let reference_grid = score_grid(reference, "reference")?;
    let candidate_events = flatten(candidate, candidate_grid);
    let reference_events = flatten(reference, reference_grid);

    let mut unmatched_reference = by_position(&reference_events);
    let mut candidate_leftover: Vec<(Rat, i64)> = Vec::new();
    let mut pairs = Pairs::default();
    for (position, mut notes) in by_position(&candidate_events) {
        if let Some(others) = unmatched_reference.get_mut(&position) {
            pairs.take(&mut notes, others);
        }
        candidate_leftover.extend(notes.iter().map(|_| position));
    }
    let Pairs {
        matched,
        duration_matches,
        grace_matches,
        grace_mismatches,
    } = pairs;
    let reference_leftover: Vec<(Rat, i64)> = unmatched_reference
        .iter()
        .flat_map(|(&key, entries)| entries.iter().map(move |_| key))
        .collect();

    // Diagnostics: classify unmatched pairs without consuming them twice.
    let mut octave_errors = 0usize;
    let mut timing_near_misses = 0usize;
    let step = candidate_grid.max(reference_grid);
    let mut used = vec![false; reference_leftover.len()];
    for &(onset, pitch) in &candidate_leftover {
        if let Some(i) = reference_leftover
            .iter()
            .enumerate()
            .position(|(i, r)| !used[i] && r.0 == onset && r.1 != pitch && (r.1 - pitch) % 12 == 0)
        {
            used[i] = true;
            octave_errors += 1;
            continue;
        }
        if let Some(i) = reference_leftover.iter().enumerate().position(|(i, r)| {
            !used[i] && r.1 == pitch && r.0 != onset && within_one_step(r.0, onset, step)
        }) {
            used[i] = true;
            timing_near_misses += 1;
        }
    }

    let candidate_total = total_duration(candidate, candidate_grid);
    let reference_total = total_duration(reference, reference_grid);
    let candidate_count = candidate_events.len();
    let reference_count = reference_events.len();
    let precision = ratio(matched, candidate_count);
    let recall = ratio(matched, reference_count);
    let f1 = if precision + recall > 0.0 {
        2.0 * precision * recall / (precision + recall)
    } else {
        0.0
    };
    let duration_accuracy = ratio(duration_matches, matched);
    let candidate_grace_notes: usize = candidate_events.iter().map(|e| e.grace.count()).sum();
    let reference_grace_notes: usize = reference_events.iter().map(|e| e.grace.count()).sum();
    let grace_accuracy = ratio(grace_matches, grace_matches + grace_mismatches);
    let total_duration_match = candidate_total == reference_total;
    let exact = matched == candidate_count
        && matched == reference_count
        && duration_matches == matched
        && total_duration_match
        && grace_mismatches == 0
        && candidate_grace_notes == reference_grace_notes;

    Ok(CompareReport {
        matched,
        candidate_only: candidate_count - matched,
        reference_only: reference_count - matched,
        precision,
        recall,
        f1,
        duration_matches,
        duration_accuracy,
        candidate_grace_notes,
        reference_grace_notes,
        grace_matches,
        grace_mismatches,
        grace_accuracy,
        octave_errors,
        timing_near_misses,
        candidate_duration_quarters: format_quarters(candidate_total),
        reference_duration_quarters: format_quarters(reference_total),
        total_duration_match,
        candidate_measures: measure_count(candidate, candidate_total),
        reference_measures: measure_count(reference, reference_total),
        exact,
    })
}

fn score_grid(score: &Score, label: &str) -> Result<Rat, String> {
    match &score.rhythm_grid {
        Some(name) => note_value_from_name(name)
            .ok_or_else(|| format!("{} has an unrecognized rhythm_grid '{}'", label, name)),
        None => Ok(Rat::new(1, 1)),
    }
}

/// Flattens every cell to absolute-pitch note events on the exact time base.
fn flatten(score: &Score, grid: Rat) -> Vec<NoteEvent> {
    let base = score.root_note.unwrap_or(DEFAULT_BASE_NOTE);
    let mut events = Vec::new();
    for cell in &score.cells {
        let mut current: Option<(usize, i64)> = None;
        let mut current_grace = GracePitches::default();
        let mut end = 0usize;
        for (index, step) in cell.iter().enumerate() {
            if step.held && current.is_some() {
                end = index + 1;
                continue;
            }
            if let Some((start, pitch)) = current.take() {
                events.push(event_at(start, end, pitch, grid, current_grace));
            }
            if let Some(offset) = step.note {
                let mut grace = GracePitches::default();
                for grace_offset in step.grace.iter() {
                    grace.pitches[grace.len as usize] = base + i64::from(grace_offset);
                    grace.len += 1;
                }
                current = Some((index, base + i64::from(offset)));
                current_grace = grace;
                end = index + 1;
            }
        }
        if let Some((start, pitch)) = current.take() {
            events.push(event_at(start, end, pitch, grid, current_grace));
        }
    }
    events
}

fn event_at(start: usize, end: usize, pitch: i64, grid: Rat, grace: GracePitches) -> NoteEvent {
    NoteEvent {
        onset: Rat::new(start as i64 * grid.num(), grid.den()),
        duration: Rat::new((end - start) as i64 * grid.num(), grid.den()),
        pitch,
        grace,
    }
}

/// Total sounding span: the longest cell, in quarter notes.
fn total_duration(score: &Score, grid: Rat) -> Rat {
    let steps = score.cells.iter().map(Vec::len).max().unwrap_or(0);
    Rat::new(steps as i64 * grid.num(), grid.den())
}

fn measure_count(score: &Score, total: Rat) -> Option<u64> {
    let signature = score.time_signature?;
    let measure = Rat::new(
        i64::from(signature.beats_per_measure) * 4,
        i64::from(signature.beat_unit),
    );
    total.div_exact(measure).map(|n| n as u64)
}

fn within_one_step(a: Rat, b: Rat, step: Rat) -> bool {
    let (low, high) = if a <= b { (a, b) } else { (b, a) };
    high - low <= step
}

fn ratio(numerator: usize, denominator: usize) -> f64 {
    if denominator == 0 {
        1.0
    } else {
        numerator as f64 / denominator as f64
    }
}

fn format_quarters(value: Rat) -> String {
    if value.den() == 1 {
        value.num().to_string()
    } else {
        format!("{}/{}", value.num(), value.den())
    }
}

#[cfg(test)]
mod tests;
