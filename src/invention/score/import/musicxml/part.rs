//! Reading a `<part>`: its notes and marks at their exact times.

use std::collections::BTreeMap;

use super::dynamics::{collect_dynamics, DynamicEvent};
use super::lanes::NoteEvent;
use super::pedal::{collect_pedal, PedalEvent};
use super::tempo::{has_gradual_tempo_text, tempo_from};
use super::{child_text, ConvertReport};
use crate::invention::TimeSignature;
use crate::music::{Note, Rat};

/// One `<part>` reduced to per-voice note events plus measure lengths.
pub(super) struct PartEvents {
    pub(super) id: String,
    /// Keyed by `(numeric voice sort key, voice label)` for stable ordering.
    pub(super) voices: BTreeMap<(u32, String), Vec<NoteEvent>>,
    pub(super) capacities: Vec<Rat>,
    /// Playback tempo marks as `(global onset in quarter notes, quarter-note
    /// BPM)`, in document order. Sourced from `<sound tempo>` elements, which
    /// is how notation editors encode tempo and metric modulations.
    pub(super) tempo_events: Vec<(Rat, f32)>,
    /// Dynamics marks and hairpins, in document order. Part-level: a piano
    /// dynamic governs both staves, so `<staff>` on the direction is ignored.
    pub(super) dynamic_events: Vec<DynamicEvent>,
    /// Sustain-pedal events, in document order. Part-level like dynamics:
    /// one pedal governs the whole instrument.
    pub(super) pedal_events: Vec<PedalEvent>,
}

pub(super) fn convert_part(
    part: roxmltree::Node,
    id: String,
    report: &mut ConvertReport,
) -> Result<PartEvents, String> {
    let mut voices: BTreeMap<(u32, String), Vec<NoteEvent>> = BTreeMap::new();
    // Grace notes awaiting the next pitched note in their voice.
    let mut pending_graces: BTreeMap<(u32, String), Vec<i64>> = BTreeMap::new();
    let mut capacities = Vec::new();
    let mut tempo_events: Vec<(Rat, f32)> = Vec::new();
    let mut dynamic_events: Vec<DynamicEvent> = Vec::new();
    let mut pedal_events: Vec<PedalEvent> = Vec::new();
    let mut divisions: i64 = 1;
    let mut time_signature = TimeSignature::default();
    let mut seen_time = false;
    let mut measure_start = Rat::new(0, 1);

    for measure in part.children().filter(|n| n.has_tag_name("measure")) {
        let number = measure.attribute("number").unwrap_or("?");
        let mut cursor = Rat::new(0, 1);
        let mut high_water = cursor;
        // Onset of the most recent non-chord note, for `<chord/>` members.
        let mut chord_onset: Option<Rat> = None;

        for element in measure.children().filter(|n| n.is_element()) {
            match element.tag_name().name() {
                "attributes" => {
                    if let Some(text) = child_text(element, "divisions") {
                        divisions = text.parse::<i64>().map_err(|_| {
                            format!("measure {}: invalid <divisions> '{}'", number, text)
                        })?;
                        if divisions <= 0 {
                            return Err(format!(
                                "measure {}: <divisions> must be positive",
                                number
                            ));
                        }
                    }
                    if let Some(time) = element.children().find(|n| n.has_tag_name("time")) {
                        if let (Some(beats), Some(unit)) =
                            (child_text(time, "beats"), child_text(time, "beat-type"))
                        {
                            if let (Ok(beats), Ok(unit)) =
                                (beats.parse::<u32>(), unit.parse::<u32>())
                            {
                                if beats > 0 && unit > 0 {
                                    let next = TimeSignature {
                                        beats_per_measure: beats,
                                        beat_unit: unit,
                                    };
                                    if seen_time && next != time_signature {
                                        report.warnings.push(format!(
                                            "time signature changes to {}/{} at measure {}; \
                                             fugue.score.v1 metadata records only the initial \
                                             one (measure lengths on the grid stay exact)",
                                            beats, unit, number
                                        ));
                                    }
                                    seen_time = true;
                                    time_signature = next;
                                }
                            }
                        }
                    }
                }
                "backup" | "forward" => {
                    let duration = required_duration(element, number, divisions)?;
                    cursor = if element.has_tag_name("backup") {
                        cursor - duration
                    } else {
                        cursor + duration
                    };
                    if cursor.is_negative() {
                        return Err(format!(
                            "measure {}: <backup> moved the cursor before the barline",
                            number
                        ));
                    }
                    high_water = high_water.max(cursor);
                }
                "note" => {
                    let voice = element
                        .children()
                        .find(|n| n.has_tag_name("voice"))
                        .and_then(|n| n.text())
                        .unwrap_or("1")
                        .trim()
                        .to_string();
                    let sort = voice.parse::<u32>().unwrap_or(u32::MAX);

                    if element.children().any(|n| n.has_tag_name("cue")) {
                        report.grace_notes_skipped += 1;
                        continue;
                    }
                    if element.children().any(|n| n.has_tag_name("grace")) {
                        // A grace occupies no grid time; hold its pitch until
                        // the next pitched note in this voice consumes it.
                        match note_midi(element, number)? {
                            Some(midi) => {
                                pending_graces.entry((sort, voice)).or_default().push(midi)
                            }
                            None => report.grace_notes_skipped += 1,
                        }
                        continue;
                    }
                    let duration = required_duration(element, number, divisions)?;
                    let is_chord = element.children().any(|n| n.has_tag_name("chord"));
                    let onset = if is_chord {
                        chord_onset.ok_or_else(|| {
                            format!("measure {}: <chord/> note without a preceding note", number)
                        })?
                    } else {
                        cursor
                    };

                    if let Some(midi) = note_midi(element, number)? {
                        let (tie_start, tie_stop) = tie_flags(element);
                        let grace = pending_graces
                            .remove(&(sort, voice.clone()))
                            .unwrap_or_default();
                        voices.entry((sort, voice)).or_default().push(NoteEvent {
                            onset: measure_start + onset,
                            duration,
                            midi,
                            tie_start,
                            tie_stop,
                            velocity: None,
                            grace,
                        });
                    } else if let Some(orphans) = pending_graces.remove(&(sort, voice)) {
                        // A rest interrupts the voice before the graces could
                        // resolve into a principal note.
                        report.grace_notes_skipped += orphans.len();
                        report.warnings.push(format!(
                            "measure {}: {} grace note(s) precede a rest and could not attach \
                             to a principal note; skipped",
                            number,
                            orphans.len()
                        ));
                    }

                    if !is_chord {
                        chord_onset = Some(cursor);
                        cursor = cursor + duration;
                        high_water = high_water.max(cursor);
                    }
                }
                "direction" | "sound" => {
                    // Tempo marks apply at the current time position.
                    if let Some(bpm) = tempo_from(element) {
                        tempo_events.push((measure_start + cursor, bpm));
                    }
                    collect_dynamics(
                        element,
                        measure_start + cursor,
                        number,
                        &mut dynamic_events,
                        report,
                    );
                    collect_pedal(
                        element,
                        measure_start + cursor,
                        number,
                        &mut pedal_events,
                        report,
                    );
                    // A gradual change (rit./accel.) is a text direction with
                    // no target tempo, so it cannot be encoded faithfully.
                    if has_gradual_tempo_text(element) {
                        report.warnings.push(format!(
                            "measure {}: a gradual tempo change (rit./accel.) is notated as text \
                             with no target tempo; it is not encoded in the tempo_map — realize \
                             it as a tempo_map ramp_steps glide or an invention interpretation",
                            number
                        ));
                    }
                }
                _ => {}
            }
        }

        // Nominal measure length comes from the time signature; pickup
        // (implicit) measures are as long as their content.
        let nominal = Rat::new(
            i64::from(time_signature.beats_per_measure) * 4,
            i64::from(time_signature.beat_unit),
        );
        let capacity = if measure.attribute("implicit") == Some("yes") {
            high_water
        } else {
            nominal
        };
        if high_water > capacity {
            return Err(format!(
                "measure {}: content is longer than the {}/{} time signature allows",
                number, time_signature.beats_per_measure, time_signature.beat_unit
            ));
        }
        if !capacity.is_positive() {
            return Err(format!("measure {}: empty implicit measure", number));
        }
        measure_start = measure_start + capacity;
        capacities.push(capacity);
    }

    for ((_, voice), orphans) in pending_graces {
        report.grace_notes_skipped += orphans.len();
        report.warnings.push(format!(
            "{} grace note(s) at the end of voice {} have no principal note to attach to; \
             skipped",
            orphans.len(),
            voice
        ));
    }

    Ok(PartEvents {
        id,
        voices,
        capacities,
        tempo_events,
        dynamic_events,
        pedal_events,
    })
}

fn required_duration(
    element: roxmltree::Node,
    measure: &str,
    divisions: i64,
) -> Result<Rat, String> {
    let text = child_text(element, "duration").ok_or_else(|| {
        format!(
            "measure {}: <{}> is missing <duration>",
            measure,
            element.tag_name().name()
        )
    })?;
    let value = text
        .parse::<i64>()
        .map_err(|_| format!("measure {}: invalid <duration> '{}'", measure, text))?;
    if value < 0 {
        return Err(format!("measure {}: negative <duration>", measure));
    }
    Ok(Rat::new(value, divisions))
}

/// MIDI note number for a pitched note; `None` for rests and unpitched notes.
///
/// The XML extraction and error context live here; the spelled-pitch → MIDI
/// mapping itself is [`Note::from_spelling`] in `crate::music`.
fn note_midi(element: roxmltree::Node, measure: &str) -> Result<Option<i64>, String> {
    if element.children().any(|n| n.has_tag_name("rest")) {
        return Ok(None);
    }
    let Some(pitch) = element.children().find(|n| n.has_tag_name("pitch")) else {
        // `<unpitched>` percussion and similar carry no pitch to transcribe.
        return Ok(None);
    };
    let step = child_text(pitch, "step")
        .ok_or_else(|| format!("measure {}: <pitch> missing <step>", measure))?;
    let step = match step.chars().next() {
        Some(letter) if step.len() == 1 => letter,
        _ => return Err(format!("measure {}: invalid <step> '{}'", measure, step)),
    };
    let alter = child_text(pitch, "alter")
        .map(|t| {
            t.parse::<f32>()
                .map_err(|_| format!("measure {}: invalid <alter> '{}'", measure, t))
        })
        .transpose()?
        .unwrap_or(0.0);
    if alter.fract() != 0.0 {
        return Err(format!(
            "measure {}: microtonal <alter> {} is not representable",
            measure, alter
        ));
    }
    let octave = child_text(pitch, "octave")
        .ok_or_else(|| format!("measure {}: <pitch> missing <octave>", measure))?
        .parse::<i32>()
        .map_err(|_| format!("measure {}: invalid <octave>", measure))?;
    let note = Note::from_spelling(step, alter as i32, octave).ok_or_else(|| {
        format!(
            "measure {}: '{}' (alter {}, octave {}) is not a MIDI pitch",
            measure, step, alter, octave
        )
    })?;
    Ok(Some(i64::from(note.midi_note)))
}

fn tie_flags(element: roxmltree::Node) -> (bool, bool) {
    let mut start = false;
    let mut stop = false;
    for tie in element.children().filter(|n| n.has_tag_name("tie")) {
        match tie.attribute("type") {
            Some("start") => start = true,
            Some("stop") => stop = true,
            _ => {}
        }
    }
    (start, stop)
}
