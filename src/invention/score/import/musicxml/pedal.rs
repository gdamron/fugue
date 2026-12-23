//! Sustain-pedal marks to a gate lane.

use super::{ConvertReport, Grid};
use crate::modules::Step;
use crate::music::Rat;

/// A positioned sustain-pedal event scanned from a part, in document order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum PedalEvent {
    /// `<pedal type="start">` — dampers up from this onset.
    Down(Rat),
    /// `<pedal type="stop">` — dampers back down at this onset.
    Up(Rat),
    /// `<pedal type="change">` — a retake: up and immediately down again.
    Retake(Rat),
}

impl PedalEvent {
    pub(super) fn onset(&self) -> Rat {
        match self {
            PedalEvent::Down(onset) | PedalEvent::Up(onset) | PedalEvent::Retake(onset) => *onset,
        }
    }
}

/// Compiles a part's pedal events into one gate lane on the step grid:
/// pedal-down is a note-0 onset with `held` continuations for the span,
/// pedal-up returns to rests, a retake starts a fresh onset (its release gap
/// is the pedal lift). Odd sequences degrade gracefully with a warning: a
/// down while already down is treated as a retake, an up or change while up
/// is ignored, and a span left open at the end holds to the final step.
pub(super) fn build_pedal_lane(
    events: &[PedalEvent],
    grid: &Grid,
    part: &str,
    report: &mut ConvertReport,
) -> Result<Vec<Step>, String> {
    let mut events = events.to_vec();
    // Stable: document order breaks ties at equal onsets.
    events.sort_by_key(PedalEvent::onset);

    let mut steps = vec![Step::rest(); grid.steps];
    // Step index of the open pedal-down span, if any.
    let mut down_at: Option<usize> = None;

    let close_span = |steps: &mut Vec<Step>, from: usize, to: usize| {
        for step in steps.iter_mut().take(to).skip(from + 1) {
            *step = Step::held();
        }
    };

    for event in &events {
        let at = grid.steps_in(event.onset())?.min(grid.steps - 1);

        match event {
            PedalEvent::Down(_) => {
                if let Some(from) = down_at {
                    report.warnings.push(format!(
                        "part {}: pedal starts while already down; treated as a retake",
                        part
                    ));
                    close_span(&mut steps, from, at);
                }
                steps[at] = Step::note(0);
                down_at = Some(at);
            }
            PedalEvent::Retake(_) => match down_at {
                Some(from) => {
                    close_span(&mut steps, from, at);
                    steps[at] = Step::note(0);
                    down_at = Some(at);
                }
                None => {
                    report.warnings.push(format!(
                        "part {}: pedal change with no pedal down; ignored",
                        part
                    ));
                }
            },
            PedalEvent::Up(_) => match down_at.take() {
                Some(from) => close_span(&mut steps, from, at),
                None => report.warnings.push(format!(
                    "part {}: pedal stop with no pedal down; ignored",
                    part
                )),
            },
        }
    }

    // A span left open holds to the end of the piece.
    if let Some(from) = down_at {
        close_span(&mut steps, from, grid.steps);
    }

    Ok(steps)
}

/// Scans a `<direction>` for `<pedal>` elements. `start`/`stop`/`change`
/// become pedal events; `continue` spans (line drawing) need none; sostenuto
/// and other types are not modeled and warn.
pub(super) fn collect_pedal(
    element: roxmltree::Node,
    onset: Rat,
    measure: &str,
    events: &mut Vec<PedalEvent>,
    report: &mut ConvertReport,
) {
    for pedal in element
        .descendants()
        .filter(|node| node.has_tag_name("pedal"))
    {
        match pedal.attribute("type") {
            Some("start") | Some("resume") => events.push(PedalEvent::Down(onset)),
            Some("stop") | Some("discontinue") => events.push(PedalEvent::Up(onset)),
            Some("change") => events.push(PedalEvent::Retake(onset)),
            // "continue" only extends the drawn pedal line.
            Some("continue") | None => continue,
            Some(other) => {
                report.warnings.push(format!(
                    "measure {}: pedal type '{}' is not modeled; skipped",
                    measure, other
                ));
                continue;
            }
        }
        report.pedal_events += 1;
    }
}
