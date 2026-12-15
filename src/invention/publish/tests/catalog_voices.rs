//! A development instance playing several voices keeps the audio thread
//! clean, as every module type does (see `catalog`): published beside a
//! dac, wired, written through every control it exposes, ramped by a
//! scheduler, contended, and given notes its allocator hands out. With
//! resting on, its voices also rest, wake to an automation write and to a
//! note, warm up and move on through the time they rested, all clean.
//! A voice of sample players, one of shapers, and one striking a resonator,
//! rest and wake clean too, and a resonator's tail retires, clears and
//! wakes clean, and so do a delay's and a reverb's. Many voices on one
//! gate reach the warm-up budget, and an instance can be taken out while it
//! rests, both clean as well.

use super::catalog::{exercise_in, Subject, DAC_ONLY, SUBJECT};
use super::migrated::block_while_held;
use super::*;
use crate::alloc_counter::allocator_events;
use crate::invention::development::rest::retire::{threshold, RetiringScope};
use crate::invention::development::rest::RestingScope;
use crate::module_config::tests::registry::{base_config, eight_frame_wav};

/// The development the rig declares: the bundled pad's voice.
pub(super) const VOICED: &str = "voiced_pad";

/// A development whose voice plays every sample player on one gate.
const SAMPLED: &str = "sampled_voice";

/// A development whose voice strikes a resonator.
const STRUCK: &str = "struck_voice";

/// A development whose voice strikes a resonator that rings for seconds.
const RINGING: &str = "ringing_voice";

/// A development whose voice strikes a delay that repeats its strike.
const ECHOING: &str = "echoing_voice";

/// A development whose voice strikes a reverb.
const ROOM: &str = "room_voice";

/// A development whose voice shapes a sawtooth: a gain and a curve before
/// its vca, and a compressor after it.
const SHAPED: &str = "shaped_voice";

/// Blocks a released voice gets to come to rest in.
const REST_WITHIN: usize = 400;

/// Whether `type_id` is one of the developments the rigs declare, which
/// get notes and, resting on, rest and wake.
pub(super) fn voiced(type_id: &str) -> bool {
    matches!(
        type_id,
        VOICED | SAMPLED | SHAPED | STRUCK | RINGING | ECHOING | ROOM
    ) || super::catalog_string_voices::voiced(type_id)
}

/// A rig declaring `voice` as the development `name`, beside a dac.
pub(super) fn voice_rig(name: &str, voice: serde_json::Value) -> Rig {
    let rig = serde_json::json!({
        "version": "1.0.0",
        "developments": [{ "name": name, "definition": voice }],
        "modules": [{ "id": "dac", "type": "dac", "config": { "soft_clip": false } }],
        "connections": []
    });
    Rig::new(&rig.to_string())
}

pub(super) fn pad_rig() -> Rig {
    let voice = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/voices/pad_voice.json"
    ));
    voice_rig(VOICED, voice.unwrap())
}

/// A voice whose gate plays a sample player, a kit slot, a slice and an
/// instrument's zone, mixed under an envelope.
/// It exposes the envelope's attack, not its release: the catalog writes
/// each control to the middle of its range, and a five-second release would
/// keep the voices awake past the blocks they get to rest in.
fn sampled_rig() -> Rig {
    let wav = eight_frame_wav();
    let voice = serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "sus", "type": "sustain" },
            { "id": "player", "type": "sample_player", "config": { "asset": wav } },
            { "id": "kit", "type": "sample_kit", "config": {
                "samples": [{ "key": 1, "asset": wav }] } },
            { "id": "slicer", "type": "sample_slicer", "config": {
                "asset": { "path": wav },
                "slices": [{ "start_frames": 0, "end_frames": 8 }] } },
            { "id": "zones", "type": "sample_instrument", "config": {
                "zones": [{ "root_note": 60, "key_range": [0, 127], "asset": wav }] } },
            { "id": "mix", "type": "mixer", "config": { "channel_count": 4 } },
            { "id": "env", "type": "adsr", "config": { "release": 0.01 } },
            { "id": "vca", "type": "vca" }
        ],
        "connections": [
            { "from": "sus", "from_port": "gate", "to": "player", "to_port": "play" },
            { "from": "sus", "from_port": "gate", "to": "kit", "to_port": "play" },
            { "from": "sus", "from_port": "gate", "to": "slicer", "to_port": "play" },
            { "from": "sus", "from_port": "gate", "to": "zones", "to_port": "gate" },
            { "from": "sus", "from_port": "gate", "to": "env", "to_port": "gate" },
            { "from": "player", "from_port": "audio_left", "to": "mix", "to_port": "audio.0" },
            { "from": "kit", "from_port": "audio_left", "to": "mix", "to_port": "audio.1" },
            { "from": "slicer", "from_port": "audio_left", "to": "mix", "to_port": "audio.2" },
            { "from": "zones", "from_port": "audio_left", "to": "mix", "to_port": "audio.3" },
            { "from": "mix", "from_port": "audio_left", "to": "vca", "to_port": "audio" },
            { "from": "env", "from_port": "envelope", "to": "vca", "to_port": "level" }
        ],
        "inputs": [
            { "name": "frequency", "to": "zones", "to_port": "frequency" },
            { "name": "gate", "to": "sus", "to_port": "gate" },
            { "name": "pedal", "to": "sus", "to_port": "pedal" }
        ],
        "outputs": [{ "name": "audio", "from": "vca", "from_port": "audio" }],
        "controls": [
            { "name": "attack", "module": "env", "control": "attack" },
            { "name": "zone_release", "module": "zones", "control": "release" }
        ]
    });
    voice_rig(SAMPLED, voice)
}

#[test]
fn a_development_playing_voices_keeps_the_audio_thread_clean() {
    for config in [
        serde_json::json!({ "voice_count": 4, "warmth": 900 }),
        serde_json::json!({ "voice_count": 16, "reuse_pitch": true }),
    ] {
        let reached =
            exercise_in(pad_rig(), VOICED, &config).unwrap_or_else(|why| panic!("{config}: {why}"));
        assert!(
            reached.writes >= 4,
            "{config}: every exposed control written"
        );
        assert!(reached.scheduled > 0, "{config}: a scheduler ramped them");
        assert!(!reached.allocated);
    }
}

#[test]
fn resting_voices_and_a_resting_mixer_keep_the_audio_thread_clean() {
    let _on = RestingScope::enter(true);
    let config = serde_json::json!({ "voice_count": 4, "release": 0.01 });
    let reached = exercise_in(pad_rig(), VOICED, &config).unwrap_or_else(|why| panic!("{why}"));
    assert!(!reached.allocated);
    let reached = exercise_in(Rig::new(DAC_ONLY), "mixer", &base_config("mixer"))
        .unwrap_or_else(|why| panic!("mixer: {why}"));
    assert!(!reached.allocated);
}

/// The shaped voice. Its follower releases fast enough to fall to zero
/// within the blocks the voices get to rest in.
fn shaped_rig() -> Rig {
    let voice = serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "sus", "type": "sustain" },
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sawtooth" } },
            { "id": "trim", "type": "gain", "config": { "decibels": -6.0 } },
            { "id": "bend", "type": "curve", "config": { "points": [[-1, -1], [0, 0], [1, 0.5]] } },
            { "id": "env", "type": "adsr", "config": { "release": 0.01 } },
            { "id": "vca", "type": "vca" },
            { "id": "detector", "type": "follower", "config": { "release": 0.005 } },
            { "id": "knee", "type": "gain_curve", "config": { "threshold": -24.0 } },
            { "id": "stage", "type": "gain" }
        ],
        "connections": [
            { "from": "sus", "from_port": "gate", "to": "env", "to_port": "gate" },
            { "from": "osc", "from_port": "audio", "to": "trim", "to_port": "audio" },
            { "from": "trim", "from_port": "audio", "to": "bend", "to_port": "value" },
            { "from": "bend", "from_port": "value", "to": "vca", "to_port": "audio" },
            { "from": "env", "from_port": "envelope", "to": "vca", "to_port": "level" },
            { "from": "vca", "from_port": "audio", "to": "detector", "to_port": "audio_left" },
            { "from": "detector", "from_port": "level", "to": "knee", "to_port": "level" },
            { "from": "knee", "from_port": "decibels", "to": "stage", "to_port": "decibels_mod" },
            { "from": "vca", "from_port": "audio", "to": "stage", "to_port": "audio" }
        ],
        "inputs": [
            { "name": "frequency", "to": "osc", "to_port": "frequency" },
            { "name": "gate", "to": "sus", "to_port": "gate" },
            { "name": "pedal", "to": "sus", "to_port": "pedal" }
        ],
        "outputs": [{ "name": "audio", "from": "stage", "from_port": "audio" }],
        "controls": [
            { "name": "attack", "module": "env", "control": "attack" },
            { "name": "trim", "module": "trim", "control": "decibels" },
            { "name": "ratio", "module": "knee", "control": "ratio" }
        ]
    });
    voice_rig(SHAPED, voice)
}

#[test]
fn resting_shaper_voices_keep_the_audio_thread_clean() {
    let _on = RestingScope::enter(true);
    let config = serde_json::json!({ "voice_count": 4 });
    let reached = exercise_in(shaped_rig(), SHAPED, &config).unwrap_or_else(|why| panic!("{why}"));
    assert!(reached.scheduled > 0, "a scheduler ramped them");
    assert!(!reached.allocated);
}

#[test]
fn resting_sample_voices_keep_the_audio_thread_clean() {
    let _on = RestingScope::enter(true);
    let config = serde_json::json!({ "voice_count": 4 });
    let reached =
        exercise_in(sampled_rig(), SAMPLED, &config).unwrap_or_else(|why| panic!("{why}"));
    assert!(reached.scheduled > 0, "a scheduler ramped them");
    assert!(!reached.allocated);
}

/// A voice whose gate strums a resonator, damped all the way so it falls
/// asleep within the blocks the voices get to rest in. It exposes the
/// resonator's level, whose middle holds nothing ringing.
fn struck_rig() -> Rig {
    let voice = serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "sus", "type": "sustain" },
            { "id": "body", "type": "resonator",
                "config": { "damping": 0.0, "brightness": 0.3 } }
        ],
        "connections": [
            { "from": "sus", "from_port": "gate", "to": "body", "to_port": "strum" }
        ],
        "inputs": [
            { "name": "frequency", "to": "body", "to_port": "frequency" },
            { "name": "gate", "to": "sus", "to_port": "gate" },
            { "name": "pedal", "to": "sus", "to_port": "pedal" }
        ],
        "outputs": [{ "name": "audio", "from": "body", "from_port": "audio" }],
        "controls": [{ "name": "level", "module": "body", "control": "level" }]
    });
    voice_rig(STRUCK, voice)
}

#[test]
fn resting_resonator_voices_keep_the_audio_thread_clean() {
    let _on = RestingScope::enter(true);
    let config = serde_json::json!({ "voice_count": 4 });
    let reached = exercise_in(struck_rig(), STRUCK, &config).unwrap_or_else(|why| panic!("{why}"));
    assert!(reached.scheduled > 0, "a scheduler ramped them");
    assert!(!reached.allocated);
}

/// A voice whose gate strums a modal resonator that rings for over a
/// second: it falls asleep by itself only long after the blocks the voices
/// get to rest in, so a voice rests only once its tail retires.
fn ringing_rig() -> Rig {
    let voice = serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "sus", "type": "sustain" },
            { "id": "body", "type": "resonator",
                "config": { "damping": 0.3, "brightness": 0.3 } }
        ],
        "connections": [
            { "from": "sus", "from_port": "gate", "to": "body", "to_port": "strum" }
        ],
        "inputs": [
            { "name": "frequency", "to": "body", "to_port": "frequency" },
            { "name": "gate", "to": "sus", "to_port": "gate" },
            { "name": "pedal", "to": "sus", "to_port": "pedal" }
        ],
        "outputs": [{ "name": "audio", "from": "body", "from_port": "audio" }],
        "controls": [{ "name": "level", "module": "body", "control": "level" }]
    });
    voice_rig(RINGING, voice)
}

#[test]
fn retiring_resonator_voices_keep_the_audio_thread_clean() {
    let _on = RestingScope::enter(true);
    // 20 dB under its peak, a tail retires within the blocks a voice gets.
    let _retiring = RetiringScope::enter(Some(threshold(20.0)));
    let config = serde_json::json!({ "voice_count": 4 });
    let reached =
        exercise_in(ringing_rig(), RINGING, &config).unwrap_or_else(|why| panic!("{why}"));
    // A tail retires and is cleared before the automation write and the
    // note that follow wake the voices.
    assert!(reached.retired >= 1, "tails retired: {}", reached.retired);
    assert!(!reached.allocated);
}

/// A voice whose gate shapes a sine burst into a short delay that repeats
/// it: the repeats fall away only slowly, so a voice rests once its tail
/// retires. It exposes the delay's `time_mod_depth`, which moves nothing
/// with `time_mod` unpatched: the catalog drives every exposed control to
/// its ends, and feedback past 1 would never die away. Its time and length
/// stay short, so a tail retires within the blocks a voice gets to rest in.
fn echoing_rig() -> Rig {
    let voice = serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "sus", "type": "sustain" },
            { "id": "env", "type": "adsr", "config": {
                "attack": 0.001, "decay": 0.01, "sustain": 0.0, "release": 0.01 } },
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sine" } },
            { "id": "vca", "type": "vca" },
            { "id": "echo", "type": "delay",
                "config": { "max_time": 0.02, "time": 0.01, "feedback": 0.5 } }
        ],
        "connections": [
            { "from": "sus", "from_port": "gate", "to": "env", "to_port": "gate" },
            { "from": "osc", "from_port": "audio", "to": "vca", "to_port": "audio" },
            { "from": "env", "from_port": "envelope", "to": "vca", "to_port": "level" },
            { "from": "vca", "from_port": "audio", "to": "echo", "to_port": "audio" }
        ],
        "inputs": [
            { "name": "frequency", "to": "osc", "to_port": "frequency" },
            { "name": "gate", "to": "sus", "to_port": "gate" },
            { "name": "pedal", "to": "sus", "to_port": "pedal" }
        ],
        "outputs": [{ "name": "audio", "from": "echo", "from_port": "audio" }],
        "controls": [{ "name": "depth", "module": "echo", "control": "time_mod_depth" }]
    });
    voice_rig(ECHOING, voice)
}

#[test]
fn retiring_delay_voices_keep_the_audio_thread_clean() {
    let _on = RestingScope::enter(true);
    let _retiring = RetiringScope::enter(Some(threshold(20.0)));
    let config = serde_json::json!({ "voice_count": 4 });
    let reached =
        exercise_in(echoing_rig(), ECHOING, &config).unwrap_or_else(|why| panic!("{why}"));
    assert!(reached.retired >= 1, "tails retired: {}", reached.retired);
    assert!(!reached.allocated);
}

/// A voice whose gate shapes a sine burst into a small, short reverb:
/// its tail falls away long before it flushes itself to silence, so a
/// voice rests once its tail retires. It exposes the reverb's damping,
/// which at either end still lets the tail fall away.
fn room_rig() -> Rig {
    let voice = serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "sus", "type": "sustain" },
            { "id": "env", "type": "adsr", "config": {
                "attack": 0.001, "decay": 0.01, "sustain": 0.0, "release": 0.01 } },
            { "id": "osc", "type": "oscillator", "config": { "waveform": "sine" } },
            { "id": "vca", "type": "vca" },
            { "id": "room", "type": "reverb", "config": { "room_size": 0.0, "decay": 0.0 } }
        ],
        "connections": [
            { "from": "sus", "from_port": "gate", "to": "env", "to_port": "gate" },
            { "from": "osc", "from_port": "audio", "to": "vca", "to_port": "audio" },
            { "from": "env", "from_port": "envelope", "to": "vca", "to_port": "level" },
            { "from": "vca", "from_port": "audio", "to": "room", "to_port": "audio_left" }
        ],
        "inputs": [
            { "name": "frequency", "to": "osc", "to_port": "frequency" },
            { "name": "gate", "to": "sus", "to_port": "gate" },
            { "name": "pedal", "to": "sus", "to_port": "pedal" }
        ],
        "outputs": [{ "name": "audio", "from": "room", "from_port": "audio_left" }],
        "controls": [{ "name": "damping", "module": "room", "control": "damping" }]
    });
    voice_rig(ROOM, voice)
}

#[test]
fn retiring_reverb_voices_keep_the_audio_thread_clean() {
    let _on = RestingScope::enter(true);
    let _retiring = RetiringScope::enter(Some(threshold(20.0)));
    let config = serde_json::json!({ "voice_count": 4 });
    let reached = exercise_in(room_rig(), ROOM, &config).unwrap_or_else(|why| panic!("{why}"));
    assert!(reached.retired >= 1, "tails retired: {}", reached.retired);
    assert!(!reached.allocated);
}

/// Renders clean blocks until a voice rests; then wakes the voices with an
/// automation write and, once one rests again, with a note.
pub(super) fn rest_and_wake(subject: &mut Subject) -> Result<(), String> {
    // The pedal was written down with every other input: lift it, so the
    // notes it holds end.
    subject.rig.live.write_input(SUBJECT, "pedal", 0.0).unwrap();
    come_to_rest(subject, "resting")?;
    for clock in [0.0, 1.0] {
        let live = &subject.rig.live;
        live.write_input("sched", "clock", clock).unwrap();
        subject.clean_block(&format!("automation wakes, clock {clock}"))?;
    }
    come_to_rest(subject, "resting after automation")?;
    for gate in [1.0, 0.0] {
        subject.rig.live.write_input(SUBJECT, "gate", gate).unwrap();
        subject.clean_block(&format!("a note wakes, gate {gate}"))?;
    }
    come_to_rest(subject, "resting after a note")
}

fn come_to_rest(subject: &mut Subject, step: &str) -> Result<(), String> {
    for block in 0..REST_WITHIN {
        subject.clean_block(&format!("{step}, block {block}"))?;
        if subject.rig.graph.modules[SUBJECT]
            .module()
            .resting_instances()
            > 0
        {
            return Ok(());
        }
    }
    Err(format!("{step}: no voice rested in {REST_WITHIN} blocks"))
}

/// Twelve banks of sixteen voices sharing one gate: more than the warm-up
/// budget lets rest. Its first gate closes at half a second, and the next
/// opens at two seconds.
fn shared_gate_rig() -> Rig {
    Rig::new(include_str!(
        "../../../../tests/fixtures/resting/shared_gate.json"
    ))
}

fn resting(rig: &Rig) -> usize {
    (rig.graph.modules.values())
        .map(|instance| instance.module().resting_instances())
        .sum()
}

pub(super) fn clean_block(rig: &mut Rig, step: &str) -> Result<(), String> {
    match block_while_held(rig, || ()) {
        Ok((0, 0)) => Ok(()),
        Ok((allocs, frees)) => Err(format!("{step}: {allocs} allocations, {frees} frees")),
        Err(waited) => Err(format!("{step}: {waited}")),
    }
}

/// Clean blocks up to second `until`, from block `from`; the most
/// instances resting meanwhile, and the fewest.
fn clean_until(rig: &mut Rig, from: &mut usize, until: f64) -> Result<(usize, usize), String> {
    let (mut most, mut fewest) = (0, usize::MAX);
    while (*from as f64) * 64.0 < until * f64::from(SAMPLE_RATE) {
        clean_block(rig, &format!("block {from}"))?;
        most = most.max(resting(rig));
        fewest = fewest.min(resting(rig));
        *from += 1;
    }
    Ok((most, fewest))
}

#[test]
fn reaching_the_warm_up_budget_and_removing_a_resting_instance_keep_the_audio_thread_clean() {
    let _on = RestingScope::enter(true);
    let mut rig = shared_gate_rig();
    let mut block = 0;
    let (rested, _) = clean_until(&mut rig, &mut block, 1.5).unwrap();
    assert!(rested > 0, "voices rest");
    assert!(rested < 192, "the budget keeps some awake: {rested} rest");

    let held = resting(&rig);
    let bank = (rig.graph.modules.iter())
        .find(|(_, instance)| instance.module().resting_instances() > 0)
        .map(|(id, instance)| (id.clone(), instance.module().resting_instances()));
    let (bank, gone) = bank.expect("a bank holds a resting instance");
    rig.live.remove_module(&bank).unwrap();
    let ((), allocs, frees) = allocator_events(|| rig.graph.ensure_process_order());
    assert_eq!((allocs, frees), (0, 0), "removing {bank}");
    let (after, _) = clean_until(&mut rig, &mut block, 1.9).unwrap();
    assert!(
        after > held - gone,
        "the room {bank} owed lets others rest: {held} rested, {gone} removed, {after} now"
    );

    let (_, woken) = clean_until(&mut rig, &mut block, 2.1).unwrap();
    assert!(
        woken < after,
        "the gate wakes them: {woken} of {after} still rest"
    );
}
