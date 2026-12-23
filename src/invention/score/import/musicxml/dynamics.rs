//! Dynamic marks and hairpins to a velocity curve.

use super::ConvertReport;
use crate::music::Rat;

/// Canonical dynamic mark → velocity table (see the score module docs):
/// each mark's conventional MIDI velocity normalized by 127, quiet to loud.
const DYNAMIC_MARKS: &[(&str, f32)] = &[
    ("pppp", 10.0 / 127.0),
    ("ppp", 16.0 / 127.0),
    ("pp", 33.0 / 127.0),
    ("p", 49.0 / 127.0),
    ("mp", 64.0 / 127.0),
    ("mf", 80.0 / 127.0),
    ("f", 96.0 / 127.0),
    ("ff", 112.0 / 127.0),
    ("fff", 126.0 / 127.0),
    ("ffff", 1.0),
];

/// Velocity for a `<dynamics>` child element name, if it names a level.
/// Accent-type marks (sf, sfz, fp, rf…) are attack events, not levels, and
/// return `None`.
fn mark_velocity(name: &str) -> Option<f32> {
    DYNAMIC_MARKS
        .iter()
        .find(|(mark, _)| *mark == name)
        .map(|(_, velocity)| *velocity)
}

/// One mark level up (`true`) or down from `from`, for hairpins with no
/// usable target mark: snap to the nearest table entry, then step once.
fn adjacent_mark_level(from: f32, up: bool) -> f32 {
    let nearest = DYNAMIC_MARKS
        .iter()
        .enumerate()
        .min_by(|(_, (_, a)), (_, (_, b))| (a - from).abs().partial_cmp(&(b - from).abs()).unwrap())
        .map(|(index, _)| index)
        .unwrap_or(0);
    let stepped = if up {
        (nearest + 1).min(DYNAMIC_MARKS.len() - 1)
    } else {
        nearest.saturating_sub(1)
    };
    DYNAMIC_MARKS[stepped].1
}

/// A positioned dynamics event scanned from a part, in document order.
#[derive(Debug, Clone, Copy)]
pub(super) enum DynamicEvent {
    /// An explicit mark (p, mf, …) already mapped to a velocity.
    Mark { onset: Rat, velocity: f32 },
    /// A hairpin opening (`<wedge type="crescendo|diminuendo">`).
    WedgeStart { onset: Rat, crescendo: bool },
    /// A hairpin closing (`<wedge type="stop">`).
    WedgeStop { onset: Rat },
}

impl DynamicEvent {
    pub(super) fn onset(&self) -> Rat {
        match self {
            DynamicEvent::Mark { onset, .. }
            | DynamicEvent::WedgeStart { onset, .. }
            | DynamicEvent::WedgeStop { onset } => *onset,
        }
    }
}

/// One linear span of a part's dynamic level: `from` at `start`, arriving at
/// `to` by `end`, then constant `to` until the next segment begins.
pub(super) struct DynamicSegment {
    pub(super) start: Rat,
    pub(super) end: Rat,
    pub(super) from: f32,
    pub(super) to: f32,
}

/// Compiles a part's dynamics events into an ordered piecewise-linear curve.
///
/// Marks are instantaneous level changes. A wedge interpolates from the level
/// at its start to the next explicit mark after it; when no mark follows
/// before another wedge opens — or the mark moves against the hairpin's
/// direction (a dim. "into" a louder section) — the wedge moves one mark
/// level instead. A wedge with no stop event ends at the interrupting mark.
pub(super) fn build_dynamic_curve(
    events: &[DynamicEvent],
    report: &mut ConvertReport,
) -> Vec<DynamicSegment> {
    let mut events = events.to_vec();
    // Stable: document order breaks ties at equal onsets.
    events.sort_by_key(|event| event.onset());

    let mut segments: Vec<DynamicSegment> = Vec::new();
    let mut current: Option<f32> = None;
    let mut index = 0;
    while index < events.len() {
        match events[index] {
            DynamicEvent::Mark { onset, velocity } => {
                segments.push(DynamicSegment {
                    start: onset,
                    end: onset,
                    from: velocity,
                    to: velocity,
                });
                current = Some(velocity);
            }
            // A stop is consumed by its opening wedge; a stray one is inert.
            DynamicEvent::WedgeStop { .. } => {}
            DynamicEvent::WedgeStart {
                onset: start,
                crescendo,
            } => {
                report.hairpins += 1;
                let mut end: Option<Rat> = None;
                let mut target: Option<f32> = None;
                for later in &events[index + 1..] {
                    match later {
                        DynamicEvent::WedgeStop { onset } => {
                            if end.is_none() {
                                end = Some(*onset);
                            }
                        }
                        DynamicEvent::Mark { onset, velocity } => {
                            // A mark interrupting an unstopped wedge ends it.
                            if end.is_none() {
                                end = Some(*onset);
                            }
                            target = Some(*velocity);
                            break;
                        }
                        DynamicEvent::WedgeStart { .. } => {
                            if end.is_some() {
                                // The next mark belongs to the next wedge.
                                break;
                            }
                            // Overlapping wedges: keep looking for our stop.
                        }
                    }
                }
                let Some(end) = end else {
                    report.warnings.push(
                        "a hairpin has no stop event and no following dynamic mark; ignored"
                            .to_string(),
                    );
                    index += 1;
                    continue;
                };
                let from = match (current, target) {
                    (Some(level), _) => level,
                    // No anchor before the wedge: start one level away from
                    // the target, against the hairpin's direction.
                    (None, Some(mark)) => adjacent_mark_level(mark, !crescendo),
                    (None, None) => {
                        report.warnings.push(
                            "a hairpin has no dynamic mark before or after it; ignored".to_string(),
                        );
                        index += 1;
                        continue;
                    }
                };
                let to = match target {
                    // The target must agree with the hairpin's direction.
                    Some(mark) if crescendo == (mark > from) => mark,
                    _ => adjacent_mark_level(from, crescendo),
                };
                segments.push(DynamicSegment {
                    start,
                    end: end.max(start),
                    from,
                    to,
                });
                current = Some(to);
            }
        }
        index += 1;
    }
    segments
}

/// The part's dynamic level at `onset`: linear inside a hairpin span, the
/// arrival level after it, `None` before the first dynamic event.
pub(super) fn velocity_at(segments: &[DynamicSegment], onset: Rat) -> Option<f32> {
    let segment = segments
        .iter()
        .take_while(|segment| segment.start <= onset)
        .last()?;
    if onset >= segment.end || segment.end <= segment.start {
        return Some(segment.to);
    }
    let elapsed = onset - segment.start;
    let span = segment.end - segment.start;
    let progress =
        (elapsed.num() as f32 / elapsed.den() as f32) / (span.num() as f32 / span.den() as f32);
    Some(segment.from + (segment.to - segment.from) * progress)
}

/// Scans a `<direction>` for dynamics content: an explicit mark and/or
/// hairpin wedges. Marks map through [`mark_velocity`]; an unrecognized
/// mark (sf, sfz, fp, …) falls back to the direction's `<sound dynamics>`
/// percentage when present (velocity = 90 × pct / 100, normalized by 127),
/// otherwise it is skipped with a warning.
pub(super) fn collect_dynamics(
    element: roxmltree::Node,
    onset: Rat,
    measure: &str,
    events: &mut Vec<DynamicEvent>,
    report: &mut ConvertReport,
) {
    if let Some(dynamics) = element
        .descendants()
        .find(|node| node.has_tag_name("dynamics"))
    {
        let mark = dynamics
            .children()
            .find(|node| node.is_element())
            .map(|node| node.tag_name().name().to_string());
        let velocity = mark.as_deref().and_then(mark_velocity).or_else(|| {
            element
                .descendants()
                .find(|node| node.has_tag_name("sound"))
                .and_then(|node| node.attribute("dynamics"))
                .and_then(|pct| pct.parse::<f32>().ok())
                .filter(|pct| pct.is_finite() && *pct > 0.0)
                .map(|pct| (pct * 0.9 / 127.0).clamp(0.0, 1.0))
        });
        match velocity {
            Some(velocity) => {
                events.push(DynamicEvent::Mark { onset, velocity });
                report.dynamic_marks += 1;
            }
            None => report.warnings.push(format!(
                "measure {}: dynamic mark '{}' names no level (accent-type \
                 marks are not encoded); skipped",
                measure,
                mark.as_deref().unwrap_or("?")
            )),
        }
    }

    for wedge in element
        .descendants()
        .filter(|node| node.has_tag_name("wedge"))
    {
        match wedge.attribute("type") {
            Some("crescendo") => events.push(DynamicEvent::WedgeStart {
                onset,
                crescendo: true,
            }),
            Some("diminuendo") => events.push(DynamicEvent::WedgeStart {
                onset,
                crescendo: false,
            }),
            Some("stop") => events.push(DynamicEvent::WedgeStop { onset }),
            // "continue" spans need no event; anything else is unknown.
            Some("continue") | None => {}
            Some(other) => report.warnings.push(format!(
                "measure {}: unknown wedge type '{}'; skipped",
                measure, other
            )),
        }
    }
}
