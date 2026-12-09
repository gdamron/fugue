//! A note wakes a resting sample voice on its own frame: gates landing on
//! frame 0, 1, 63 and 127 of a 128-frame block, each after a block in which
//! every voice rested, play as they do with resting off.
//!
//! The gate is a clock's beat, whose rising edges fall where its tempo puts
//! them: a period near `96_000 + n` frames (96,000 is 750 blocks) puts the
//! edge after the opening one near frame `n` of a block. The beat is also
//! sent to the right channel, where the test reads the frame each gate
//! rose on, and picks the tempo that lands it on the frame meant.

use std::path::PathBuf;
use std::sync::OnceLock;

use fugue::{Invention, RenderEngine};
use serde_json::json;

const RATE: u32 = 48_000;
const BLOCK: usize = 128;

/// A 0.3 s decaying tone, written once for the test process.
fn tone() -> &'static str {
    static PATH: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = PATH.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for n in 0..RATE as usize * 3 / 10 {
            let t = n as f32 / RATE as f32;
            let value = (t * 330.0 * std::f32::consts::TAU).sin() * (-t * 12.0).exp();
            writer.write_sample(value * 0.5).unwrap();
        }
        writer.finalize().unwrap();
        (dir, path)
    });
    path.to_str().unwrap()
}

/// Four voices of a one-shot sample player under an envelope, gated by a
/// clock beating every `period` frames (a fraction of one, as a tempo
/// is), the beat itself on the right channel.
fn beating_every(period: f64) -> Invention {
    let voice = json!({ "version": "1.0.0",
        "modules": [
            { "id": "sus", "type": "sustain" },
            { "id": "env", "type": "adsr", "config": { "attack": 0.005, "release": 0.1 } },
            { "id": "vca", "type": "vca" },
            { "id": "src", "type": "sample_player", "config": { "asset": tone() } }
        ],
        "connections": [
            { "from": "sus", "from_port": "gate", "to": "env", "to_port": "gate" },
            { "from": "sus", "from_port": "gate", "to": "src", "to_port": "play" },
            { "from": "src", "from_port": "audio_left", "to": "vca", "to_port": "audio" },
            { "from": "env", "from_port": "envelope", "to": "vca", "to_port": "level" }
        ],
        "inputs": [{ "name": "gate", "to": "sus", "to_port": "gate" }],
        "outputs": [{ "name": "audio", "from": "vca", "from_port": "audio" }] });
    let piece = json!({ "version": "1.0.0",
        "developments": [{ "name": "sampled", "definition": voice }],
        "modules": [
            { "id": "clock", "type": "clock",
              "config": { "bpm": f64::from(RATE) * 60.0 / period } },
            { "id": "v", "type": "sampled", "config": { "voice_count": 4 } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "clock", "from_port": "beat", "to": "v", "to_port": "gate" },
            { "from": "v", "from_port": "audio", "to": "dac", "to_port": "audio_left" },
            { "from": "clock", "from_port": "beat", "to": "dac", "to_port": "audio_right" }
        ] });
    Invention::from_json(&piece.to_string()).unwrap()
}

/// The voices, and the instance holding them, all resting.
const ALL_RESTING: usize = 5;

/// `seconds` of `piece`, and how many instances rested in each block.
fn render(piece: &Invention, resting: bool, seconds: f64) -> (Vec<f32>, Vec<usize>) {
    let mut engine = RenderEngine::new(RATE);
    engine.set_seed(Some(7));
    engine.set_resting(resting);
    engine.load_invention(piece.clone()).unwrap();
    engine.set_block_size(BLOCK);
    let (mut out, mut rested) = (Vec::new(), Vec::new());
    let mut block = [0.0f32; BLOCK * 2];
    for _ in 0..(seconds * f64::from(RATE)) as usize / BLOCK {
        engine.render_interleaved(&mut block).unwrap();
        out.extend_from_slice(&block);
        rested.push(engine.resting_instances());
    }
    (out, rested)
}

/// The frames the beat rose on, from its trace on the right channel.
fn rising_edges(out: &[f32]) -> Vec<usize> {
    let right: Vec<f32> = out.iter().skip(1).step_by(2).copied().collect();
    (0..right.len())
        .filter(|&i| right[i] > 0.5 && (i == 0 || right[i - 1] <= 0.5))
        .collect()
}

/// The period whose gate after the opening one lands on frame `offset` of
/// a block: the tempo is a float, so the frame it rounds to is read off a
/// short render, not worked out.
fn period_landing_on(offset: usize) -> f64 {
    (-12..=12)
        .map(|nudge| 96_000.0 + offset as f64 + f64::from(nudge) * 0.25)
        .find(|&period| {
            let (out, _) = render(&beating_every(period), false, 2.2);
            let edges = rising_edges(&out);
            edges.get(1).is_some_and(|frame| frame % BLOCK == offset)
        })
        .unwrap_or_else(|| panic!("no tempo lands a gate on frame {offset} of a block"))
}

/// Gates landing on frame `offset` of a block each wake a voice when every
/// voice rested in the block before, play their sample, and the piece plays
/// as it does not resting.
fn lands_on(offset: usize) {
    let piece = beating_every(period_landing_on(offset));
    let (on, rested) = render(&piece, true, 9.0);
    let (off, _) = render(&piece, false, 9.0);
    let later: Vec<usize> = (rising_edges(&on).into_iter())
        .filter(|&frame| frame > RATE as usize)
        .collect();
    assert!(later.len() >= 3, "gates after the first note: {later:?}");
    assert_eq!(later[0] % BLOCK, offset, "the gate lands on frame {offset}");
    // Each gate plays its sample on the left, within 50 ms.
    let left: Vec<f32> = off.iter().step_by(2).copied().collect();
    for &frame in &later {
        let heard = left[frame..frame + RATE as usize / 20].iter();
        assert!(
            heard.fold(0.0f32, |most, x| most.max(x.abs())) > 0.05,
            "the note at {frame} plays"
        );
    }
    assert!(
        on == off,
        "a gate on frame {offset} plays differently resting"
    );
    for &frame in &later {
        let block = frame / BLOCK;
        assert_eq!(
            rested[block - 1],
            ALL_RESTING,
            "every voice rests in the block before the gate on frame {frame}"
        );
    }
}

#[test]
fn a_note_on_the_first_frame_of_a_block_wakes_a_resting_voice_on_time() {
    lands_on(0);
}

#[test]
fn a_note_on_the_second_frame_of_a_block_wakes_a_resting_voice_on_time() {
    lands_on(1);
}

#[test]
fn a_note_on_frame_63_of_a_block_wakes_a_resting_voice_on_time() {
    lands_on(63);
}

#[test]
fn a_note_on_the_last_frame_of_a_block_wakes_a_resting_voice_on_time() {
    lands_on(127);
}
