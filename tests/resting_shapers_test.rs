//! A voice that shapes its sound rests once its shapers hold nothing, and
//! renders bit for bit as it does with resting off: a gain, a curve
//! through (0, 0), and a compressor (follower, gain curve and gain) after
//! the voice's vca. A curve that lifts zero keeps it awake. Shapers that hold a tail (drive, limiter) or keep time
//! (contour), and the macro oscillator, keep their voice awake.

use fugue::{Invention, RenderEngine};
use serde_json::{json, Value};

const RATE: u32 = 48_000;
const BLOCK: usize = 128;

/// A connection written `module.port` to `module.port`.
fn wire(from: &str, to: &str) -> Value {
    let (from, from_port) = from.split_once('.').unwrap();
    let (to, to_port) = to.split_once('.').unwrap();
    json!({ "from": from, "from_port": from_port, "to": to, "to_port": to_port })
}

/// A sawtooth under an envelope, through `modules` wired by `wires`, and
/// out of `out`.
fn voice(source: Value, modules: Vec<Value>, wires: &[(&str, &str)], out: &str) -> Value {
    let mut all = vec![
        json!({ "id": "sus", "type": "sustain" }),
        json!({ "id": "env", "type": "adsr", "config": { "attack": 0.005, "release": 0.1 } }),
        json!({ "id": "vca", "type": "vca" }),
        source,
    ];
    all.extend(modules);
    let mut connections = vec![
        wire("sus.gate", "env.gate"),
        wire("env.envelope", "vca.level"),
    ];
    connections.extend(wires.iter().map(|(from, to)| wire(from, to)));
    let (module, port) = out.split_once('.').unwrap();
    json!({ "version": "1.0.0", "modules": all, "connections": connections,
        "inputs": [
            { "name": "gate", "to": "sus", "to_port": "gate" },
            { "name": "frequency", "to": "osc", "to_port": "frequency" }
        ],
        "outputs": [{ "name": "audio", "from": module, "from_port": port }] })
}

fn saw() -> Value {
    json!({ "id": "osc", "type": "oscillator", "config": { "waveform": "sawtooth" } })
}

/// `shaper` between the sawtooth and the vca.
fn between(shaper: Value, input: &str, output: &str) -> Value {
    let (into, out) = (format!("shaper.{input}"), format!("shaper.{output}"));
    voice(
        saw(),
        vec![shaper],
        &[("osc.audio", &into), (&out, "vca.audio")],
        "vca.audio",
    )
}

/// `shaper` after the vca, playing the voice's output: its silence is
/// what lets the voice rest.
fn after(shaper: Value, input: &str, output: &str) -> Value {
    let into = format!("shaper.{input}");
    voice(
        saw(),
        vec![shaper],
        &[("osc.audio", "vca.audio"), ("vca.audio", &into)],
        &format!("shaper.{output}"),
    )
}

/// Four voices of `voice`, a 0.2 s note every `every` seconds.
fn piece(voice: Value, every: usize) -> Invention {
    let mut pattern = vec![json!({ "note": null }); every * 4];
    pattern[0] = json!({ "note": 0 });
    let piece = json!({
        "version": "1.0.0",
        "developments": [{ "name": "shaped", "definition": voice }],
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 120 } },
            { "id": "seq", "type": "step_sequencer", "config": { "root_note": 57,
                "step_count": every * 4, "gate_length": 0.4, "pattern": pattern } },
            { "id": "voices", "type": "shaped", "config": { "voice_count": 4 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            wire("clock.beat_x2", "seq.clock"),
            wire("seq.frequency", "voices.frequency"),
            wire("seq.gate", "voices.gate"),
            wire("voices.audio", "dac.audio_left")
        ]
    });
    Invention::from_json(&piece.to_string()).unwrap()
}

/// `seconds` of `piece`, and the blocks some voice rested through.
fn render(piece: &Invention, resting: bool, seconds: usize) -> (Vec<f32>, usize) {
    let mut engine = RenderEngine::new(RATE);
    engine.set_seed(Some(7));
    engine.set_resting(resting);
    engine.load_invention(piece.clone()).unwrap();
    engine.set_block_size(BLOCK);
    let (mut out, mut rested) = (Vec::new(), 0);
    let mut block = [0.0f32; BLOCK * 2];
    for _ in 0..seconds * RATE as usize / BLOCK {
        engine.render_interleaved(&mut block).unwrap();
        out.extend_from_slice(&block);
        rested += usize::from(engine.resting_instances() > 0);
    }
    (out, rested)
}

/// Renders `voice` with resting on and off, which must match bit for bit;
/// returns the blocks some voice rested through.
fn identical(name: &str, voice: Value, every: usize, seconds: usize) -> usize {
    let piece = piece(voice, every);
    let (off, _) = render(&piece, false, seconds);
    let (on, rested) = render(&piece, true, seconds);
    assert!(off.iter().any(|&x| x.abs() > 0.01), "{name} sounds");
    let first = on
        .iter()
        .zip(&off)
        .position(|(a, b)| a.to_bits() != b.to_bits());
    assert_eq!(first, None, "{name} differs resting");
    rested
}

#[test]
fn shapers_holding_nothing_rest_and_sound_the_same() {
    let gain = json!({ "id": "shaper", "type": "gain", "config": { "decibels": -6.0 } });
    let points = json!([[-1.0, -0.5], [0.0, 0.0], [1.0, 0.5]]);
    let curve = json!({ "id": "shaper", "type": "curve", "config": { "points": points } });
    // A compressor after the vca follows the voice's own sound, which falls
    // silent after each note: its follower comes to rest at zero.
    let compressor = voice(
        saw(),
        vec![
            json!({ "id": "follower", "type": "follower",
                "config": { "attack": 0.005, "release": 0.05 } }),
            json!({ "id": "curve", "type": "gain_curve",
                "config": { "threshold": -24.0, "ratio": 3.0 } }),
            json!({ "id": "stage", "type": "gain" }),
        ],
        &[
            ("osc.audio", "vca.audio"),
            ("vca.audio", "follower.audio_left"),
            ("follower.level", "curve.level"),
            ("curve.decibels", "stage.decibels_mod"),
            ("vca.audio", "stage.audio"),
        ],
        "stage.audio",
    );
    for (name, voice) in [
        ("gain", after(gain, "audio", "audio")),
        ("curve", after(curve, "value", "value")),
        ("compressor", compressor),
    ] {
        let rested = identical(name, voice, 4, 16);
        assert!(rested > 1_000, "{name} rested {rested} blocks");
    }
}

/// A curve that maps silence to something else plays it on between notes,
/// so its voice never falls silent.
#[test]
fn a_curve_that_lifts_zero_keeps_its_voice_awake() {
    let points = json!([[-1.0, -0.5], [0.0, 0.2], [1.0, 0.5]]);
    let curve = json!({ "id": "shaper", "type": "curve", "config": { "points": points } });
    let voice = after(curve, "value", "value");
    assert_eq!(identical("lifted curve", voice, 3, 8), 0, "it never rests");
}

#[test]
fn shapers_holding_a_tail_or_keeping_time_keep_their_voice_awake() {
    let drive = json!({ "id": "shaper", "type": "drive", "config": { "drive": 0.6 } });
    let limiter = json!({ "id": "shaper", "type": "limiter", "config": { "ceiling": -3.0 } });
    let contour = json!({ "id": "shaper", "type": "contour", "config": { "mode": "ad" } });
    let struck = voice(
        saw(),
        vec![contour, json!({ "id": "open", "type": "vca" })],
        &[
            ("sus.gate", "shaper.trigger"),
            ("osc.audio", "open.audio"),
            ("shaper.contour.0", "open.level"),
            ("open.audio", "vca.audio"),
        ],
        "vca.audio",
    );
    for (name, voice) in [
        ("drive", between(drive, "audio", "audio")),
        ("limiter", between(limiter, "audio_left", "audio_left")),
        ("contour", struck),
    ] {
        assert_eq!(
            identical(name, voice, 3, 8),
            0,
            "{name} keeps its voice awake"
        );
    }
}

#[test]
fn every_macro_oscillator_engine_keeps_its_voice_awake() {
    let engines = [
        "virtual_analog",
        "waveshaping",
        "fm",
        "grain_formant",
        "additive",
        "chords",
        "speech",
        "wavetable",
        "six_op_fm",
        "string",
        "modal",
        "bass_drum",
        "snare_drum",
        "hi_hat",
        "filtered_noise",
        "particle_noise",
    ];
    for engine in engines {
        let source = json!({ "id": "osc", "type": "macro_oscillator",
            "config": { "model": engine } });
        let voice = voice(
            source,
            vec![],
            &[("osc.audio", "vca.audio"), ("sus.gate", "osc.trigger")],
            "vca.audio",
        );
        assert_eq!(
            identical(engine, voice, 3, 8),
            0,
            "{engine} keeps its voice awake"
        );
    }
}
