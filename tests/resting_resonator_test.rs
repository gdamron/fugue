//! A resonator voice that has fallen silent rests, and renders bit for bit
//! as it does with resting off.
//!
//! The instrument is four voices of a development: a gate strikes a
//! resonator, either through its `strum` input (the internal exciter) or
//! through `audio` (a short sine burst, shaped by an `adsr` into a `vca`).
//! Nothing here is random, so a render is the same every time.
//!
//! Strikes come in bursts of four, 0.25 s apart, at the start of a cycle,
//! and then nothing for the rest of it. The resonators are given a damping
//! of 0.05 (the fundamental falls 60 dB in well under a second), brightness
//! 0.3 and a pitch of 220 Hz. The modal and string models ring down below
//! the resonator's own sleep level (1e-6 held for 0.1 s) within about 1.5 s
//! of the last strike in a burst, so their cycle is 4 s, with the last
//! 1.3 s quiet. Three cycles are rendered in each case: each voice rests,
//! is struck again, and rests twice more.

use fugue::{Invention, RenderEngine};
use serde_json::{json, Value};

const RATE: u32 = 48_000;
const BLOCK: usize = 128;
const CYCLES: usize = 3;

/// The cycle of the modal and string models, in seconds.
const SHORT: f64 = 4.0;

/// The four voices and the instance holding them, all resting.
const ALL_RESTING: usize = 5;

/// A connection written `module.port` to `module.port`.
fn wire(from: &str, to: &str) -> Value {
    let (from, from_port) = from.split_once('.').unwrap();
    let (to, to_port) = to.split_once('.').unwrap();
    json!({ "from": from, "from_port": from_port, "to": to, "to_port": to_port })
}

/// How a resonator is struck.
#[derive(Clone, Copy)]
enum Strike {
    /// The gate goes straight to `strum`; nothing is patched into `audio`.
    Strum,
    /// The gate shapes a 0.1 s sine burst into `audio`.
    Audio,
}

/// A voice that strikes a resonator of `config` as `strike` says.
fn voice(strike: Strike, config: Value) -> Value {
    let mut modules = vec![
        json!({ "id": "sus", "type": "sustain" }),
        json!({ "id": "res", "type": "resonator", "config": config }),
    ];
    let mut connections = vec![];
    match strike {
        Strike::Strum => connections.push(wire("sus.gate", "res.strum")),
        Strike::Audio => {
            modules.push(json!({ "id": "env", "type": "adsr", "config": {
                "attack": 0.001, "decay": 0.02, "sustain": 0.0, "release": 0.02 } }));
            modules.push(json!({ "id": "vca", "type": "vca" }));
            modules.push(json!({ "id": "osc", "type": "oscillator",
                "config": { "waveform": "sine", "frequency": 660.0 } }));
            connections.extend([
                wire("sus.gate", "env.gate"),
                wire("env.envelope", "vca.level"),
                wire("osc.audio", "vca.audio"),
                wire("vca.audio", "res.audio"),
            ]);
        }
    }
    json!({ "version": "1.0.0", "modules": modules, "connections": connections,
        "inputs": [{ "name": "gate", "to": "sus", "to_port": "gate" }],
        "outputs": [{ "name": "audio", "from": "res", "from_port": "audio" }] })
}

/// The resonator config for `model` at `structure`, ringing down quickly.
fn config(model: &str, structure: f64) -> Value {
    json!({ "model": model, "structure": structure, "damping": 0.05,
        "brightness": 0.3, "frequency": 220.0 })
}

/// Four voices of `voice`, struck at the start of each `cycle` seconds:
/// four notes, a quarter second apart.
fn piece(voice: Value, cycle: f64) -> Invention {
    let steps = (cycle * 4.0) as usize;
    let mut pattern = vec![json!({ "note": null }); steps];
    for step in pattern.iter_mut().take(4) {
        *step = json!({ "note": 0 });
    }
    let piece = json!({ "version": "1.0.0",
        "developments": [{ "name": "struck", "definition": voice }],
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 120 } },
            { "id": "seq", "type": "step_sequencer", "config": { "root_note": 60,
                "step_count": steps, "gate_length": 0.4, "pattern": pattern } },
            { "id": "voices", "type": "struck", "config": { "voice_count": 4 } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            wire("clock.beat_x2", "seq.clock"),
            wire("seq.gate", "voices.gate"),
            wire("voices.audio", "dac.audio_left"),
        ] });
    Invention::from_json(&piece.to_string()).unwrap()
}

/// `seconds` of `piece`, and how many instances rested after each block.
fn render(piece: &Invention, resting: bool, seconds: f64) -> (Vec<f32>, Vec<usize>) {
    let mut engine = RenderEngine::new(RATE);
    engine.set_seed(Some(7));
    engine.set_resting(resting);
    // Resting alone plays bit for bit; retiring a tail does not (see
    // tests/retiring_*).
    engine.set_retiring(false);
    engine.load_invention(piece.clone()).unwrap();
    engine.set_block_size(BLOCK);
    let (mut out, mut rested) = (Vec::new(), Vec::new());
    let mut block = [0.0f32; BLOCK * 2];
    for _ in 0..block_at(seconds) {
        engine.render_interleaved(&mut block).unwrap();
        out.extend_from_slice(&block);
        rested.push(engine.resting_instances());
    }
    (out, rested)
}

/// The block index at `seconds`.
fn block_at(seconds: f64) -> usize {
    (seconds * f64::from(RATE)) as usize / BLOCK
}

/// `voice` sounds after each burst, falls silent by itself before the
/// next, rests through the quiet at the end of every cycle, and renders
/// bit for bit as it does with resting off.
fn rests_between_strikes(name: &str, voice: Value, cycle: f64) {
    let seconds = cycle * CYCLES as f64;
    let piece = piece(voice, cycle);
    let (off, _) = render(&piece, false, seconds);
    let (on, rested) = render(&piece, true, seconds);
    let left: Vec<f32> = off.iter().step_by(2).copied().collect();
    let frame = |t: f64| (t * f64::from(RATE)) as usize;
    for n in 0..CYCLES {
        let start = n as f64 * cycle;
        let burst = &left[frame(start)..][..RATE as usize];
        let loudest = burst.iter().fold(0.0f32, |most, x| most.max(x.abs()));
        assert!(loudest > 0.005, "{name} sounds in cycle {n}");
        // The quiet is the resonator's own: its output is exactly zero.
        let quiet = &left[frame(start + cycle - 1.3)..frame(start + cycle - 0.2)];
        assert!(
            quiet.iter().all(|&x| x == 0.0),
            "{name} falls silent by itself in cycle {n}"
        );
    }
    let first = on
        .iter()
        .zip(&off)
        .position(|(a, b)| a.to_bits() != b.to_bits());
    assert_eq!(first, None, "{name} differs resting");
    for n in 0..CYCLES {
        let start = n as f64 * cycle;
        let quiet = block_at(start + cycle - 1.3)..block_at(start + cycle - 0.2);
        let resting = rested[quiet.clone()]
            .iter()
            .filter(|&&n| n == ALL_RESTING)
            .count();
        assert_eq!(
            resting,
            quiet.len(),
            "{name}: every voice rests through the quiet of cycle {n}"
        );
        // And it is awake again for the strikes that follow.
        let struck = block_at(start + cycle)..block_at(start + cycle + 0.3);
        if let Some(window) = rested.get(struck) {
            assert!(
                window.iter().any(|&n| n != ALL_RESTING),
                "{name}: struck again in cycle {}",
                n + 1
            );
        }
    }
}

#[test]
fn a_silent_modal_voice_struck_through_audio_rests() {
    rests_between_strikes(
        "modal audio",
        voice(Strike::Audio, config("modal", 0.25)),
        SHORT,
    );
}

#[test]
fn a_silent_modal_voice_struck_through_strum_rests() {
    rests_between_strikes(
        "modal strum",
        voice(Strike::Strum, config("modal", 0.25)),
        SHORT,
    );
}

/// The string model at a high structure, where its loop is most dispersed.
#[test]
fn a_silent_string_voice_rests() {
    rests_between_strikes(
        "string 0.9 strum",
        voice(Strike::Strum, config("string", 0.9)),
        SHORT,
    );
}
