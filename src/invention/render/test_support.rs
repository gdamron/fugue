//! What the offline render's tests share.

use super::RenderEngine;
use crate::control_request::Timeline;
use crate::invention::manual_backend::{start_pumped, Pump, SAMPLE_RATE};
use crate::modules::dac::device_sample;
use crate::modules::Clock;
use crate::rpc::{EditWhen, RequestStatus, StructuralEdit};
pub(super) use crate::test_support::edits::next_bar;
use crate::{ControlValue, ControlWrite, ControlWriteIntent, Invention, RunningInvention};

/// The device's callback size, which is also the graph's block size.
pub(super) const BLOCK: usize = 64;

/// A batch of edits, from the JSON a host sends.
pub(super) fn edits(json: &str) -> Vec<StructuralEdit> {
    serde_json::from_str(json).unwrap()
}

/// A render with `document` loaded.
pub(super) fn loaded(document: &str) -> RenderEngine {
    let mut engine = RenderEngine::new(SAMPLE_RATE);
    engine.load_json(document).unwrap();
    engine
}

/// `frames` frames of `engine`, interleaved.
pub(super) fn render_frames(engine: &mut RenderEngine, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; 2 * frames];
    engine.render_interleaved(&mut out).unwrap();
    out
}

/// `blocks` blocks of `engine`, interleaved.
pub(super) fn render(engine: &mut RenderEngine, blocks: usize) -> Vec<f32> {
    render_frames(engine, blocks * BLOCK)
}

/// The live engine playing `document` on a backend driven by hand.
pub(super) fn daemon_of(document: &str) -> (RunningInvention, Pump) {
    start_pumped(Invention::from_json(document).unwrap())
}

/// `blocks` blocks of the live engine's mix, interleaved, before the device
/// clamps it.
pub(super) fn pumped(pump: &Pump, blocks: usize) -> Vec<f32> {
    let (left, right) = pump.render_stereo(blocks);
    let frames = left.into_iter().zip(right);
    frames.flat_map(|(l, r)| [l, r]).collect()
}

/// [`pumped`], as the device receives it.
pub(super) fn daemon_render(pump: &Pump, blocks: usize) -> Vec<f32> {
    pumped(pump, blocks)
        .into_iter()
        .map(device_sample)
        .collect()
}

/// The first frame two interleaved renders differ on, bit for bit.
pub(super) fn first_difference(a: &[f32], b: &[f32]) -> Option<usize> {
    assert_eq!(a.len(), b.len());
    let first = a
        .iter()
        .zip(b)
        .position(|(a, b)| a.to_bits() != b.to_bits());
    first.map(|at| at / 2)
}

/// The frequency `document` holds for `module_id`, if it has that module.
pub(super) fn recorded(document: Option<Invention>, module_id: &str) -> Option<f64> {
    let document = document.unwrap();
    let module = document.modules.iter().find(|m| m.id == module_id)?;
    module.config["frequency"].as_f64()
}

/// A clock at `bpm` stepping `fillers` empty schedulers and then `sched`,
/// playing `schedule`; the beat gate through the mixer is the only audio.
/// Past the drain's room, `sched` plays its schedule itself.
pub(super) fn scheduled(bpm: f32, fillers: usize, schedule: &str) -> String {
    let mut modules = vec![
        format!(r#"{{"id":"clock","type":"clock","config":{{"bpm":{bpm}}}}}"#),
        r#"{"id":"mix","type":"mixer","config":{"channel_count":1}}"#.to_string(),
    ];
    let mut connections = vec![
        r#"{"from":"clock","from_port":"beat","to":"mix","to_port":"audio.0"}"#.to_string(),
        r#"{"from":"mix","from_port":"audio_left","to":"dac","to_port":"audio_left"}"#.to_string(),
    ];
    let schedulers = (0..fillers)
        .map(|i| (format!("f{i}"), "[]"))
        .chain([("sched".into(), schedule)]);
    for (id, schedule) in schedulers {
        modules.push(format!(
            r#"{{"id":"{id}","type":"control_scheduler","config":{{"schedule":{schedule}}}}}"#
        ));
        connections.push(format!(
            r#"{{"from":"clock","from_port":"beat","to":"{id}","to_port":"clock"}}"#
        ));
    }
    modules.push(r#"{"id":"dac","type":"dac","config":{"soft_clip":false}}"#.to_string());
    format!(
        r#"{{"version":"1.0.0","modules":[{}],"connections":[{}]}}"#,
        modules.join(","),
        connections.join(",")
    )
}

/// A pad of `voices` voices, made by a development, playing an arpeggio.
pub(super) fn pad(voices: usize) -> String {
    let definition: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/voices/pad_voice.json"
    ))
    .unwrap();
    serde_json::json!({
        "version": "1.0.0",
        "developments": [{ "name": "pad", "definition": definition }],
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 240.0 } },
            { "id": "seq", "type": "step_sequencer", "config": {
                "root_note": 48, "step_count": 4, "gate_length": 0.9,
                "pattern": [{ "note": 0 }, { "note": 4 }, { "note": 7 }, { "note": 11 }] } },
            { "id": "pad", "type": "pad", "config": { "voice_count": voices, "warmth": 900.0 } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "clock", "from_port": "beat", "to": "seq", "to_port": "clock" },
            { "from": "seq", "from_port": "frequency", "to": "pad", "to_port": "frequency" },
            { "from": "seq", "from_port": "gate", "to": "pad", "to_port": "gate" },
            { "from": "pad", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    })
    .to_string()
}

/// A sine under a clock keeping bars at 480 BPM: a bar every 24,000
/// samples.
pub(super) const CLOCKED_SINE: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "clock", "type": "clock", "config": { "bpm": 480.0 } },
        { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

/// Blocks into the first bar, where each write is made.
pub(super) const LEAD_IN: usize = 100;
/// Blocks rendered after it: past the second downbeat.
pub(super) const AFTER: usize = 24_000 / BLOCK + 8;

/// A render of [`CLOCKED_SINE`].
pub(super) fn engine() -> RenderEngine {
    loaded(CLOCKED_SINE)
}

/// The live engine playing [`CLOCKED_SINE`].
pub(super) fn daemon() -> (RunningInvention, Pump) {
    daemon_of(CLOCKED_SINE)
}

/// The sample [`CLOCKED_SINE`]'s clock reaches beat `beat` on.
pub(super) fn beat_sample(beat: f64) -> u64 {
    let mut clock = Clock::new(SAMPLE_RATE, 480.0);
    (0..)
        .find(|_| {
            clock.tick();
            clock.position() >= beat
        })
        .unwrap()
}

/// Swaps the sine for a square at the same pitch.
pub(super) const SWAP: &str = r#"[{"op":"swap_module","id":"osc","module_type":"oscillator",
    "config":{"waveform":"square","frequency":220.0}}]"#;
/// Adds a second voice an octave down, wired to the output.
pub(super) const ADD: &str = r#"[
    {"op":"add_module","id":"low","module_type":"oscillator","config":{"frequency":110.0}},
    {"op":"connect","from":"low","from_port":"audio","to":"dac","to_port":"audio"}
]"#;

/// An authored write of `value` to `key` of `module_id`.
pub(super) fn author(module_id: &str, key: &str, value: impl Into<ControlValue>) -> ControlWrite {
    ControlWrite {
        intent: ControlWriteIntent::Author,
        ..ControlWrite::new(module_id, key, value.into())
    }
}

/// Each kind of time an edit lands at, and the sample it lands on where that is plain.
pub(super) fn whens() -> [(EditWhen, Option<u64>); 5] {
    let now = (LEAD_IN * BLOCK) as u64;
    [
        (EditWhen::AtSample { sample: now + 1000 }, Some(now + 1000)),
        (EditWhen::AfterSamples { samples: 777 }, None),
        (
            EditWhen::AfterBeats {
                beats: 1.0,
                clock: None,
            },
            None,
        ),
        (
            EditWhen::NextBeat {
                every: 2.0,
                offset: 0.0,
                clock: Some("clock".into()),
            },
            Some(beat_sample(2.0)),
        ),
        (next_bar(), Some(beat_sample(4.0))),
    ]
}

/// The status without its id: the daemon also numbers its writes.
pub(super) fn unnumbered(status: RequestStatus) -> RequestStatus {
    RequestStatus {
        id: String::new(),
        ..status
    }
}
