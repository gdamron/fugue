//! Core modules on declared controls, live from the graph's start: writes
//! are requests the audio thread applies without allocating, read back once
//! applied as the module took them.

use super::requests::counted_block;
use super::*;
use crate::ControlValue;

const PATCH: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "osc", "type": "oscillator", "config": { "frequency": 440.0 } },
        { "id": "vca", "type": "vca", "config": { "level": 1.0 } },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "osc", "from_port": "audio", "to": "vca", "to_port": "audio" },
        { "from": "vca", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

/// Blocks enough for a level write's glide to land.
const GLIDE_BLOCKS: usize = 16;

#[test]
fn vca_writes_apply_on_the_audio_thread_and_read_back() {
    let mut rig = Rig::new(PATCH);
    rig.render(1);
    write(&rig, "vca", "level", 2.0.into());
    assert_eq!(read(&rig, "vca", "level"), 1.0.into(), "pending");
    write(&rig, "vca", "level", 0.25.into());

    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(read(&rig, "vca", "level"), 0.25.into());
    // The level glides there over the mixer's gain ramp.
    rig.render(GLIDE_BLOCKS);
    let peak = rig
        .render(4)
        .iter()
        .fold(0.0f32, |peak, v| peak.max(v.abs()));
    assert!(peak > 0.2 && peak < 0.2501, "{peak}");

    write(&rig, "vca", "level", (-1.0).into());
    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(
        read(&rig, "vca", "level"),
        0.0.into(),
        "as the vca clamped it"
    );
    rig.render(GLIDE_BLOCKS);
    assert!(rig.render(1).iter().all(|v| *v == 0.0));
}

#[test]
fn a_scheduled_vca_jump_past_its_range_reads_as_the_vca_will_hold_it() {
    let built = crate::ModuleRegistry::default()
        .build("vca", 48_000, &serde_json::json!({}))
        .unwrap();
    let level = built.control_surface.unwrap().automation("level").unwrap();
    level.write_number(2.0);
    // A ramp starting here starts from 1, as the old clamping setter left it.
    assert_eq!(level.current(), Some(1.0));
}

#[test]
fn oscillator_writes_apply_on_the_audio_thread_and_read_back() {
    let mut rig = Rig::new(PATCH);
    rig.render(1);
    write(&rig, "osc", "frequency", 12_000.0.into());
    write(&rig, "osc", "waveform", "square".into());
    write(&rig, "vca", "level", 2.0.into());
    assert_eq!(read(&rig, "osc", "waveform"), "sine".into(), "pending");

    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(read(&rig, "osc", "frequency"), 12_000.0.into());
    assert_eq!(read(&rig, "osc", "waveform"), "square".into());
    assert_eq!(
        read(&rig, "vca", "level"),
        1.0.into(),
        "as the vca clamped it"
    );
    let out = rig.render(1);
    assert!(
        out.iter().all(|v| v.abs() == 1.0),
        "a full-scale square: {out:?}"
    );

    write(&rig, "vca", "level", 0.5.into());
    assert_eq!(counted_block(&mut rig), (0, 0));
    // The write glides the level down from full scale.
    assert!(rig.render(1).iter().all(|v| v.abs() < 1.0));
    rig.render(GLIDE_BLOCKS);
    assert!(rig.render(1).iter().all(|v| v.abs() == 0.5));
}

#[test]
fn a_scheduler_ramps_an_oscillator_without_allocating() {
    let mut rig = Rig::new(PATCH);
    let schedule = serde_json::json!({ "schedule": [
        { "at_step": 0, "module": "osc", "control": "frequency", "value": 880.0, "ramp_steps": 4 }
    ]});
    let scheduler = rig.build("sched", "control_scheduler", schedule);
    rig.live
        .edit(|change| {
            change.upsert("sched", scheduler);
            Ok(())
        })
        .unwrap();
    rig.render(1);
    for gate in [1.0, 0.0, 1.0, 0.0] {
        rig.live.write_input("sched", "clock", gate).unwrap();
        assert_eq!(counted_block(&mut rig), (0, 0));
    }
    let ControlValue::Number(frequency) = read(&rig, "osc", "frequency") else {
        panic!("a number");
    };
    assert!(frequency > 440.0 && frequency < 880.0, "{frequency}");
}

#[test]
fn a_scheduled_oscillator_write_past_its_range_reads_as_it_will_hold_it() {
    let built = crate::ModuleRegistry::default()
        .build("oscillator", 48_000, &serde_json::json!({}))
        .unwrap();
    let surface = built.control_surface.unwrap();
    let depth = surface.automation("amplitude_mod_depth").unwrap();
    depth.write_number(2.0);
    assert_eq!(depth.current(), Some(1.0));
    let frequency = surface.automation("frequency").unwrap();
    frequency.write_number(-5.0);
    assert_eq!(frequency.current(), Some(0.0));
}

#[test]
fn a_write_before_the_oscillator_runs_reads_as_it_will_hold_it() {
    let built = crate::ModuleRegistry::default()
        .build("oscillator", 48_000, &serde_json::json!({}))
        .unwrap();
    let surface = built.control_surface.unwrap();
    surface
        .set_control("amplitude_mod_depth", 2.0.into())
        .unwrap();
    assert_eq!(
        surface.get_control("amplitude_mod_depth").unwrap(),
        1.0.into(),
        "clamped as the oscillator will apply it"
    );
}

#[test]
fn an_oscillator_takes_the_waveform_spellings_it_always_took() {
    let registry = crate::ModuleRegistry::default();
    for (spelled, read) in [
        ("saw", "sawtooth"),
        ("TRI", "triangle"),
        ("Square", "square"),
    ] {
        let config = serde_json::json!({ "waveform": spelled });
        let built = registry.build("oscillator", 48_000, &config).unwrap();
        let surface = built.control_surface.unwrap();
        assert_eq!(surface.get_control("waveform").unwrap(), read.into());
        surface.set_control("waveform", spelled.into()).unwrap();
    }
    let mut rig = Rig::new(PATCH);
    rig.render(1);
    write(&rig, "osc", "waveform", "saw".into());
    rig.render(1);
    assert_eq!(read(&rig, "osc", "waveform"), "sawtooth".into());
}

const ADSR_PATCH: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "adsr", "type": "adsr", "config": { "attack": 0.5, "sustain": 0.4 } },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "adsr", "from_port": "envelope", "to": "dac", "to_port": "audio" }
    ]
}"#;

#[test]
fn adsr_writes_apply_on_the_audio_thread_and_read_back() {
    let mut rig = Rig::new(ADSR_PATCH);
    rig.render(1);
    assert_eq!(read(&rig, "adsr", "attack"), 0.5.into(), "from config");
    assert_eq!(read(&rig, "adsr", "decay"), 0.1.into(), "its default");
    write(&rig, "adsr", "attack", 2.0.into());
    write(&rig, "adsr", "decay", (-1.0).into());
    write(&rig, "adsr", "sustain", 3.0.into());
    write(&rig, "adsr", "release", 0.75.into());
    assert_eq!(read(&rig, "adsr", "attack"), 0.5.into(), "pending");

    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(read(&rig, "adsr", "attack"), 2.0.into());
    assert_eq!(
        read(&rig, "adsr", "decay"),
        0.0.into(),
        "as the adsr clamped it"
    );
    assert_eq!(
        read(&rig, "adsr", "sustain"),
        1.0.into(),
        "as the adsr clamped it"
    );
    assert_eq!(read(&rig, "adsr", "release"), 0.75.into());
}

#[test]
fn a_scheduler_ramps_every_adsr_control_without_allocating() {
    let mut rig = Rig::new(ADSR_PATCH);
    let ramps: Vec<_> = [
        ("attack", 1.0),
        ("decay", 0.5),
        ("sustain", 0.8),
        ("release", 1.0),
    ]
    .iter()
    .map(|(control, to)| {
        serde_json::json!({
            "at_step": 0, "module": "adsr", "control": control, "value": to, "ramp_steps": 4
        })
    })
    .collect();
    let scheduler = rig.build(
        "sched",
        "control_scheduler",
        serde_json::json!({ "schedule": ramps }),
    );
    rig.live
        .edit(|change| {
            change.upsert("sched", scheduler);
            Ok(())
        })
        .unwrap();
    rig.render(1);
    for gate in [1.0, 0.0, 1.0, 0.0] {
        rig.live.write_input("sched", "clock", gate).unwrap();
        assert_eq!(counted_block(&mut rig), (0, 0));
    }
    for (control, was, to) in [
        ("attack", 0.5, 1.0),
        ("decay", 0.1, 0.5),
        ("sustain", 0.4, 0.8),
        ("release", 0.2, 1.0),
    ] {
        let ControlValue::Number(now) = read(&rig, "adsr", control) else {
            panic!("a number");
        };
        assert_ne!(now, was, "{control} moved");
        assert!(now >= was.min(to) && now <= was.max(to), "{control}: {now}");
    }
}

const LFO_PATCH: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "lfo", "type": "lfo", "config": { "rate": 2.0, "waveform": "tri" } },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "lfo", "from_port": "bipolar", "to": "dac", "to_port": "audio" }
    ]
}"#;

#[test]
fn lfo_writes_apply_on_the_audio_thread_and_read_back() {
    let mut rig = Rig::new(LFO_PATCH);
    rig.render(1);
    assert_eq!(read(&rig, "lfo", "rate"), 2.0.into(), "from config");
    assert_eq!(
        read(&rig, "lfo", "rate_mod_depth"),
        1.0.into(),
        "its default"
    );
    assert_eq!(read(&rig, "lfo", "waveform"), "triangle".into());
    write(&rig, "lfo", "rate", 500.0.into());
    write(&rig, "lfo", "rate_mod_depth", (-1.0).into());
    write(&rig, "lfo", "waveform", "SAW".into());
    assert_eq!(read(&rig, "lfo", "waveform"), "triangle".into(), "pending");

    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(
        read(&rig, "lfo", "rate"),
        100.0.into(),
        "as the lfo clamped it"
    );
    assert_eq!(read(&rig, "lfo", "rate_mod_depth"), 0.0.into());
    assert_eq!(read(&rig, "lfo", "waveform"), "sawtooth".into());
}

#[test]
fn a_scheduler_ramps_an_lfo_without_allocating() {
    let mut rig = Rig::new(LFO_PATCH);
    let schedule = serde_json::json!({ "schedule": [
        { "at_step": 0, "module": "lfo", "control": "rate", "value": 8.0, "ramp_steps": 4 },
        { "at_step": 0, "module": "lfo", "control": "rate_mod_depth", "value": 4.0, "ramp_steps": 4 }
    ]});
    let scheduler = rig.build("sched", "control_scheduler", schedule);
    rig.live
        .edit(|change| {
            change.upsert("sched", scheduler);
            Ok(())
        })
        .unwrap();
    rig.render(1);
    for gate in [1.0, 0.0, 1.0, 0.0] {
        rig.live.write_input("sched", "clock", gate).unwrap();
        assert_eq!(counted_block(&mut rig), (0, 0));
    }
    for (control, was, to) in [("rate", 2.0, 8.0), ("rate_mod_depth", 1.0, 4.0)] {
        let ControlValue::Number(now) = read(&rig, "lfo", control) else {
            panic!("a number");
        };
        assert!(now > was && now < to, "{control}: {now}");
    }
}

const FILTER_PATCH: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "osc", "type": "oscillator", "config": { "waveform": "sawtooth" } },
        { "id": "filter", "type": "filter", "config": { "filter_type": "hpf", "cutoff": 600.0 } },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "osc", "from_port": "audio", "to": "filter", "to_port": "audio" },
        { "from": "filter", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

#[test]
fn filter_writes_apply_on_the_audio_thread_and_read_back() {
    let mut rig = Rig::new(FILTER_PATCH);
    rig.render(1);
    assert_eq!(read(&rig, "filter", "cutoff"), 600.0.into(), "from config");
    assert_eq!(read(&rig, "filter", "resonance"), 0.0.into(), "its default");
    assert_eq!(read(&rig, "filter", "cutoff_mod_depth"), 5000.0.into());
    assert_eq!(read(&rig, "filter", "filter_type"), "highpass".into());
    write(&rig, "filter", "cutoff", 5.0.into());
    write(&rig, "filter", "resonance", 2.0.into());
    write(&rig, "filter", "cutoff_mod_depth", (-1.0).into());
    write(&rig, "filter", "filter_type", "BAND".into());
    assert_eq!(read(&rig, "filter", "filter_type"), "highpass".into());

    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(read(&rig, "filter", "cutoff"), 20.0.into(), "as clamped");
    assert_eq!(read(&rig, "filter", "resonance"), 1.0.into());
    assert_eq!(read(&rig, "filter", "cutoff_mod_depth"), 0.0.into());
    assert_eq!(read(&rig, "filter", "filter_type"), "bandpass".into());
}

#[test]
fn a_scheduler_sweeps_a_filter_without_allocating() {
    let mut rig = Rig::new(FILTER_PATCH);
    let schedule = serde_json::json!({ "schedule": [
        { "at_step": 0, "module": "filter", "control": "cutoff", "value": 4000.0, "ramp_steps": 4 },
        { "at_step": 0, "module": "filter", "control": "resonance", "value": 0.8, "ramp_steps": 4 }
    ]});
    let scheduler = rig.build("sched", "control_scheduler", schedule);
    rig.live
        .edit(|change| {
            change.upsert("sched", scheduler);
            Ok(())
        })
        .unwrap();
    rig.render(1);
    for gate in [1.0, 0.0, 1.0, 0.0] {
        rig.live.write_input("sched", "clock", gate).unwrap();
        assert_eq!(counted_block(&mut rig), (0, 0));
    }
    for (control, was, to) in [("cutoff", 600.0, 4000.0), ("resonance", 0.0, 0.8)] {
        let ControlValue::Number(now) = read(&rig, "filter", control) else {
            panic!("a number");
        };
        assert!(now > was && now < to, "{control}: {now}");
    }
}

fn slicer_patch() -> String {
    let wav = crate::module_config::tests::registry::eight_frame_wav();
    serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "slicer", "type": "sample_slicer", "config": {
                "asset": wav, "mode": "elastic",
                "slices": [{ "start_frames": 0, "end_frames": 8 }]
            } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "slicer", "from_port": "audio_left", "to": "dac", "to_port": "audio" }
        ]
    })
    .to_string()
}

#[test]
fn slicer_ratio_writes_apply_on_the_audio_thread_and_read_back() {
    let mut rig = Rig::new(&slicer_patch());
    rig.render(1);
    assert_eq!(read(&rig, "slicer", "time_ratio"), 1.0.into());
    write(&rig, "slicer", "time_ratio", 2.0.into());
    write(&rig, "slicer", "pitch_ratio", 0.0.into());
    assert_eq!(read(&rig, "slicer", "time_ratio"), 1.0.into(), "pending");

    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(read(&rig, "slicer", "time_ratio"), 2.0.into());
    assert_eq!(read(&rig, "slicer", "pitch_ratio"), 1e-4.into(), "clamped");
}

#[test]
fn a_scheduler_ramps_a_slicer_without_allocating() {
    let mut rig = Rig::new(&slicer_patch());
    let schedule = serde_json::json!({ "schedule": [
        { "at_step": 0, "module": "slicer", "control": "time_ratio", "value": 2.0, "ramp_steps": 4 },
        { "at_step": 0, "module": "slicer", "control": "pitch_ratio", "value": 3.0, "ramp_steps": 4 }
    ]});
    let scheduler = rig.build("sched", "control_scheduler", schedule);
    rig.live
        .edit(|change| {
            change.upsert("sched", scheduler);
            Ok(())
        })
        .unwrap();
    rig.render(1);
    for gate in [1.0, 0.0, 1.0, 0.0] {
        rig.live.write_input("sched", "clock", gate).unwrap();
        assert_eq!(counted_block(&mut rig), (0, 0));
    }
    for (control, to) in [("time_ratio", 2.0), ("pitch_ratio", 3.0)] {
        let ControlValue::Number(now) = read(&rig, "slicer", control) else {
            panic!("a number");
        };
        assert!(now > 1.0 && now < to, "{control}: {now}");
    }
}

#[test]
fn clock_writes_apply_on_the_audio_thread_and_retime_its_gates() {
    // 22500 bpm at 48 kHz is 128 samples a beat; 45000 is 64.
    let mut rig = Rig::new(
        r#"{
        "version": "1.0.0",
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 22500.0, "gate_length": 0.5 } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [{ "from": "clock", "from_port": "beat", "to": "dac", "to_port": "audio" }]
    }"#,
    );
    rig.render(2);
    write(&rig, "clock", "bpm", 45_000.0.into());
    write(&rig, "clock", "gate_length", 2.0.into());
    assert_eq!(read(&rig, "clock", "bpm"), 22_500.0.into(), "pending");

    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(read(&rig, "clock", "bpm"), 45_000.0.into());
    assert_eq!(read(&rig, "clock", "gate_length"), 1.0.into(), "clamped");
    write(&rig, "clock", "gate_length", 0.5.into());
    rig.render(1);
    // Beats now come every 64 samples, high for the first 32 of each.
    let gate = rig.render(2);
    let rises: Vec<usize> = (1..gate.len())
        .filter(|&i| gate[i] > 0.0 && gate[i - 1] == 0.0)
        .collect();
    assert!(rises.len() >= 2, "{rises:?}");
    assert!(
        rises.windows(2).all(|pair| pair[1] - pair[0] == 64),
        "{rises:?}"
    );

    // A reset, applied at the next block's start, starts beat 0 there.
    write(&rig, "clock", "reset", true.into());
    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(read(&rig, "clock", "position"), (63.0 / 64.0).into());
    assert_eq!(read(&rig, "clock", "reset"), false.into(), "an event");
}

pub(super) const REVERB: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "osc", "type": "oscillator", "config": { "waveform": "sawtooth" } },
        { "id": "verb", "type": "reverb", "config": { "wet": 0.5 } },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "osc", "from_port": "audio", "to": "verb", "to_port": "audio_left" },
        { "from": "verb", "from_port": "audio_left", "to": "dac", "to_port": "audio_left" },
        { "from": "verb", "from_port": "audio_right", "to": "dac", "to_port": "audio_right" }
    ]
}"#;

#[test]
fn reverb_writes_apply_on_the_audio_thread_and_read_back() {
    let mut rig = Rig::new(REVERB);
    rig.render(1);
    write(&rig, "verb", "wet", 2.0.into());
    write(&rig, "verb", "room_size", 0.25.into());
    write(&rig, "verb", "freeze", true.into());
    assert_eq!(read(&rig, "verb", "wet"), 0.5.into(), "pending");
    assert_eq!(read(&rig, "verb", "freeze"), false.into(), "pending");

    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(
        read(&rig, "verb", "wet"),
        1.0.into(),
        "as the reverb clamped it"
    );
    assert_eq!(read(&rig, "verb", "room_size"), 0.25.into());
    assert_eq!(read(&rig, "verb", "freeze"), true.into());
    assert!(write_refused(&rig, "verb", "freeze", "maybe".into()));
}

fn write_refused(rig: &Rig, id: &str, key: &str, value: ControlValue) -> bool {
    let surface = rig.live.control_surfaces.lock().unwrap()[id].clone();
    surface.set_control(key, value).is_err()
}

#[test]
fn a_scheduler_ramps_a_reverb_without_allocating() {
    let mut rig = Rig::new(REVERB);
    schedule(
        &mut rig,
        serde_json::json!({ "schedule": [
            { "at_step": 0, "module": "verb", "control": "room_size", "value": 1.0, "ramp_steps": 4 },
            { "at_step": 0, "module": "verb", "control": "wet", "value": 0.0, "ramp_steps": 4 }
        ]}),
    );
    for gate in [1.0, 0.0, 1.0, 0.0] {
        rig.live.write_input("sched", "clock", gate).unwrap();
        assert_eq!(counted_block(&mut rig), (0, 0));
    }
    let ControlValue::Number(room) = read(&rig, "verb", "room_size") else {
        panic!("a number");
    };
    assert!(room > 0.5 && room < 1.0, "{room}");
}

/// A step sequencer whose clock the test drives.
pub(super) const SEQUENCER: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "seq", "type": "step_sequencer", "config": {
            "step_count": 2, "pattern": [{ "note": 0 }, { "note": 7, "grace": [2] }] } },
        { "id": "osc", "type": "oscillator" },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "seq", "from_port": "frequency", "to": "osc", "to_port": "frequency" },
        { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

#[test]
fn step_sequencer_writes_apply_on_the_audio_thread_and_read_back() {
    let mut rig = Rig::new(SEQUENCER);
    rig.render(1);
    write(&rig, "seq", "root_note", 60.0.into());
    write(&rig, "seq", "step_count", 5.0.into());
    write(&rig, "seq", "gate_length", 2.0.into());
    write(&rig, "seq", "mode", "one_shot".into());
    write(&rig, "seq", "grace_duration", 0.1.into());
    write(&rig, "seq", "grace_placement", "on_beat".into());
    assert_eq!(read(&rig, "seq", "root_note"), 48.0.into(), "pending");

    assert_eq!(counted_block(&mut rig), (0, 0));
    assert_eq!(read(&rig, "seq", "root_note"), 60.0.into());
    assert_eq!(read(&rig, "seq", "step_count"), 5.0.into());
    assert_eq!(read(&rig, "seq", "gate_length"), 1.0.into(), "clamped");
    assert_eq!(read(&rig, "seq", "mode"), "one_shot".into());
    assert_eq!(read(&rig, "seq", "grace_duration"), 0.1.into());
    assert_eq!(read(&rig, "seq", "grace_placement"), "on_beat".into());
    assert!(write_refused(&rig, "seq", "root_note", 60.5.into()));
    assert!(write_refused(&rig, "seq", "ended", true.into()));
}

#[test]
fn a_one_shot_step_sequencer_reports_ended() {
    let mut rig = Rig::new(SEQUENCER);
    write(&rig, "seq", "mode", "one_shot".into());
    for gate in [1.0, 0.0, 1.0, 0.0] {
        assert_eq!(read(&rig, "seq", "ended"), false.into());
        rig.live.write_input("seq", "clock", gate).unwrap();
        rig.render(1);
    }
    rig.live.write_input("seq", "clock", 1.0).unwrap();
    rig.render(1);
    assert_eq!(read(&rig, "seq", "ended"), true.into());
}

#[test]
fn a_scheduler_ramps_a_step_sequencer_without_allocating() {
    let mut rig = Rig::new(SEQUENCER);
    schedule(
        &mut rig,
        serde_json::json!({ "schedule": [
            { "at_step": 0, "module": "seq", "control": "gate_length", "value": 1.0, "ramp_steps": 4 },
            { "at_step": 0, "module": "seq", "control": "grace_duration", "value": 0.01, "ramp_steps": 4 },
            { "at_step": 1, "module": "seq", "control": "root_note", "value": 55 },
            { "at_step": 1, "module": "seq", "control": "step_count", "value": 3 }
        ]}),
    );
    for gate in [1.0, 0.0, 1.0, 0.0] {
        rig.live.write_input("sched", "clock", gate).unwrap();
        assert_eq!(counted_block(&mut rig), (0, 0));
    }
    let ControlValue::Number(gate_length) = read(&rig, "seq", "gate_length") else {
        panic!("a number");
    };
    assert!(gate_length > 0.5 && gate_length < 1.0, "{gate_length}");
    assert_eq!(read(&rig, "seq", "root_note"), 55.0.into());
    assert_eq!(read(&rig, "seq", "step_count"), 3.0.into());
}

#[test]
fn a_development_takes_any_whole_number_its_step_sequencer_clamps() {
    let mut rig = Rig::new(
        r#"{ "version": "1.0.0",
        "developments": [{ "name": "phrase", "definition": { "version": "1.0.0",
            "modules": [{ "id": "seq", "type": "step_sequencer" }], "connections": [],
            "controls": [{ "name": "root", "module": "seq", "control": "root_note" },
                         { "name": "steps", "module": "seq", "control": "step_count" }] } }],
        "modules": [{ "id": "p", "type": "phrase", "config": { "root": 200, "steps": 0 } }],
        "connections": [] }"#,
    );
    let both = |rig: &Rig| (read(rig, "p", "root"), read(rig, "p", "steps"));
    rig.render(1);
    assert_eq!(both(&rig), (127.0.into(), 1.0.into()));
    write(&rig, "p", "steps", 99.0.into());
    write(&rig, "p", "root", (-4.0).into());
    rig.render(1);
    assert_eq!(both(&rig), (0.0.into(), 64.0.into()));
    assert!(write_refused(&rig, "p", "steps", 2.5.into()));
}
