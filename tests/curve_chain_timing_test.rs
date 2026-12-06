//! A local timing guard for the `curve` module: a long chain of curves
//! rendered offline for a minute of audio.
//!
//! Run it in a release build on one core, where it prints the time for each
//! axis and fails past its limit:
//!
//! ```text
//! cargo test --release --test curve_chain_timing_test -- --ignored --nocapture --test-threads=1
//! ```

use std::time::{Duration, Instant};

use fugue::{Invention, RenderEngine};
use serde_json::json;

const RATE: u32 = 48_000;
const CHAIN: usize = 400;
const SECONDS: usize = 60;
/// The most a minute of a 400-curve chain may take with the linear axis.
const LINEAR_LIMIT: Duration = Duration::from_secs(8);
/// The most it may take with the pitch axis, a first guess.
const PITCH_LIMIT: Duration = Duration::from_secs(16);

/// A sine through `CHAIN` curves of eight points each. Every curve keeps a
/// moving signal moving, so each reads a different segment every few
/// samples: the chain runs between 100 and 1000, read as Hz by the pitch
/// axis, and a last curve brings it back to a tone for the output.
fn chain(axis: &str) -> Invention {
    let (low, high) = if axis == "pitch" {
        (36.0, 96.0)
    } else {
        (100.0, 1000.0)
    };
    let points: Vec<_> = (0..8)
        .map(|n| {
            let t = f64::from(n) / 7.0;
            let wobble = if n % 2 == 0 { 0.0 } else { 0.05 };
            json!([
                low + (high - low) * t,
                100.0 + 900.0 * (t + wobble).min(1.0)
            ])
        })
        .collect();
    let (first_low, first_high) = (-1.0, 1.0);
    let mut modules = vec![
        json!({ "id": "tone", "type": "oscillator", "config": { "waveform": "sine", "frequency": 110.0 } }),
        json!({ "id": "dac", "type": "dac" }),
        json!({ "id": "c0", "type": "curve", "config": {
            "points": [[first_low, 100.0], [first_high, 1000.0]] } }),
    ];
    let mut connections =
        vec![json!({ "from": "tone", "from_port": "audio", "to": "c0", "to_port": "value" })];
    for n in 1..CHAIN {
        modules.push(json!({ "id": format!("c{n}"), "type": "curve",
                             "config": { "axis": axis, "points": points } }));
        let from = format!("c{}", n - 1);
        connections.push(json!({ "from": from, "from_port": "value", "to": format!("c{n}"), "to_port": "value" }));
    }
    modules.push(json!({ "id": "out", "type": "curve",
                         "config": { "points": [[100.0, -0.5], [1000.0, 0.5]] } }));
    connections.push(json!({ "from": format!("c{}", CHAIN - 1), "from_port": "value", "to": "out", "to_port": "value" }));
    connections
        .push(json!({ "from": "out", "from_port": "value", "to": "dac", "to_port": "audio" }));
    let document = json!({ "version": "1.0.0", "modules": modules, "connections": connections });
    Invention::from_json(&document.to_string()).unwrap()
}

fn minute(axis: &str) -> Duration {
    let mut engine = RenderEngine::new(RATE);
    engine.load_invention(chain(axis)).unwrap();
    let mut output = vec![0.0; RATE as usize * 2];
    let start = Instant::now();
    for _ in 0..SECONDS {
        engine.render_interleaved(&mut output).unwrap();
    }
    let elapsed = start.elapsed();
    std::hint::black_box(&output);
    assert!(
        output.iter().any(|sample| *sample != 0.0),
        "the chain was silent"
    );
    eprintln!("{CHAIN} curves, 8 points, axis {axis}: {SECONDS} s of audio in {elapsed:?}");
    elapsed
}

#[test]
#[ignore = "local performance check; run with --release --ignored --nocapture"]
fn a_chain_of_curves_renders_a_minute_within_its_limit() {
    let linear = minute("linear");
    let pitch = minute("pitch");
    assert!(
        linear <= LINEAR_LIMIT,
        "linear took {linear:?}, over {LINEAR_LIMIT:?}"
    );
    assert!(
        pitch <= PITCH_LIMIT,
        "pitch took {pitch:?}, over {PITCH_LIMIT:?}"
    );
}
