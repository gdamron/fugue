//! The `memory` module in whole documents, rendered offline and played live:
//! what it holds in a loop, by name, and through edits.

use fugue::rpc::{ControlTiming, ControlWhen};
use fugue::{ControlValue, ControlWrite, ControlWriteIntent};
use serde_json::{json, Value};

#[path = "support/document.rs"]
mod doc_parts;
#[path = "support/either_way.rs"]
mod either_way;

use doc_parts::wire;
use either_way::{parse, Mode, Rig, BLOCK, MODES, RATE};

/// Frames between a sixteenth's gates at 300 beats a minute.
const STEP: usize = 2400;

fn module(id: &str, kind: &str, config: Value) -> Value {
    json!({ "id": id, "type": kind, "config": config })
}

fn piece(modules: Vec<Value>, wires: &[(&str, &str)]) -> Value {
    let connections: Vec<Value> = wires.iter().map(|(from, to)| wire(from, to)).collect();
    json!({ "version": "1.0.0", "modules": modules, "connections": connections })
}

fn clock() -> Value {
    module("clock", "clock", json!({ "bpm": 300 }))
}

fn dac() -> Value {
    module("dac", "dac", json!({ "soft_clip": false }))
}

fn adds_one() -> Value {
    module("next", "curve", json!({ "points": [[0, 1], [4096, 4097]] }))
}

/// Every order of three modules.
fn orders(modules: [Value; 3]) -> Vec<Vec<Value>> {
    let [a, b, c] = [0, 1, 2].map(|i| modules[i].clone());
    [
        [&a, &b, &c],
        [&a, &c, &b],
        [&b, &a, &c],
        [&b, &c, &a],
        [&c, &a, &b],
        [&c, &b, &a],
    ]
    .map(|order| order.map(Value::clone).to_vec())
    .to_vec()
}

const COUNTS: &[(&str, &str)] = &[
    ("clock.beat_x4", "m.store"),
    ("m.stored", "next.value"),
    ("next.value", "m.value"),
];

/// What `m.stored` reads once the clock's gate has risen `rises` times: the
/// first of them on the first sample.
fn after(rig: &mut Rig, rises: usize) -> f32 {
    rig.interleaved((rises * STEP - STEP / 2).next_multiple_of(BLOCK));
    rig.get("m", "stored")
}

#[test]
fn a_counter_counts_every_beat_from_its_start_in_any_order() {
    for mode in MODES {
        for start in [0.0, 10.0] {
            let counter = module("m", "memory", json!({ "start_value": start }));
            for modules in orders([clock(), counter, adds_one()]) {
                let doc = piece(modules, COUNTS);
                let mut rig = Rig::start(mode, &doc);
                assert_eq!(after(&mut rig, 1), start + 1.0, "{mode:?} {doc}");
                assert_eq!(after(&mut rig, 5), start + 6.0, "{mode:?} {doc}");
            }
        }
    }
}

#[test]
fn a_thousand_beats_count_a_thousand_and_a_swap_toggles() {
    let counter = module("m", "memory", json!({}));
    let mut rig = Rig::start(
        Mode::Offline,
        &piece(vec![clock(), counter.clone(), adds_one()], COUNTS),
    );
    assert_eq!(after(&mut rig, 1000), 1000.0);

    let swaps = module("next", "curve", json!({ "points": [[0, 1], [1, 0]] }));
    let mut rig = Rig::start(Mode::Offline, &piece(vec![clock(), counter, swaps], COUNTS));
    let read: Vec<f32> = (0..4)
        .map(|step| {
            // Once a step, always half a step past a rise.
            if step == 0 {
                after(&mut rig, 1)
            } else {
                rig.interleaved(STEP.next_multiple_of(BLOCK));
                rig.get("m", "stored")
            }
        })
        .collect();
    assert_eq!(read, [1.0, 0.0, 1.0, 0.0]);
}

/// Two memories, each remembering what the other holds.
#[test]
fn two_memories_in_a_loop_swap_what_they_hold() {
    let held = |id: &str, start: i32| module(id, "memory", json!({ "start_value": start }));
    let swap = [
        ("clock.beat_x4", "m.store"),
        ("clock.beat_x4", "other.store"),
        ("m.stored", "other.value"),
        ("other.stored", "m.value"),
    ];
    for modules in orders([clock(), held("m", 3), held("other", 8)]) {
        let doc = piece(modules, &swap);
        for mode in MODES {
            let mut rig = Rig::start(mode, &doc);
            for (m, other) in [(8.0, 3.0), (3.0, 8.0)] {
                rig.interleaved(STEP.next_multiple_of(BLOCK) - BLOCK);
                assert_eq!(
                    [rig.get("m", "stored"), rig.get("other", "stored")],
                    [m, other]
                );
            }
        }
    }
}

#[test]
fn a_loop_closed_while_it_plays_counts_on_from_what_is_held() {
    let start = module("m", "memory", json!({ "start_value": 5 }));
    for modules in orders([clock(), start, adds_one()]) {
        let doc = piece(modules, &COUNTS[1..]);
        for mode in MODES {
            let mut rig = Rig::start(mode, &doc);
            rig.disconnect("next", "value", "m", "value");
            fire(&rig, "m", "store", None);
            rig.interleaved(BLOCK);
            assert_eq!(rig.get("m", "stored"), 1.0, "{mode:?}: with the loop open");
            rig.connect("next", "value", "m", "value");
            for count in [2.0, 3.0] {
                fire(&rig, "m", "store", None);
                rig.interleaved(BLOCK);
                assert_eq!(rig.get("m", "stored"), count, "{mode:?} {doc}");
            }
        }
    }
}

/// A memory exposing its ports and controls under names of its own.
fn kept(modules: Vec<Value>, wires: &[(&str, &str)], inputs: &[&str]) -> Value {
    let mut definition = piece(modules, wires);
    definition["inputs"] = inputs
        .iter()
        .map(|name| json!({ "name": name, "to": "held", "to_port": name }))
        .collect();
    definition["outputs"] = json!([{ "name": "kept", "from": "held", "from_port": "stored" }]);
    definition["controls"] = json!([
        { "name": "keep", "module": "held", "control": "store" },
        { "name": "forget", "module": "held", "control": "reset" },
        { "name": "stored", "module": "held", "control": "stored" }
    ]);
    json!([{ "name": "keeper", "definition": definition }])
}

/// A counter with its loop inside a development, and one whose loop leaves a
/// development and comes back.
#[test]
fn a_counter_counts_inside_a_development_and_around_one() {
    let held = || module("held", "memory", json!({ "start_value": 10 }));
    let round = &[("held.stored", "next.value"), ("next.value", "held.value")];
    let keeper = module("m", "keeper", json!({}));
    for mode in MODES {
        for inner in [vec![held(), adds_one()], vec![adds_one(), held()]] {
            let mut doc = piece(vec![clock(), keeper.clone()], &COUNTS[..1]);
            doc["developments"] = kept(inner, round, &["store"]);
            assert_eq!(
                after(&mut Rig::start(mode, &doc), 5),
                15.0,
                "{mode:?} inside"
            );
        }
        for modules in orders([clock(), keeper.clone(), adds_one()]) {
            let mut doc = piece(modules, &[COUNTS[0], ("m.kept", "next.value"), COUNTS[2]]);
            doc["developments"] = kept(vec![held()], &[], &["store", "value"]);
            assert_eq!(
                after(&mut Rig::start(mode, &doc), 5),
                15.0,
                "{mode:?} around: {doc}"
            );
        }
    }
}

#[test]
fn two_copies_of_a_development_each_keep_their_own() {
    let mut doc = piece(
        vec![
            module("a", "keeper", json!({})),
            module("b", "keeper", json!({})),
        ],
        &[],
    );
    doc["developments"] = kept(vec![module("held", "memory", json!({}))], &[], &["store"]);
    for mode in MODES {
        let mut rig = Rig::start(mode, &doc);
        let mut fired = |id: &str, control: &str| {
            fire(&rig, id, control, None);
            rig.interleaved(BLOCK);
            [rig.get("a", "stored"), rig.get("b", "stored")]
        };
        assert_eq!(fired("a", "keep"), [1.0, 0.0], "{mode:?}");
        assert_eq!(fired("b", "keep"), [1.0, 1.0], "{mode:?}");
        assert_eq!(fired("a", "forget"), [0.0, 1.0], "{mode:?}");
    }
}

/// A loop hears what a memory holds, not what it held before an edit: one
/// kept as an edit closes a loop round it, and one built again beside a
/// module that is kept.
#[test]
fn a_loop_hears_what_is_held_on_the_first_sample_after_an_edit() {
    let held = |start: i32| module("held", "memory", json!({ "start_value": start }));
    let round = [("next.value", "held.value"), ("held.stored", "next.value")];
    let inside = |closed: bool| {
        let mut doc = piece(vec![module("m", "keeper", json!({}))], &[]);
        let wires = if closed { &round[..] } else { &round[..1] };
        doc["developments"] = kept(vec![held(5), adds_one()], wires, &[]);
        doc
    };
    let around = |start: i32| {
        let keeper = module("m", "keeper", json!({}));
        let wires = [("m.kept", "next.value"), ("next.value", "m.value")];
        let mut doc = piece(vec![keeper, adds_one()], &wires);
        let other = module("other", "vca", json!({}));
        doc["developments"] = kept(vec![held(start), other], &[], &["value"]);
        doc
    };
    let edits = [
        (inside(false), inside(true), 1.0),
        (around(0), around(100), 100.0),
    ];
    for mode in MODES {
        for (before, after, holds) in &edits {
            let mut rig = Rig::start(mode, before);
            fire(&rig, "m", "keep", None);
            rig.interleaved(BLOCK);
            reload(&mut rig, after);
            fire(&rig, "m", "keep", None);
            rig.interleaved(BLOCK);
            assert_eq!(rig.get("m", "stored"), holds + 1.0, "{mode:?} {after}");
        }
    }
}

#[test]
fn a_reset_and_a_store_taken_late_count_from_the_start_as_on_time() {
    let doc = piece(
        vec![module("m", "memory", json!({})), adds_one()],
        &COUNTS[1..],
    );
    for mode in MODES {
        for first in [10, 5 * BLOCK as u64 + 10] {
            let mut rig = Rig::start(mode, &doc);
            for _ in 0..5 {
                fire(&rig, "m", "store", None);
                rig.interleaved(BLOCK);
            }
            for (sample, event) in [(first, "reset"), (first + 20, "store")] {
                fire(&rig, "m", event, Some(ControlWhen::AtSample { sample }));
            }
            rig.interleaved(BLOCK);
            assert_eq!(rig.get("m", "stored"), 1.0, "{mode:?} from {first}");
        }
    }
}

fn reload(rig: &mut Rig, doc: &Value) {
    match rig {
        Rig::Offline(engine) => drop(engine.reload(parse(doc)).unwrap()),
        Rig::Live(running, _) => drop(running.reload(parse(doc)).unwrap()),
    }
}

/// Fires `module`'s event `control`, now or `when`.
fn fire(rig: &Rig, module: &str, control: &str, when: Option<ControlWhen>) {
    let write = ControlWrite {
        intent: ControlWriteIntent::Perform,
        timing: ControlTiming { when, ttl_ms: None },
        ..ControlWrite::new(module, control, ControlValue::Bool(true))
    };
    let error = match rig {
        Rig::Offline(engine) => engine.write_controls(&[write]).err().map(|e| e.message),
        Rig::Live(running, _) => running.write_controls(&[write]).error.map(|e| e.message),
    };
    assert_eq!(error, None);
}

/// A slow sine on `value`, heard beside what the memory made of it.
fn sampled(store: Option<&str>) -> Value {
    let slow = module(
        "sine",
        "oscillator",
        json!({ "frequency": 3, "waveform": "sine" }),
    );
    let memory = module("m", "memory", json!({ "start_value": 0.25 }));
    let mut wires = vec![
        ("sine.audio", "m.value"),
        ("m.stored", "dac.audio_left"),
        ("sine.audio", "dac.audio_right"),
    ];
    wires.extend(store.map(|gate| (gate, "m.store")));
    piece(vec![clock(), slow, memory, dac()], &wires)
}

/// A store takes the wire on the very sample it lands on, whether a gate or
/// a name fired it.
#[test]
fn a_store_takes_what_the_wire_carries_on_its_own_sample() {
    // Two bars of sixteen steps, less a block: the clock's rounding can put
    // a gate a sample early, so its own gates say where each rise is.
    let frames = 32 * STEP - BLOCK;
    let gates = piece(vec![clock(), dac()], &[("clock.beat_x4", "dac.audio_left")]);
    for mode in MODES {
        let gates = Rig::start(mode, &gates).render(frames);
        let before = [0.0].iter().chain(&gates);
        let rises: Vec<usize> = (gates.iter().zip(before).enumerate())
            .filter(|(_, (now, before))| **now > 0.5 && **before <= 0.5)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(rises.len(), 32, "{mode:?}");

        let heard = Rig::start(mode, &sampled(Some("clock.beat_x4"))).interleaved(frames);
        for (i, frame) in heard.chunks(2).enumerate() {
            let rise = rises.partition_point(|&rise| rise <= i) - 1;
            assert_eq!(frame[0], heard[rises[rise] * 2 + 1], "{mode:?}: frame {i}");
        }

        let mut rig = Rig::start(mode, &sampled(None));
        let mut heard = rig.interleaved(BLOCK);
        let next_bar = ControlWhen::NextBar {
            beats_per_bar: None,
            clock: None,
        };
        fire(&rig, "m", "store", Some(next_bar));
        heard.extend(rig.interleaved(frames - BLOCK));
        let bar = rises[16];
        for (i, frame) in heard.chunks(2).enumerate() {
            let expected = if i < bar { 0.25 } else { heard[bar * 2 + 1] };
            assert_eq!(frame[0], expected, "{mode:?}: frame {i}");
        }
    }
}

#[test]
fn edits_elsewhere_an_unchanged_reload_and_a_pause_leave_what_it_holds() {
    let doc = |level: f32| {
        let level = module("level", "vca", json!({ "level": level }));
        let memory = module("m", "memory", json!({ "start_value": 2 }));
        piece(
            vec![clock(), memory, level, dac()],
            &[("m.stored", "level.audio")],
        )
    };
    for mode in MODES {
        let mut rig = Rig::start(mode, &doc(0.5));
        let before = document(&rig);
        fire(&rig, "m", "store", None);
        rig.interleaved(BLOCK);
        assert_eq!(rig.get("m", "stored"), 1.0, "{mode:?}");
        assert_eq!(
            document(&rig),
            before,
            "{mode:?}: what it holds is not saved"
        );

        rig.connect("clock", "beat", "level", "level");
        rig.disconnect("m", "stored", "level", "audio");
        match &rig {
            Rig::Offline(engine) => engine.remove_module("level").unwrap(),
            Rig::Live(running, _) => running.remove_module("level").unwrap(),
        }
        rig.interleaved(BLOCK);
        assert_eq!(rig.get("m", "stored"), 1.0, "{mode:?}: edited around");

        reload(&mut rig, &doc(0.9));
        rig.interleaved(BLOCK);
        assert_eq!(rig.get("m", "stored"), 1.0, "{mode:?}: reloaded");

        for pause in [true, false] {
            match (&rig, pause) {
                (Rig::Offline(engine), true) => engine.pause(),
                (Rig::Offline(engine), false) => engine.resume(),
                (Rig::Live(running, _), true) => running.pause(),
                (Rig::Live(running, _), false) => running.resume(),
            }
            rig.interleaved(RATE as usize / 5 / BLOCK * BLOCK);
            assert_eq!(rig.get("m", "stored"), 1.0, "{mode:?}: paused {pause}");
        }
    }
}

#[test]
fn a_config_key_it_does_not_have_is_refused_by_name() {
    let doc = piece(vec![module("m", "memory", json!({ "initial": 1 }))], &[]);
    let error = fugue::RenderEngine::new(RATE).load_json(&doc.to_string());
    let error = error.expect_err("refused").to_string();
    assert!(error.contains("no key 'initial'"), "{error}");
}

/// The document as it would be saved.
fn document(rig: &Rig) -> Value {
    let document = match rig {
        Rig::Offline(engine) => engine.document(),
        Rig::Live(running, _) => running.document(),
    };
    serde_json::to_value(document.expect("has a document")).unwrap()
}
