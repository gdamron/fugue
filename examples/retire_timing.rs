//! How long the block takes in which eight resonator voices retire their
//! tails together, against the block in which the same eight fall asleep by
//! themselves (retiring off), on the native engine:
//!
//! ```text
//! cargo run --release --example retire_timing -- [--runs N] [--model modal|sympathetic_strings|delay|reverb]
//! ```
//!
//! `--model delay` times eight voices each striking a delay a minute long
//! (`time` 0.3 s, feedback 0.3) instead: clearing a line that long must
//! cost no more than a short one. A delay never falls silent by itself
//! within the render, so it runs with retiring on only, and the block the
//! eight retire in is weighed against the blocks in which they ring.
//! `--model reverb` does the same for eight reverbs (the largest room,
//! RT60 under 1.5 s), whose forty lines each are emptied as they retire.
//!
//! Eight development instances, each a voice that strikes a resonator
//! (damping 0.3) through `audio` with a short burst at about -20 dBFS, share
//! one gate that strikes them all at once. With retiring on, all eight
//! retire in one block; with it off, all eight fall asleep by themselves in
//! one block (their loops under the sleep level for 0.1 s), and rest a few
//! blocks later. Each run times every 128-frame block of 4 s (24 s for the
//! sympathetic strings). It prints, per
//! run and as medians:
//!
//! - `event_ms`: the slower of the block the eight retired in and the one
//!   after it (on), or of the last block that sounded and the one before it
//!   (off): a voice that falls asleep plays out the 24 frames it rendered
//!   last, then exact silence, so it fell asleep in one of those two;
//! - `deciding_ms` (on only): the block before the eight retired, in which
//!   they were found past hearing (they are cleared as the next starts);
//! - `ringing_ms`: the median block while all eight ring, for scale.

use std::error::Error;
use std::time::Instant;

use fugue::RenderEngine;
use serde_json::{json, Value};

const RATE: u32 = 48_000;
const BLOCK: usize = 128;
const VOICES: usize = 8;

/// The module each voice strikes, as a document module with id `res`.
fn ringing(model: &str) -> Value {
    match model {
        "delay" => json!({ "id": "res", "type": "delay",
            "config": { "max_time": 60.0, "time": 0.3, "feedback": 0.3 } }),
        "reverb" => json!({ "id": "res", "type": "reverb",
            "config": { "room_size": 1.0, "decay": 0.087 } }),
        _ => json!({ "id": "res", "type": "resonator", "config": { "model": model,
            "damping": 0.3, "brightness": 0.3, "frequency": 220.0 } }),
    }
}

/// The port `model` is struck at and plays from.
fn port(model: &str) -> &'static str {
    match model {
        "reverb" => "audio_left",
        _ => "audio",
    }
}

/// Whether `model` rings only by retiring within the render, so is timed
/// with retiring on alone.
fn retires_only(model: &str) -> bool {
    matches!(model, "delay" | "reverb")
}

/// How long one run renders, in seconds: long enough for the tails to
/// retire, or fall asleep.
fn seconds(model: &str) -> f64 {
    match model {
        "modal" | "reverb" => 4.0,
        // A minute-long line retires a minute after its last loud repeat.
        "delay" => 64.0,
        // The sympathetic strings ring for about twenty seconds.
        _ => 24.0,
    }
}

fn piece(model: &str) -> Value {
    let voice = json!({ "version": "1.0.0",
        "modules": [
            { "id": "env", "type": "adsr", "config": {
                "attack": 0.001, "decay": 0.02, "sustain": 0.0, "release": 0.02 } },
            { "id": "vca", "type": "vca" },
            { "id": "trim", "type": "vca", "config": { "level": 0.1 } },
            { "id": "osc", "type": "oscillator",
                "config": { "waveform": "sine", "frequency": 660.0 } },
            ringing(model)
        ],
        "connections": [
            { "from": "env", "from_port": "envelope", "to": "vca", "to_port": "level" },
            { "from": "osc", "from_port": "audio", "to": "trim", "to_port": "audio" },
            { "from": "trim", "from_port": "audio", "to": "vca", "to_port": "audio" },
            { "from": "vca", "from_port": "audio", "to": "res", "to_port": port(model) }
        ],
        "inputs": [{ "name": "gate", "to": "env", "to_port": "gate" }],
        "outputs": [{ "name": "audio", "from": "res", "from_port": port(model) }] });
    let mut modules = vec![
        // One strike, then 28 s of nothing; for the delay, whose render is
        // longer, 64 s.
        json!({ "id": "clock", "type": "clock", "config": { "bpm": if retires_only(model) { 7.5 } else { 15.0 } } }),
        json!({ "id": "seq", "type": "step_sequencer", "config": { "step_count": 8,
            "gate_length": 0.1, "pattern": [{ "note": 0 }, { "note": null }, { "note": null },
                { "note": null }, { "note": null }, { "note": null }, { "note": null },
                { "note": null }] } }),
        json!({ "id": "dac", "type": "dac", "config": { "soft_clip": false } }),
    ];
    let mut connections =
        vec![json!({ "from": "clock", "from_port": "beat", "to": "seq", "to_port": "clock" })];
    for v in 0..VOICES {
        let id = format!("v{v}");
        modules.push(json!({ "id": id, "type": "struck" }));
        connections
            .push(json!({ "from": "seq", "from_port": "gate", "to": id, "to_port": "gate" }));
        // Eight voices at -20 dBFS summed stay under full scale.
        connections.push(json!({ "from": id, "from_port": "audio", "to": "dac",
            "to_port": "audio_left" }));
    }
    json!({ "version": "1.0.0",
        "developments": [{ "name": "struck", "definition": voice }],
        "modules": modules, "connections": connections })
}

/// One timed render: the event block, the deciding block (on) and the
/// median ringing block, in ms.
fn run(json: &str, seconds: f64, retiring: bool) -> Result<[f64; 3], Box<dyn Error>> {
    let mut engine = RenderEngine::new(RATE);
    engine.set_retiring(retiring);
    engine.load_json(json)?;
    engine.set_block_size(BLOCK);
    let mut buffer = [0.0f32; BLOCK * 2];
    let blocks = (seconds * f64::from(RATE)) as usize / BLOCK;
    let (mut times, mut retired, mut resting) = (Vec::new(), Vec::new(), Vec::new());
    let mut sounded = 0;
    for _ in 0..blocks {
        let start = Instant::now();
        engine.render_interleaved(&mut buffer)?;
        times.push(start.elapsed().as_secs_f64() * 1000.0);
        retired.push(engine.tails_retired());
        resting.push(engine.resting_instances());
        if buffer.iter().any(|&x| x != 0.0) {
            sounded = times.len() - 1;
        }
    }
    if !resting.iter().any(|&n| n >= VOICES) {
        return Err("the voices never rested".into());
    }
    let mut deciding = 0.0;
    let event = if retiring {
        let at =
            (retired.iter().position(|&n| n >= VOICES as u64)).ok_or("the tails never retired")?;
        if retired[at] != VOICES as u64 || (at > 0 && retired[at - 1] != 0) {
            return Err("the eight did not retire in one block".into());
        }
        deciding = times[at - 1];
        times[at].max(times[at + 1])
    } else {
        times[sounded].max(times[sounded - 1])
    };
    // While the eight ring: from 0.2 s on, a second's worth.
    let ringing = median(times[blocks / 20..blocks / 20 + 375].to_vec());
    Ok([event, deciding, ringing])
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (mut runs, mut model) = (15usize, "modal".to_string());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => runs = args.next().ok_or("--runs N")?.parse()?,
            "--model" => model = args.next().ok_or("--model NAME")?,
            _ => return Err(format!("unknown option {arg}").into()),
        }
    }
    let json = piece(&model).to_string();
    let seconds = seconds(&model);
    let (mut on, mut off) = (Vec::new(), Vec::new());
    for n in 0..runs {
        let order = if n % 2 == 0 {
            [true, false]
        } else {
            [false, true]
        };
        for retiring in order {
            if !retiring && retires_only(&model) {
                continue;
            }
            let [event, deciding, ringing] = run(&json, seconds, retiring)?;
            println!(
                "{}",
                json!({ "retiring": retiring, "run": n, "event_ms": event,
                    "deciding_ms": deciding, "ringing_ms": ringing })
            );
            if retiring { &mut on } else { &mut off }.push([event, deciding, ringing]);
        }
    }
    let summary = |runs: &[[f64; 3]]| {
        json!({
            "event_ms": median(runs.iter().map(|r| r[0]).collect()),
            "deciding_ms": median(runs.iter().map(|r| r[1]).collect()),
            "ringing_ms": median(runs.iter().map(|r| r[2]).collect()),
        })
    };
    println!(
        "{}",
        json!({ "summary": { "model": model, "on": summary(&on), "off": (!off.is_empty()).then(|| summary(&off)) } })
    );
    Ok(())
}
