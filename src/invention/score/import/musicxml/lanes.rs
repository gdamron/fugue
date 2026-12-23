//! A voice's notes to cells.

use std::collections::BTreeMap;

use super::{ConvertReport, BASE_NOTE};
use crate::modules::{GraceChain, Step};
use crate::music::Rat;

/// A sounding note with an exact global onset and duration (quarter notes).
#[derive(Debug, Clone)]
pub(super) struct NoteEvent {
    pub(super) onset: Rat,
    pub(super) duration: Rat,
    pub(super) midi: i64,
    pub(super) tie_start: bool,
    pub(super) tie_stop: bool,
    /// Dynamic level at this onset; assigned from the part's dynamic curve
    /// after ties merge, `None` when the part has no dynamics.
    pub(super) velocity: Option<f32>,
    /// Grace-note pitches (MIDI) decorating this onset, in played order.
    pub(super) grace: Vec<i64>,
}

/// Merges tie chains into single long events. A tie-stop event joins the open
/// tie-start event of the same pitch that ends exactly where it begins.
pub(super) fn merge_ties(mut events: Vec<NoteEvent>, report: &mut ConvertReport) -> Vec<NoteEvent> {
    events.sort_by(|a, b| a.onset.cmp(&b.onset).then(b.midi.cmp(&a.midi)));
    let mut merged: Vec<NoteEvent> = Vec::with_capacity(events.len());
    // Open tie chains awaiting continuation, by pitch.
    let mut open: BTreeMap<i64, usize> = BTreeMap::new();
    for event in events {
        if event.tie_stop {
            if let Some(&idx) = open.get(&event.midi) {
                let end = merged[idx].onset + merged[idx].duration;
                if end == event.onset {
                    merged[idx].duration = merged[idx].duration + event.duration;
                    report.ties_merged += 1;
                    if !event.grace.is_empty() {
                        // A grace into a tie continuation has no onset of its
                        // own to decorate; the chain on the tie's first note
                        // (if any) is kept.
                        report.grace_notes_skipped += event.grace.len();
                        report.warnings.push(format!(
                            "{} grace note(s) into a tie continuation of pitch {} skipped",
                            event.grace.len(),
                            event.midi
                        ));
                    }
                    if !event.tie_start {
                        open.remove(&event.midi);
                    }
                    continue;
                }
            }
            report.warnings.push(format!(
                "tie into pitch {} could not be matched to a preceding note; kept as a new onset",
                event.midi
            ));
        }
        let idx = merged.len();
        merged.push(event.clone());
        if event.tie_start {
            open.insert(event.midi, idx);
        }
    }
    merged
}

/// Splits a voice's events into monophonic lanes by greedy interval coloring:
/// events are taken in onset order (higher pitch first at equal onsets) and
/// claim the lowest-numbered lane that is free.
pub(super) fn assign_lanes(mut events: Vec<NoteEvent>) -> Vec<Vec<NoteEvent>> {
    events.sort_by(|a, b| a.onset.cmp(&b.onset).then(b.midi.cmp(&a.midi)));
    let mut lanes: Vec<Vec<NoteEvent>> = Vec::new();
    let mut lane_ends: Vec<Rat> = Vec::new();
    for event in events {
        let end = event.onset + event.duration;
        match lane_ends.iter().position(|&e| e <= event.onset) {
            Some(lane) => {
                lane_ends[lane] = end;
                lanes[lane].push(event);
            }
            None => {
                lane_ends.push(end);
                lanes.push(vec![event]);
            }
        }
    }
    lanes
}

/// Renders one lane's events onto the step grid.
pub(super) fn emit_lane(
    events: &[NoteEvent],
    grid: Rat,
    steps_per_cell: usize,
    label: &str,
) -> Result<Vec<Step>, String> {
    let mut steps = vec![Step::rest(); steps_per_cell];
    for event in events {
        let start = event
            .onset
            .div_exact(grid)
            .ok_or_else(|| format!("internal: {} onset off the rhythm grid", label))?
            as usize;
        let len = event
            .duration
            .div_exact(grid)
            .ok_or_else(|| format!("internal: {} duration off the rhythm grid", label))?
            as usize;
        if len == 0 || start + len > steps_per_cell {
            return Err(format!(
                "internal: {} event exceeds the piece length",
                label
            ));
        }
        let mut note = Step::note((event.midi - BASE_NOTE) as i8);
        note.velocity = event.velocity;
        if !event.grace.is_empty() {
            // Chains longer than MAX_GRACE_NOTES were truncated (with a
            // warning) before lane assignment.
            let mut offsets: Vec<i8> = Vec::with_capacity(event.grace.len());
            for &midi in &event.grace {
                offsets.push((midi - BASE_NOTE) as i8);
            }
            note.grace = GraceChain::from_slice(&offsets)
                .map_err(|err| format!("internal: {} grace chain: {}", label, err))?;
        }
        steps[start] = note;
        for step in steps.iter_mut().skip(start + 1).take(len - 1) {
            *step = Step::held();
        }
    }
    Ok(steps)
}
