//! Tempo marks to a tempo map.

use crate::invention::score::TempoPoint;
use crate::music::Rat;

/// Turns positioned tempo marks into `(initial tempo, tempo_map)`.
///
/// Marks are placed on the step grid, ordered, and de-duplicated: a later mark
/// at the same step supersedes an earlier one, and a mark that restates the
/// preceding tempo is dropped. The map is emitted only when the piece actually
/// changes tempo (two or more distinct tempos); a constant-tempo piece yields
/// just the scalar `tempo`, so existing single-tempo imports are unchanged.
pub(super) fn build_tempo_map(
    tempo_events: &[(Rat, f32)],
    grid: Rat,
) -> Result<(Option<f32>, Vec<TempoPoint>), String> {
    let mut placed: Vec<(u64, f32)> = Vec::with_capacity(tempo_events.len());
    for (onset, bpm) in tempo_events {
        let at_step = onset
            .div_exact(grid)
            .ok_or("internal: tempo mark is not on the step grid")? as u64;
        placed.push((at_step, *bpm));
    }
    // Stable sort keeps document order among marks sharing a step.
    placed.sort_by_key(|(at_step, _)| *at_step);

    let mut map: Vec<TempoPoint> = Vec::new();
    for (at_step, bpm) in placed {
        if let Some(last) = map.last_mut() {
            if last.at_step == at_step {
                last.bpm = bpm;
                continue;
            }
            if last.bpm == bpm {
                continue;
            }
        }
        map.push(TempoPoint {
            at_step,
            bpm,
            ramp_steps: None,
        });
    }

    let tempo = map.first().map(|point| point.bpm);
    // A single (or collapsed-to-one) tempo needs no map.
    let tempo_map = if map.len() > 1 { map } else { Vec::new() };
    Ok((tempo, tempo_map))
}

/// Reads a quarter-note BPM from a `<sound tempo>` element or a `<direction>`
/// that contains one. `<sound tempo>` is always quarter notes per minute in
/// MusicXML, regardless of the displayed metronome unit, so metric
/// modulations resolve to their true playback tempo.
pub(super) fn tempo_from(element: roxmltree::Node) -> Option<f32> {
    let sound = if element.has_tag_name("sound") {
        Some(element)
    } else {
        element.descendants().find(|n| n.has_tag_name("sound"))
    };
    sound
        .and_then(|n| n.attribute("tempo"))
        .and_then(|t| t.parse::<f32>().ok())
        .filter(|bpm| bpm.is_finite() && *bpm > 0.0)
}

/// Whether a direction carries gradual-tempo text (ritardando / accelerando /
/// rallentando / allargando), which MusicXML notates without a target tempo.
pub(super) fn has_gradual_tempo_text(element: roxmltree::Node) -> bool {
    element.descendants().any(|node| {
        node.has_tag_name("words")
            && node.text().is_some_and(|text| {
                let text = text.trim().to_ascii_lowercase();
                ["rit", "rall", "accel", "allarg"]
                    .iter()
                    .any(|marking| text.starts_with(marking))
            })
    })
}
