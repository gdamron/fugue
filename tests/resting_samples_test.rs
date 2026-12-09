//! A voice that plays samples rests between notes and renders bit for bit
//! as it does with resting off: a one-shot sample player, an instrument
//! zone with a sustain loop, a kit slot and a slice, each under an
//! envelope or alone. A looping sample keeps its voice awake, and a mark
//! one player sends another on a block's last frame is not held through a
//! rest.

use std::path::PathBuf;
use std::sync::OnceLock;

use fugue::{ControlValue, Invention, RenderEngine};
use serde_json::{json, Value};

const RATE: u32 = 48_000;
const BLOCK: usize = 128;

/// A 0.3 s decaying tone, written once for the test process: the only
/// sample these tests play.
fn sample() -> &'static str {
    static PATH: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = PATH.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        let frames = RATE as usize * 3 / 10;
        for n in 0..frames {
            let t = n as f32 / RATE as f32;
            let value = (t * 330.0 * std::f32::consts::TAU).sin() * (-t * 12.0).exp();
            writer.write_sample((value * 20_000.0) as i16).unwrap();
        }
        writer.finalize().unwrap();
        (dir, path)
    });
    path.to_str().unwrap()
}

/// A voice whose gate plays `source` (its trigger port `trigger`), under an
/// envelope when `enveloped`.
fn voice(source: Value, trigger: &str, enveloped: bool) -> Value {
    let mut modules = vec![json!({ "id": "sus", "type": "sustain" }), source];
    let mut connections = vec![json!({ "from": "sus", "from_port": "gate",
        "to": "src", "to_port": trigger })];
    let mut out = json!({ "name": "audio", "from": "src", "from_port": "audio_left" });
    if enveloped {
        modules.push(json!({ "id": "env", "type": "adsr", "config": { "release": 0.1 } }));
        modules.push(json!({ "id": "vca", "type": "vca" }));
        connections.extend([
            json!({ "from": "sus", "from_port": "gate", "to": "env", "to_port": "gate" }),
            json!({ "from": "src", "from_port": "audio_left", "to": "vca", "to_port": "audio" }),
            json!({ "from": "env", "from_port": "envelope", "to": "vca", "to_port": "level" }),
        ]);
        out = json!({ "name": "audio", "from": "vca", "from_port": "audio" });
    }
    let mut inputs = vec![json!({ "name": "gate", "to": "sus", "to_port": "gate" })];
    if trigger == "gate" {
        inputs.push(json!({ "name": "frequency", "to": "src", "to_port": "frequency" }));
    }
    json!({ "version": "1.0.0", "modules": modules, "connections": connections,
        "inputs": inputs, "outputs": [out] })
}

/// Four voices of `voice`, given a 0.2 s note every 3 s.
fn piece(voice: Value) -> Invention {
    let mut pattern = vec![json!({ "note": null }); 24];
    pattern[0] = json!({ "note": 0 });
    pattern[12] = json!({ "note": 7 });
    let pitched = voice["inputs"].as_array().unwrap().len() > 1;
    let mut piece = json!({
        "version": "1.0.0",
        "developments": [{ "name": "sampled", "definition": voice }],
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 120 } },
            { "id": "seq", "type": "step_sequencer", "config": { "root_note": 60,
                "step_count": 24, "gate_length": 0.4, "pattern": pattern } },
            { "id": "voices", "type": "sampled", "config": { "voice_count": 4 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            { "from": "clock", "from_port": "beat_x2", "to": "seq", "to_port": "clock" },
            { "from": "seq", "from_port": "gate", "to": "voices", "to_port": "gate" },
            { "from": "voices", "from_port": "audio", "to": "dac", "to_port": "audio_left" }
        ]
    });
    if pitched {
        let pitch = json!({ "from": "seq", "from_port": "frequency",
            "to": "voices", "to_port": "frequency" });
        piece["connections"].as_array_mut().unwrap().push(pitch);
    }
    Invention::from_json(&piece.to_string()).unwrap()
}

/// Twelve seconds of `piece`, and the blocks some voice rested through.
fn render(piece: &Invention, resting: bool) -> (Vec<f32>, usize) {
    let mut engine = RenderEngine::new(RATE);
    engine.set_seed(Some(7));
    engine.set_resting(resting);
    engine.load_invention(piece.clone()).unwrap();
    engine.set_block_size(BLOCK);
    let (mut out, mut rested) = (Vec::new(), 0);
    let mut block = [0.0f32; BLOCK * 2];
    for _ in 0..12 * RATE as usize / BLOCK {
        engine.render_interleaved(&mut block).unwrap();
        out.extend_from_slice(&block);
        rested += usize::from(engine.resting_instances() > 0);
    }
    (out, rested)
}

/// Renders `voice` with resting on and off: they must match bit for bit.
/// Returns the blocks some voice rested through.
fn identical(name: &str, voice: Value) -> usize {
    let piece = piece(voice);
    let (off, _) = render(&piece, false);
    let (on, rested) = render(&piece, true);
    assert!(off.iter().any(|&x| x.abs() > 0.01), "{name} sounds");
    let first = on
        .iter()
        .zip(&off)
        .position(|(a, b)| a.to_bits() != b.to_bits());
    assert_eq!(first, None, "{name} differs resting");
    rested
}

fn one_shot(config: Value) -> Value {
    json!({ "id": "src", "type": "sample_player", "config": config })
}

fn instrument() -> Value {
    json!({ "id": "src", "type": "sample_instrument", "config": { "release": 0.05,
        "zones": [{ "root_note": 60, "key_range": [0, 127], "asset": sample(),
            "loop": { "start_frames": 2_400, "end_frames": 7_200 } }] } })
}

#[test]
fn a_voice_playing_samples_rests_between_notes_and_sounds_the_same() {
    let sources = [
        (
            "sample_player",
            one_shot(json!({ "asset": sample() })),
            "play",
        ),
        ("sample_instrument", instrument(), "gate"),
        (
            "sample_kit",
            json!({ "id": "src", "type": "sample_kit", "config": {
            "samples": [{ "key": 1, "asset": sample() }] } }),
            "play",
        ),
        (
            "sample_slicer",
            json!({ "id": "src", "type": "sample_slicer", "config": {
            "asset": { "path": sample() },
            "slices": [{ "start_frames": 0, "end_frames": 9_600 }] } }),
            "play",
        ),
    ];
    for (name, source, trigger) in sources {
        for enveloped in [true, false] {
            let rested = identical(name, voice(source.clone(), trigger, enveloped));
            // About two seconds of rest after each of four notes.
            assert!(
                rested > 1_000,
                "{name} (enveloped {enveloped}) rested {rested} blocks"
            );
        }
    }
}

#[test]
fn a_looping_sample_keeps_its_voice_awake() {
    let looping = one_shot(json!({ "asset": sample(), "loop": true, "autoplay": true }));
    let rested = identical("a looping sample_player", voice(looping, "play", true));
    assert_eq!(rested, 0, "a looping sample never rests");
}

/// A 48 kHz mono file of `frames` frames at `level`, written once per name.
fn flat(name: &str, frames: usize, level: f32) -> String {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let path = DIR
        .get_or_init(|| tempfile::tempdir().unwrap())
        .path()
        .join(name);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    for _ in 0..frames {
        writer.write_sample(level).unwrap();
    }
    writer.finalize().unwrap();
    path.to_str().unwrap().to_string()
}

/// Player `a`'s end mark plays `b`, a one-frame hit, through `mute`, a vca
/// closed until `open` is written. `start` and `speed` play and pitch `a`.
fn chained() -> Invention {
    let voice = json!({ "version": "1.0.0",
        "modules": [
            { "id": "a", "type": "sample_player",
              "config": { "asset": flat("two.wav", 2, 0.25) } },
            { "id": "b", "type": "sample_player",
              "config": { "asset": flat("hit.wav", 1, 0.5) } },
            { "id": "mute", "type": "vca", "config": { "level": 0.0 } }
        ],
        "connections": [
            { "from": "a", "from_port": "end", "to": "b", "to_port": "play" },
            { "from": "b", "from_port": "audio_left", "to": "mute", "to_port": "audio" }
        ],
        "outputs": [{ "name": "audio", "from": "mute", "from_port": "audio" }],
        "controls": [
            { "name": "start", "module": "a", "control": "play" },
            { "name": "speed", "module": "a", "control": "pitch_ratio" },
            { "name": "open", "module": "mute", "control": "level" }
        ] });
    let piece = json!({ "version": "1.0.0",
        "developments": [{ "name": "chain", "definition": voice }],
        "modules": [{ "id": "v", "type": "chain" }, { "id": "dac", "type": "dac" }],
        "connections": [{ "from": "v", "from_port": "audio", "to": "dac", "to_port": "audio_left" }] });
    Invention::from_json(&piece.to_string()).unwrap()
}

/// Block `FIRST` starts `a` slowly enough that its end mark, and so `b`'s
/// muted hit, falls on the last frame of the block after; block `AGAIN`
/// opens `mute` and starts `a` fast enough that both fall on that block's
/// first frame.
const FIRST: usize = 10;
const AGAIN: usize = 40;

fn render_chained(resting: bool) -> (Vec<f32>, usize) {
    let mut engine = RenderEngine::new(RATE);
    engine.set_resting(resting);
    engine.load_invention(chained()).unwrap();
    engine.set_block_size(BLOCK);
    let (mut out, mut rested) = (Vec::new(), 0);
    let mut block = [0.0f32; BLOCK * 2];
    for b in 0..60 {
        let write = |name: &str, value| engine.set_control("v", name, value).unwrap();
        // A two-frame sample over two blocks, then over one frame.
        if b == FIRST {
            write("speed", ControlValue::Number(2.0 / (2 * BLOCK) as f32));
            write("start", ControlValue::Bool(true));
        }
        if b == AGAIN {
            write("open", ControlValue::Number(1.0));
            write("speed", ControlValue::Number(2.0));
            write("start", ControlValue::Bool(true));
        }
        engine.render_interleaved(&mut block).unwrap();
        out.extend(block.iter().step_by(2));
        rested += usize::from(engine.resting_instances() > 0);
    }
    (out, rested)
}

/// A player's end mark on a block's last frame, into another player that
/// is muted then, is not held while the voice rests: the next mark, on
/// the first frame it wakes in, still plays the other.
#[test]
fn a_mark_on_a_blocks_last_frame_is_not_held_through_a_rest() {
    let (off, _) = render_chained(false);
    let (on, rested) = render_chained(true);
    let hits: Vec<usize> = (0..off.len()).filter(|&i| off[i] != 0.0).collect();
    assert_eq!(hits, [AGAIN * BLOCK], "b plays as the voice opens");
    assert!(rested > 0, "the voice rests between the marks");
    assert_eq!(on, off);
}
