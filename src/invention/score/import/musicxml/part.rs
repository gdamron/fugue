//! Reading a `<part>`: its notes and marks at their exact times.

use std::collections::BTreeMap;

use roxmltree::Node;

use super::dynamics::{collect_dynamics, DynamicEvent};
use super::lanes::NoteEvent;
use super::pedal::{collect_pedal, PedalEvent};
use super::tempo::{has_gradual_tempo_text, tempo_from};
use super::times::{within_piece, Times, MAX_DIVISIONS};
use super::{child_text, read_time_signature, ConvertReport};
use crate::invention::TimeSignature;
use crate::music::{Note, Rat};

/// `(numeric voice sort key, voice label)`, for a stable order.
pub(super) type VoiceKey = (u32, String);

/// One `<part>` reduced to per-voice note events plus measure lengths.
#[derive(Default)]
pub(super) struct PartEvents {
    pub(super) id: String,
    pub(super) voices: BTreeMap<VoiceKey, Vec<NoteEvent>>,
    /// The length of each measure, in quarter notes.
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

/// Reads one part, its measures in order.
pub(super) fn read_part(
    part: Node,
    times: &mut Times,
    report: &mut ConvertReport,
) -> Result<PartEvents, String> {
    let start = Rat::new(0, 1);
    let mut reader = PartReader {
        events: PartEvents {
            id: part.attribute("id").unwrap_or("?").to_string(),
            ..PartEvents::default()
        },
        times,
        report,
        pending_graces: BTreeMap::new(),
        divisions: 1,
        time_signature: None,
        measure_start: start,
        cursor: start,
        high_water: start,
        chord_onset: None,
    };
    for measure in part.children().filter(|n| n.has_tag_name("measure")) {
        let number = measure.attribute("number").unwrap_or("?");
        reader
            .measure(measure, number)
            .map_err(|err| format!("measure {}: {}", number, err))?;
    }
    Ok(reader.finish())
}

/// What reading a part carries from element to element.
struct PartReader<'r> {
    events: PartEvents,
    times: &'r mut Times,
    report: &'r mut ConvertReport,
    /// Grace notes awaiting the next pitched note in their voice.
    pending_graces: BTreeMap<VoiceKey, Vec<i64>>,
    /// `<duration>` units in a quarter note.
    divisions: i64,
    /// `None` until the part gives one, which reads as 4/4.
    time_signature: Option<TimeSignature>,
    measure_start: Rat,
    /// Where the next element falls in the measure.
    cursor: Rat,
    /// How far into the measure its content reaches.
    high_water: Rat,
    /// Onset of the most recent non-chord note, for `<chord/>` members.
    chord_onset: Option<Rat>,
}

impl PartReader<'_> {
    fn measure(&mut self, measure: Node, number: &str) -> Result<(), String> {
        self.cursor = Rat::new(0, 1);
        self.high_water = self.cursor;
        self.chord_onset = None;
        for element in measure.children().filter(|n| n.is_element()) {
            match element.tag_name().name() {
                "attributes" => self.attributes(element, number)?,
                "backup" => {
                    let duration = self.duration(element)?;
                    self.move_cursor(self.cursor - duration)?;
                }
                "forward" => {
                    let duration = self.duration(element)?;
                    self.move_cursor(self.cursor + duration)?;
                }
                "note" => self.note(element, number)?,
                "direction" | "sound" => self.direction(element, number),
                _ => {}
            }
        }
        self.end_measure(measure.attribute("implicit") == Some("yes"))
    }

    fn attributes(&mut self, element: Node, number: &str) -> Result<(), String> {
        if let Some(text) = child_text(element, "divisions") {
            self.divisions = text
                .parse::<i64>()
                .map_err(|_| format!("invalid <divisions> '{}'", text))?;
            if self.divisions <= 0 {
                return Err("<divisions> must be positive".to_string());
            }
            if self.divisions > MAX_DIVISIONS {
                return Err(format!("<divisions> is above {MAX_DIVISIONS}"));
            }
        }
        let time = element.children().find(|n| n.has_tag_name("time"));
        let Some(next) = time.and_then(read_time_signature) else {
            return Ok(());
        };
        if self.time_signature.is_some_and(|current| current != next) {
            self.report.warnings.push(format!(
                "time signature changes to {}/{} at measure {}; \
                 fugue.score.v1 metadata records only the initial \
                 one (measure lengths on the grid stay exact)",
                next.beats_per_measure, next.beat_unit, number
            ));
        }
        self.time_signature = Some(next);
        Ok(())
    }

    fn move_cursor(&mut self, to: Rat) -> Result<(), String> {
        if to.is_negative() {
            return Err("<backup> moved the cursor before the barline".to_string());
        }
        within_piece(self.measure_start + to)?;
        self.cursor = to;
        self.high_water = self.high_water.max(to);
        Ok(())
    }

    fn note(&mut self, element: Node, number: &str) -> Result<(), String> {
        let has = |name: &str| element.children().any(|n| n.has_tag_name(name));
        let label = child_text(element, "voice").unwrap_or("1");
        let voice: VoiceKey = (label.parse().unwrap_or(u32::MAX), label.to_string());

        if has("cue") {
            self.report.grace_notes_skipped += 1;
            return Ok(());
        }
        if has("grace") {
            // A grace occupies no grid time; hold its pitch until the next
            // pitched note in this voice consumes it.
            match note_midi(element)? {
                Some(midi) => self.pending_graces.entry(voice).or_default().push(midi),
                None => self.report.grace_notes_skipped += 1,
            }
            return Ok(());
        }
        let duration = self.duration(element)?;
        let is_chord = has("chord");
        let onset = if is_chord {
            self.chord_onset
                .ok_or("<chord/> note without a preceding note")?
        } else {
            self.cursor
        };

        let pitch = note_midi(element)?;
        let grace = self.pending_graces.remove(&voice).unwrap_or_default();
        if let Some(midi) = pitch {
            let (tie_start, tie_stop) = tie_flags(element);
            let events = self.events.voices.entry(voice).or_default();
            events.push(NoteEvent {
                onset: self.measure_start + onset,
                duration,
                midi,
                tie_start,
                tie_stop,
                velocity: None,
                grace,
            });
        } else if !grace.is_empty() {
            // A rest interrupts the voice before the graces could resolve
            // into a principal note.
            self.report.grace_notes_skipped += grace.len();
            self.report.warnings.push(format!(
                "measure {}: {} grace note(s) precede a rest and could not attach \
                 to a principal note; skipped",
                number,
                grace.len()
            ));
        }

        if !is_chord {
            self.chord_onset = Some(self.cursor);
            self.move_cursor(self.cursor + duration)?;
        }
        Ok(())
    }

    /// Marks apply at the current time position.
    fn direction(&mut self, element: Node, number: &str) {
        let onset = self.measure_start + self.cursor;
        let (events, report) = (&mut self.events, &mut *self.report);
        if let Some(bpm) = tempo_from(element) {
            events.tempo_events.push((onset, bpm));
        }
        collect_dynamics(element, onset, number, &mut events.dynamic_events, report);
        collect_pedal(element, onset, number, &mut events.pedal_events, report);
        // A gradual change (rit./accel.) is a text direction with no target
        // tempo, so it cannot be encoded faithfully.
        if has_gradual_tempo_text(element) {
            report.warnings.push(format!(
                "measure {}: a gradual tempo change (rit./accel.) is notated as text \
                 with no target tempo; it is not encoded in the tempo_map — realize \
                 it as a tempo_map ramp_steps glide or an invention interpretation",
                number
            ));
        }
    }

    /// The length of a measure comes from the time signature, but a pickup
    /// (`implicit`) is as long as its content.
    fn end_measure(&mut self, implicit: bool) -> Result<(), String> {
        let signature = self.time_signature.unwrap_or_default();
        let capacity = if implicit {
            self.high_water
        } else {
            self.times.quarters(
                i64::from(signature.beats_per_measure) * 4,
                i64::from(signature.beat_unit),
            )?
        };
        if self.high_water > capacity {
            return Err(format!(
                "content is longer than the {}/{} time signature allows",
                signature.beats_per_measure, signature.beat_unit
            ));
        }
        if !capacity.is_positive() {
            return Err("empty implicit measure".to_string());
        }
        self.measure_start = within_piece(self.measure_start + capacity)?;
        self.events.capacities.push(capacity);
        Ok(())
    }

    fn duration(&mut self, element: Node) -> Result<Rat, String> {
        let text = child_text(element, "duration")
            .ok_or_else(|| format!("<{}> is missing <duration>", element.tag_name().name()))?;
        let value = text
            .parse::<i64>()
            .map_err(|_| format!("invalid <duration> '{}'", text))?;
        if value < 0 {
            return Err("negative <duration>".to_string());
        }
        self.times.quarters(value, self.divisions)
    }

    fn finish(self) -> PartEvents {
        for ((_, voice), orphans) in self.pending_graces {
            self.report.grace_notes_skipped += orphans.len();
            self.report.warnings.push(format!(
                "{} grace note(s) at the end of voice {} have no principal note to attach to; \
                 skipped",
                orphans.len(),
                voice
            ));
        }
        self.events
    }
}

/// MIDI note number for a pitched note; `None` for rests and unpitched notes.
///
/// The XML extraction and error context live here; the spelled-pitch → MIDI
/// mapping itself is [`Note::from_spelling`] in `crate::music`.
fn note_midi(element: Node) -> Result<Option<i64>, String> {
    if element.children().any(|n| n.has_tag_name("rest")) {
        return Ok(None);
    }
    let Some(pitch) = element.children().find(|n| n.has_tag_name("pitch")) else {
        // `<unpitched>` percussion and similar carry no pitch to transcribe.
        return Ok(None);
    };
    let step = child_text(pitch, "step").ok_or_else(|| "<pitch> missing <step>".to_string())?;
    let step = match step.chars().next() {
        Some(letter) if step.len() == 1 => letter,
        _ => return Err(format!("invalid <step> '{}'", step)),
    };
    let alter = child_text(pitch, "alter")
        .map(|t| {
            t.parse::<f32>()
                .map_err(|_| format!("invalid <alter> '{}'", t))
        })
        .transpose()?
        .unwrap_or(0.0);
    if alter.fract() != 0.0 {
        return Err(format!("microtonal <alter> {} is not representable", alter));
    }
    let octave = child_text(pitch, "octave")
        .ok_or_else(|| "<pitch> missing <octave>".to_string())?
        .parse::<i32>()
        .map_err(|_| "invalid <octave>".to_string())?;
    let note = Note::from_spelling(step, alter as i32, octave).ok_or_else(|| {
        format!(
            "'{}' (alter {}, octave {}) is not a MIDI pitch",
            step, alter, octave
        )
    })?;
    Ok(Some(i64::from(note.midi_note)))
}

/// Whether a note starts a tie, and whether it ends one.
fn tie_flags(element: Node) -> (bool, bool) {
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
