//! A piece's own controls as they play, live and offline: what a write to
//! one moves, at which sample, and that a change to the graph leaves it
//! moving the same settings.

use serde_json::{json, Value};

use crate::alloc_counter::allocator_events;
use crate::invention::manual_backend::{start_pumped, Pump};
use crate::invention::orchestration::OrchestrationRuntime;
use crate::rpc::{ControlTiming, ControlWhen, RequestSource};
use crate::{ControlWrite, Invention, RenderEngine, RunningInvention};

pub(super) fn setting(module: &str, control: &str, min: f64, max: f64) -> Value {
    let target = json!({ "min": min, "max": max });
    json!({ "module": module, "control": control, "target_range": target })
}

/// `intensity`, which raises a pitch and lowers a level, standing where its
/// pitch puts it unless `value` says.
pub(super) fn intensity(value: Option<f64>) -> Value {
    let moves = [
        setting("osc", "frequency", 200.0, 1000.0),
        setting("mix", "level.0", 0.75, 0.25),
    ];
    let mut entry = json!({ "control": "intensity", "label": "Intensity", "moves": moves });
    if let Some(value) = value {
        entry["value"] = json!(value);
    }
    entry
}

/// A sine through a mixer, starting at 400 Hz and half level, with `shown`.
pub(super) fn piece(shown: Value) -> Value {
    let wire = |from: &str, from_port: &str, to: &str, to_port: &str| json!({ "from": from, "from_port": from_port, "to": to, "to_port": to_port });
    json!({
        "version": "1.0.0",
        "modules": [
            { "id": "spare", "type": "lfo" },
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 400.0 } },
            { "id": "mix", "type": "mixer", "config": { "levels": [0.5] } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            wire("osc", "audio", "mix", "audio.0"),
            wire("mix", "audio_left", "dac", "audio")
        ],
        "shown_controls": shown
    })
}

/// One piece playing live and rendering offline, held to the same readings.
pub(super) struct Both {
    pub(super) live: (RunningInvention, Pump),
    pub(super) offline: RenderEngine,
}

impl Both {
    pub(super) fn playing(document: &Value) -> Self {
        let read = || Invention::from_json(&document.to_string()).unwrap();
        let mut offline = RenderEngine::new(48_000);
        offline.load_invention(read()).unwrap();
        Self {
            live: start_pumped(read()),
            offline,
        }
    }

    /// The left channel of the next eight blocks, live, then offline.
    pub(super) fn heard(&mut self) -> [Vec<f32>; 2] {
        let live = self.live.1.render(8);
        let mut offline = vec![0.0; live.len() * 2];
        self.offline.render_interleaved(&mut offline).unwrap();
        [live, offline.into_iter().step_by(2).collect()]
    }

    pub(super) fn write(&self, writes: &[ControlWrite]) {
        let acks = self.live.0.write_controls(writes);
        assert!(acks.error.is_none(), "{:?}", acks.error);
        self.offline.write_controls(writes).unwrap();
    }

    /// Performs one value and plays it.
    pub(super) fn turn(&mut self, module: &str, key: &str, value: f32) {
        self.write(&[ControlWrite::performed(module, key, value.into())]);
        self.heard();
    }

    #[track_caller]
    pub(super) fn stands(&self, intensity: f32, frequency: f32, level: f32) {
        let wanted = [
            ("piece", "intensity", intensity),
            ("osc", "frequency", frequency),
            ("mix", "level.0", level),
        ];
        for (module, key, wanted) in wanted {
            let live = self.live.0.get_control(module, key).unwrap();
            let offline = self.offline.get_control(module, key).unwrap();
            for (how, found) in [("live", live), ("offline", offline)] {
                let found = found.as_number().unwrap();
                let off = (found - wanted).abs();
                assert!(off < 1e-3, "{how} {module}.{key}: {found}, not {wanted}");
            }
        }
    }
}

/// A write timed at `sample`.
pub(super) fn at(sample: u64, module: &str, key: &str, value: f32) -> ControlWrite {
    let when = Some(ControlWhen::AtSample { sample });
    ControlWrite {
        timing: ControlTiming { when, ttl_ms: None },
        ..ControlWrite::performed(module, key, value.into())
    }
}

/// Loading moves nothing, and a control with no value stands where its
/// first setting puts it. A hand on a setting holds until the control next
/// moves, and never moves the control.
#[test]
fn a_control_moves_all_its_settings_and_a_hand_holds_until_it_next_moves() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    both.heard();
    both.stands(0.25, 400.0, 0.5);
    for (value, frequency, level) in [(0.0, 200.0, 0.75), (1.0, 1000.0, 0.25), (0.5, 600.0, 0.5)] {
        both.turn("piece", "intensity", value);
        both.stands(value, frequency, level);
    }
    both.turn("osc", "frequency", 300.0);
    both.stands(0.5, 300.0, 0.5);
    both.turn("piece", "intensity", 0.75);
    both.stands(0.75, 800.0, 0.375);
    // Past its end, it is held at it.
    both.turn("piece", "intensity", 3.0);
    both.stands(1.0, 1000.0, 0.25);
}

#[test]
fn a_declared_value_moves_nothing_as_the_piece_loads() {
    let mut both = Both::playing(&piece(json!([intensity(Some(1.0))])));
    both.heard();
    both.stands(1.0, 400.0, 0.5);
    // What it adds is no module of the piece.
    let listed = both.live.0.list_modules();
    assert_eq!(listed.len(), 4, "{listed:?}");
}

/// Writes to the control sound, sample for sample, as the same writes made
/// to each setting: on the sample they are timed for within a block, and
/// against a setting's own write there, whichever ranks above. One that
/// ranks above it refuses the whole move, as for a development's control.
#[test]
fn a_write_moves_every_setting_at_its_own_sample() {
    let ranked = |priority: i16, write: ControlWrite| ControlWrite {
        priority: Some(priority),
        source: Some(RequestSource::Agent),
        ..write
    };
    let by_hand = |sample: u64, value: f32| {
        [
            at(sample, "osc", "frequency", 200.0 + 800.0 * value),
            at(sample, "mix", "level.0", 0.75 - 0.5 * value),
        ]
    };
    let above = ranked(2, at(300, "osc", "frequency", 250.0));
    let below = ranked(-2, at(300, "osc", "frequency", 250.0));
    let one = |value: f32| at(300, "piece", "intensity", value);
    let cases = [
        (vec![one(0.75)], by_hand(300, 0.75).to_vec()),
        (
            vec![at(77, "piece", "intensity", 0.0), one(1.0)],
            [by_hand(77, 0.0), by_hand(300, 1.0)].concat(),
        ),
        (vec![above.clone(), one(0.75)], vec![above]),
        (vec![one(0.75), below], by_hand(300, 0.75).to_vec()),
    ];
    let document = piece(json!([intensity(None)]));
    for (n, (own, each)) in cases.into_iter().enumerate() {
        let (mut moved, mut wanted) = (Both::playing(&document), Both::playing(&document));
        moved.write(&own);
        wanted.write(&each);
        assert!(moved.heard() == wanted.heard(), "case {n} sounds otherwise");
    }
}

/// Modules added, removed and rebuilt around its settings leave the control
/// where it stands and moving them, with what waits on it.
#[test]
fn a_change_to_the_graph_leaves_it_moving_its_settings() {
    let mut both = Both::playing(&piece(json!([intensity(None)])));
    both.turn("piece", "intensity", 1.0);
    let played = both.heard()[0].len() as u64 * 2;
    let sample = played + 300;
    both.write(&[at(sample, "piece", "intensity", 0.5)]);
    both.live.0.remove_module("spare").unwrap();
    both.offline.remove_module("spare").unwrap();
    both.stands(1.0, 1000.0, 0.25);
    both.heard();
    both.stands(0.5, 600.0, 0.5);

    let level = json!({ "levels": [1.0] });
    both.live.0.add_module("mix", "mixer", &level).unwrap();
    both.offline.add_module("mix", "mixer", &level).unwrap();
    both.heard();
    both.stands(0.5, 600.0, 1.0);
    both.turn("piece", "intensity", 0.75);
    both.stands(0.75, 800.0, 0.375);
}

/// The audio thread moves the settings without allocating or freeing.
#[test]
fn moving_a_control_allocates_and_frees_nothing_on_the_audio_thread() {
    let both = Both::playing(&piece(json!([intensity(None)])));
    let (running, pump) = &both.live;
    let sample = pump.render(8).len() as u64 + 100;
    let hand = ControlWrite::performed("osc", "frequency", 300.0.into());
    let now = ControlWrite::performed("piece", "intensity", 0.75.into());
    let acks = running.write_controls(&[hand, now, at(sample, "piece", "intensity", 0.0)]);
    assert!(acks.error.is_none());
    for _ in 0..4 {
        let ((), allocs, frees) = allocator_events(|| pump.block());
        assert_eq!((allocs, frees), (0, 0));
    }
    both.live.0.announce_applied();
    let frequency = running.get_control("osc", "frequency").unwrap();
    assert_eq!(frequency, 200.0.into());
}

/// The largest step between neighboring samples over a 20-second sweep of
/// one control of `document`, in 1000 writes.
fn largest_step(document: &Value, module: &str, key: &str, (from, to): (f32, f32)) -> f32 {
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&document.to_string()).unwrap();
    let mut heard = Vec::new();
    for n in 0..=1000 {
        let value = from + (to - from) * n as f32 / 1000.0;
        let write = ControlWrite::performed(module, key, value.into());
        engine.write_controls(&[write]).unwrap();
        let mut block = vec![0.0; 2 * 960];
        engine.render_interleaved(&mut block).unwrap();
        heard.extend(block.into_iter().step_by(2));
    }
    let steps = heard.windows(2).map(|pair| (pair[1] - pair[0]).abs());
    steps.fold(0.0, f32::max)
}

/// Sweeping the control makes no step in the sound larger than sweeping one
/// of its settings alone does. Each starts from where the control's start
/// puts the settings, as a wave's own edges are as steep as its level.
#[test]
fn a_sweep_steps_no_harder_than_a_sweep_of_one_setting() {
    for waveform in ["sine", "sawtooth"] {
        let mut document = piece(json!([intensity(Some(0.0))]));
        document["modules"][1]["config"] = json!({ "waveform": waveform, "frequency": 200.0 });
        document["modules"][2]["config"] = json!({ "levels": [0.75] });
        let together = largest_step(&document, "piece", "intensity", (0.0, 1.0));
        let pitch = largest_step(&document, "osc", "frequency", (200.0, 1000.0));
        let level = largest_step(&document, "mix", "level.0", (0.75, 0.25));
        assert!(together <= pitch.max(level), "{waveform}: {together}");
    }
}
