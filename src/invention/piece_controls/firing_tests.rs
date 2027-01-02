//! A piece's directions as they play, live and offline: what firing one
//! changes and when, and that none of it is heard as more than the same
//! writes made by hand.

use serde_json::{json, Value};

use crate::alloc_counter::allocator_events;
use crate::invention::piece_controls::tests::{at, intensity, piece, Both};
use crate::{ControlWrite, Invention, RenderEngine};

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

/// Firing takes a control of the piece's own with its settings, and firing
/// again moves on from there, to the end of the range.
#[test]
fn a_control_of_the_piece_takes_its_settings_along() {
    let mut both = Both::playing(&going(json!([by("piece", "intensity", 0.5)]), 0.0));
    both.write(&[go()]);
    both.heard();
    both.stands(0.75, 800.0, 0.375);
    both.write(&[go()]);
    both.heard();
    both.stands(1.0, 1000.0, 0.25);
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

/// The audio thread fires a direction without allocating or freeing.
#[test]
fn firing_allocates_and_frees_nothing_on_the_audio_thread() {
    let changes = json!([
        by("piece", "intensity", 0.5),
        between("tone", "cutoff", 300.0, 900.0),
        by("clock", "bpm", -50.0),
        to("tone", "bypass", true),
    ]);
    let both = Both::playing(&going(changes, 0.0));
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
