//! A piece's directions as they play, live and offline: what firing one
//! changes and when, what ends a glide, and that none of it is heard as
//! more than the same writes made by hand.

use serde_json::{json, Value};

use crate::alloc_counter::allocator_events;
use crate::invention::piece_controls::tests::{at, intensity, piece, Both};
use crate::{ControlWrite, Invention, RenderEngine};

/// Samples a beat lasts at the clock's 300 bpm.
pub(super) const BEAT: u64 = 9_600;

fn to(module: &str, control: &str, value: impl Into<Value>) -> Value {
    json!({ "module": module, "control": control, "to": value.into() })
}

fn by(module: &str, control: &str, amount: f64) -> Value {
    json!({ "module": module, "control": control, "by": amount })
}

fn between(module: &str, control: &str, min: f64, max: f64) -> Value {
    json!({ "module": module, "control": control, "between": { "min": min, "max": max } })
}

/// The piece under test, a clock at 300 bpm and a filter beside it, with
/// one direction, `go`, making `changes` over `beats`.
pub(super) fn going(changes: Value, beats: f64) -> Value {
    let mut document = piece(json!([intensity(None)]));
    let modules = document["modules"].as_array_mut().unwrap();
    modules.push(
        json!({ "id": "clock", "type": "clock", "config": { "bpm": 300.0, "beats_per_bar": 4 } }),
    );
    modules.push(json!({ "id": "tone", "type": "filter", "config": { "cutoff": 2000.0 } }));
    document["connections"][0] =
        json!({ "from": "osc", "from_port": "audio", "to": "tone", "to_port": "audio" });
    let wire = json!({ "from": "tone", "from_port": "audio", "to": "mix", "to_port": "audio.0" });
    document["connections"].as_array_mut().unwrap().push(wire);
    document["directions"] = json!([
        { "control": "words", "label": "Words", "means": "For whoever plays it." },
        { "control": "go", "label": "Go", "means": "Goes.", "changes": changes, "over_beats": beats }
    ]);
    document
}

pub(super) fn go() -> ControlWrite {
    ControlWrite::performed("piece", "go", true.into())
}

fn go_at(sample: u64) -> ControlWrite {
    ControlWrite {
        value: true.into(),
        ..at(sample, "piece", "go", 1.0)
    }
}

fn hand(module: &str, key: &str, value: f32) -> ControlWrite {
    ControlWrite::performed(module, key, value.into())
}

impl Both {
    /// Plays on by `samples`.
    pub(in crate::invention::piece_controls) fn play(&mut self, samples: u64) {
        for _ in 0..samples.div_ceil(8 * 64) {
            self.heard();
        }
    }

    /// What control `key` of `module` reads, live and offline alike.
    #[track_caller]
    pub(in crate::invention::piece_controls) fn reads(&self, module: &str, key: &str) -> f32 {
        let live = (self.live.0.get_control(module, key).unwrap())
            .as_number()
            .unwrap();
        let offline = self.offline.get_control(module, key).unwrap();
        let offline = offline.as_number().unwrap();
        assert!(
            (live - offline).abs() <= live.abs() * 1e-3,
            "{module}.{key} is {live} live and {offline} offline"
        );
        live
    }
}

/// With no beats, a direction sounds, sample for sample, as the same writes
/// made by hand at its sample, and reads `false` again.
#[test]
fn firing_sounds_as_the_same_writes_made_by_hand() {
    let changes = json!([
        by("osc", "frequency", -150.0),
        to("tone", "cutoff", 700),
        to("osc", "waveform", "sawtooth"),
        by("mix", "level.0", -9.0),
        by("clock", "beats_per_bar", 1.0),
    ]);
    let document = going(changes, 0.0);
    let (mut fired, mut wanted) = (Both::playing(&document), Both::playing(&document));
    fired.write(&[go_at(300)]);
    wanted.write(&[
        at(300, "osc", "frequency", 250.0),
        at(300, "tone", "cutoff", 700.0),
        ControlWrite {
            value: "sawtooth".into(),
            ..at(300, "osc", "waveform", 0.0)
        },
        at(300, "mix", "level.0", 0.0),
    ]);
    let (heard, by_hand) = (fired.heard(), wanted.heard());
    assert!(heard == by_hand, "it sounds otherwise");
    assert_eq!(fired.reads("clock", "beats_per_bar"), 5.0);
    let stands = fired.live.0.get_control("piece", "go").unwrap();
    assert_eq!(stands, false.into());
    // A write of `false` does nothing.
    fired.write(&[ControlWrite::performed("piece", "go", false.into())]);
    fired.heard();
    assert_eq!(fired.reads("osc", "frequency"), 250.0);
}

/// Numbers go in a straight line and land on the beat; what is no number
/// changes at once.
#[test]
fn a_glide_is_straight_and_lands_on_its_beat() {
    let changes = json!([
        to("osc", "frequency", 800),
        by("clock", "beats_per_bar", 4.0),
        to("tone", "bypass", true),
    ]);
    let both = Both::playing(&going(changes, 2.0));
    let (running, pump) = &both.live;
    let read = |module, key| {
        let value = running.get_control(module, key).unwrap();
        value.as_number().unwrap()
    };
    let sample = pump.render(5).len() as u64 + 32;
    running.write_controls(&[go_at(sample)]);
    pump.render(2);
    assert_eq!(running.get_control("tone", "bypass").unwrap(), true.into());
    let mut at = sample + 32 + 64;
    while at + 64 < sample + 2 * BEAT {
        pump.render(1);
        // As the last block played, its first sample's.
        let gone = (at - sample) as f32 / (2 * BEAT) as f32;
        let wanted = 400.0 + 400.0 * gone;
        let found = read("osc", "frequency");
        assert!((found - wanted).abs() < 0.1, "{at}: {found}, not {wanted}");
        assert_eq!(read("clock", "beats_per_bar"), (4.0 + 4.0 * gone).round());
        at += 64;
    }
    assert!(read("osc", "frequency") < 800.0);
    pump.render(1);
    assert_eq!(read("osc", "frequency"), 800.0);
    assert_eq!(read("clock", "beats_per_bar"), 8.0);
}

/// A glide of the tempo itself lands on the beat it is to, and the others
/// with it.
#[test]
fn a_glide_of_the_tempo_arrives() {
    let changes = json!([by("clock", "bpm", -100.0), to("tone", "cutoff", 600)]);
    let mut both = Both::playing(&going(changes, 4.0));
    both.write(&[go()]);
    both.play(4 * BEAT);
    assert!(both.reads("clock", "bpm") > 200.0);
    both.play(BEAT);
    assert_eq!(both.reads("clock", "bpm"), 200.0);
    assert_eq!(both.reads("tone", "cutoff"), 600.0);
}

/// Firing again, in a glide or after it, moves on from where the first was
/// to end, and both stop at the end of the range.
#[test]
fn twice_in_a_glide_ends_where_twice_in_a_row_does() {
    let changes = json!([by("osc", "frequency", 100.0), by("mix", "level.0", -0.3)]);
    for (beats, wait) in [
        (0.0, 0),
        (0.0, BEAT),
        (2.0, 0),
        (2.0, BEAT),
        (2.0, 3 * BEAT),
    ] {
        let mut both = Both::playing(&going(changes.clone(), beats));
        both.write(&[go()]);
        both.play(wait);
        both.write(&[go()]);
        both.play(3 * BEAT);
        assert_eq!(both.reads("osc", "frequency"), 600.0, "{beats}, {wait}");
        assert_eq!(both.reads("mix", "level.0"), 0.0, "{beats}, {wait}");
    }
}

/// A hand on a gliding setting keeps it, and the rest glide on. Firing again
/// counts from the hand.
#[test]
fn a_hand_in_a_glide_wins_and_the_rest_glide_on() {
    let changes = json!([by("osc", "frequency", 100.0), to("tone", "cutoff", 600)]);
    for wait in [1, BEAT] {
        let mut both = Both::playing(&going(changes.clone(), 2.0));
        both.write(&[go()]);
        both.play(wait);
        both.write(&[hand("osc", "frequency", 250.0)]);
        both.play(3 * BEAT);
        assert_eq!(both.reads("osc", "frequency"), 250.0, "after {wait}");
        assert_eq!(both.reads("tone", "cutoff"), 600.0, "after {wait}");
        both.write(&[go()]);
        both.play(3 * BEAT);
        assert_eq!(both.reads("osc", "frequency"), 350.0, "after {wait}");
    }
}

/// What a glide lands on is read from its first sample to its last, whether
/// it was named, counted or picked, and a hand's value once one stops it.
#[test]
fn where_a_glide_is_heading_is_what_it_lands_on() {
    let changes = json!([
        by("osc", "frequency", 100.0),
        between("tone", "cutoff", 300.0, 900.0),
        to("piece", "intensity", 1),
    ]);
    let changes = |own: bool| match own {
        true => json!([changes[2]]),
        false => json!([changes[0], changes[1]]),
    };
    for (own, settings) in [
        (false, [("osc", "frequency"), ("tone", "cutoff")]),
        (true, [("piece", "intensity"), ("osc", "frequency")]),
    ] {
        let mut both = Both::playing(&going(changes(own), 2.0));
        let heading = |both: &Both| {
            settings.map(|(module, key)| {
                let heading = both.offline.control_heading(module, key).unwrap();
                heading.as_number().unwrap()
            })
        };
        let stood = settings.map(|(module, key)| both.reads(module, key));
        assert_eq!(heading(&both), stood, "nothing glides yet");
        both.write(&[go(), go()]);
        let lands = heading(&both);
        assert_ne!(lands, stood);
        both.play(BEAT);
        assert_eq!(heading(&both), lands);
        both.write(&[hand("osc", "frequency", 250.0)]);
        both.play(3 * BEAT);
        for ((module, key), lands) in settings.into_iter().zip(lands) {
            let lands = if key == "frequency" { 250.0 } else { lands };
            let landed = both.offline.get_control(module, key).unwrap();
            assert_eq!(landed, lands.into(), "{module}.{key}");
            assert_eq!(both.offline.control_heading(module, key).unwrap(), landed);
        }
    }
    let both = Both::playing(&going(changes(false), 2.0));
    let choice = both.offline.control_heading("tone", "filter_type");
    assert_eq!(
        choice.unwrap(),
        both.offline.get_control("tone", "filter_type").unwrap()
    );
    assert!(both.offline.control_heading("tone", "nothing").is_err());
}

/// While the piece is paused every write applies at the sample it holds: the
/// order they are made in still stands.
#[test]
fn a_hand_wins_while_the_piece_is_paused() {
    let both = Both::playing(&going(json!([by("osc", "frequency", 100.0)]), 2.0));
    let (running, pump) = &both.live;
    pump.render(8);
    running.pause();
    pump.render(64);
    for write in [go(), go(), hand("osc", "frequency", 250.0), go()] {
        running.write_controls(&[write]);
        pump.render(1);
    }
    running.resume();
    pump.render(3 * BEAT as usize / 64);
    let frequency = running.get_control("osc", "frequency").unwrap();
    assert_eq!(frequency, 350.0.into());
}

/// A control of the piece's own takes its settings along, at once or in a
/// glide; a hand on one of them keeps that one, and a hand on the control
/// keeps them all.
#[test]
fn a_control_of_the_piece_takes_its_settings_along() {
    for beats in [0.0, 2.0] {
        let changes = json!([by("piece", "intensity", 0.5)]);
        let mut both = Both::playing(&going(changes, beats));
        both.turn("piece", "intensity", 0.25);
        both.write(&[go()]);
        both.play(BEAT);
        if beats > 0.0 {
            let turned = both.reads("piece", "intensity");
            assert!((0.45..0.55).contains(&turned), "{turned}");
            let pitch = both.reads("osc", "frequency");
            assert!((pitch - 200.0 - 800.0 * turned).abs() < 0.1, "{pitch}");
        }
        both.play(2 * BEAT);
        both.stands(0.75, 800.0, 0.375);
    }
    let changes = json!([to("piece", "intensity", 1)]);
    let mut both = Both::playing(&going(changes, 2.0));
    both.write(&[go()]);
    both.play(BEAT);
    both.write(&[hand("osc", "frequency", 250.0)]);
    both.play(2 * BEAT);
    both.stands(1.0, 250.0, 0.25);
    both.write(&[hand("piece", "intensity", 0.0), go()]);
    both.play(BEAT);
    both.write(&[hand("piece", "intensity", 0.5)]);
    both.play(2 * BEAT);
    both.stands(0.5, 600.0, 0.5);
}

/// What a direction picks is in its range, another each time, whole where
/// the setting is, and the same under the same seed.
#[test]
fn what_it_picks_repeats_under_a_seed() {
    let changes = json!([
        between("osc", "frequency", 300.0, 900.0),
        between("clock", "beats_per_bar", 2.0, 9.0),
    ]);
    let document = going(changes, 0.0).to_string();
    let picked = |seed: u64| {
        let mut engine = RenderEngine::new(48_000);
        engine.set_seed(Some(seed));
        engine
            .load_invention(Invention::from_json(&document).unwrap())
            .unwrap();
        let mut picks = Vec::new();
        for _ in 0..6 {
            engine.write_controls(&[go()]).unwrap();
            engine.render_interleaved(&mut [0.0; 256]).unwrap();
            for (module, key) in [("osc", "frequency"), ("clock", "beats_per_bar")] {
                let value = engine.get_control(module, key).unwrap();
                picks.push(value.as_number().unwrap());
            }
        }
        picks
    };
    let picks = picked(7);
    assert_eq!(picks, picked(7));
    assert_ne!(picks, picked(8));
    for pick in picks.chunks(2) {
        assert!((300.0..=900.0).contains(&pick[0]), "{picks:?}");
        assert!((2.0..=9.0).contains(&pick[1]) && pick[1].fract() == 0.0);
    }
    assert!(picks.chunks(2).any(|pick| pick[0] != picks[0]), "{picks:?}");
}

/// A glide sounds as a hand writing its value each block does, so it adds
/// no step of its own.
#[test]
fn a_glide_sounds_as_a_hand_turning_it() {
    let changes = json!([to("osc", "frequency", 900), to("mix", "level.0", 0.9)]);
    let document = going(changes, 1.0);
    let (glides, turned) = (Both::playing(&document), Both::playing(&document));
    let settings = [("osc", "frequency"), ("mix", "level.0")];
    glides.live.0.write_controls(&[go()]);
    // The last block lands a sample before its end.
    for block in 0..BEAT / 64 - 1 {
        let heard = glides.live.1.render(1);
        let writes = settings.map(|(module, key)| {
            let value = glides.live.0.get_control(module, key).unwrap();
            ControlWrite::performed(module, key, value)
        });
        turned.live.0.write_controls(&writes);
        assert!(heard == turned.live.1.render(1), "block {block}");
    }
}

/// A change to the graph in a glide leaves it gliding, and the direction
/// changing the same settings; one that takes a setting away leaves the
/// others.
#[test]
fn a_change_to_the_graph_leaves_it_gliding() {
    let changes = json!([by("osc", "frequency", 100.0), to("tone", "cutoff", 600)]);
    let mut both = Both::playing(&going(changes, 2.0));
    both.write(&[go()]);
    both.play(BEAT);
    both.live.0.remove_module("spare").unwrap();
    both.offline.remove_module("spare").unwrap();
    both.play(2 * BEAT);
    assert_eq!(both.reads("osc", "frequency"), 500.0);
    assert_eq!(both.reads("tone", "cutoff"), 600.0);
    both.live.0.remove_module("tone").unwrap();
    both.offline.remove_module("tone").unwrap();
    both.write(&[go()]);
    both.play(3 * BEAT);
    assert_eq!(both.reads("osc", "frequency"), 600.0);
    // With no clock left it goes straight there, from then on.
    both.live.0.remove_module("clock").unwrap();
    both.offline.remove_module("clock").unwrap();
    both.heard();
    both.write(&[go()]);
    both.heard();
    assert_eq!(both.reads("osc", "frequency"), 700.0);
    both.live
        .0
        .add_module("clock", "clock", &json!({}))
        .unwrap();
    both.offline
        .add_module("clock", "clock", &json!({}))
        .unwrap();
    assert_eq!(
        both.live.0.document().unwrap().directions[0].over_beats,
        None
    );
    both.write(&[go()]);
    both.heard();
    assert_eq!(both.reads("osc", "frequency"), 800.0);
}

/// However many directions there are, each is told from the settings it
/// changes, whose places in their modules may be its own in the list.
#[test]
fn many_directions_and_a_control_play_side_by_side() {
    let mut document = going(json!([to("osc", "frequency", 250)]), 0.0);
    let listed = document["directions"].as_array_mut().unwrap();
    for n in 1..7 {
        let changes = json!([to("osc", "frequency", 250 + n)]);
        listed.push(json!({ "control": format!("go{n}"), "label": "Go", "means": "Goes.", "changes": changes }));
    }
    let mut both = Both::playing(&document);
    both.turn("piece", "intensity", 1.0);
    both.stands(1.0, 1000.0, 0.25);
    for n in 1..7 {
        both.write(&[ControlWrite::performed(
            "piece",
            format!("go{n}"),
            true.into(),
        )]);
        both.heard();
        assert_eq!(both.reads("osc", "frequency"), (250 + n) as f32);
    }
}

/// One that plays a note is dropped while the piece is paused, as the note
/// itself would be; any other changes what sounds once it resumes.
#[test]
fn a_direction_that_plays_a_note_waits_for_no_pause() {
    let mut document = going(json!([to("keys", "note_on", 60)]), 0.0);
    let soft = json!([to("osc", "frequency", 250)]);
    document["directions"][0]["changes"] = soft;
    let keys = json!({ "id": "keys", "type": "sample_instrument" });
    document["modules"].as_array_mut().unwrap().push(keys);
    let (running, pump) = &Both::playing(&document).live;
    running.pause();
    pump.render(64);
    let refused = running.write_controls(&[go()]).controls;
    let refused = format!("{refused:?}");
    assert!(refused.contains("paused"), "{refused}");
    let words = ControlWrite::performed("piece", "words", true.into());
    running.write_controls(&[words]);
    pump.render(1);
    let frequency = running.get_control("osc", "frequency").unwrap();
    assert_eq!(frequency, 250.0.into());
}

/// The audio thread fires a direction and glides its settings without
/// allocating or freeing, however many there are.
#[test]
fn firing_allocates_and_frees_nothing_on_the_audio_thread() {
    let changes = json!([
        by("piece", "intensity", 0.5),
        between("tone", "cutoff", 300.0, 900.0),
        by("clock", "bpm", -50.0),
        to("tone", "bypass", true),
    ]);
    let both = Both::playing(&going(changes, 0.02));
    let (running, pump) = &both.live;
    let sample = pump.render(8).len() as u64 + 100;
    running.write_controls(&[hand("osc", "frequency", 300.0), go(), go_at(sample)]);
    for _ in 0..8 {
        let ((), allocs, frees) = allocator_events(|| pump.block());
        assert_eq!((allocs, frees), (0, 0));
    }
}

#[path = "direction_state_tests.rs"]
mod state;
