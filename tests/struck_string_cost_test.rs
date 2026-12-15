//! What struck strings cost, played as an instrument: sixteen voices of a
//! development (a `sustain` into a `struck_string` of three strings), the
//! pedal held down by a slow square wave, in
//! `tests/fixtures/resting/struck_strings.json`.
//!
//! Local guards, not CI checks: timings need a quiet machine and a release
//! build.
//!
//! ```text
//! cargo test --release --test struck_string_cost_test -- --ignored --nocapture
//! ```
//!
//! The same piece through the `engine_timing` example:
//!
//! ```text
//! cargo run --release --example engine_timing -- \
//!     tests/fixtures/resting/struck_strings.json --seconds 10 --runs 5
//! ```

use std::time::{Duration, Instant};

use fugue::{Invention, RenderEngine};
use serde_json::{json, Value};

const RATE: u32 = 48_000;
const BLOCK: usize = 128;

/// The piece: sixteen notes from C2 to C5, an eighth of a second apart.
fn piece() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/resting/struck_strings.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The piece playing only the notes `keep` picks, by their place.
fn playing(keep: impl Fn(usize) -> bool) -> Invention {
    voiced(16, keep)
}

/// The piece with `voices` voices, playing only the notes `keep` picks.
fn voiced(voices: usize, keep: impl Fn(usize) -> bool) -> Invention {
    let mut piece = piece();
    piece["modules"][2]["config"]["voice_count"] = json!(voices);
    let pattern = piece["modules"][1]["config"]["pattern"]
        .as_array_mut()
        .unwrap();
    for (i, step) in pattern.iter_mut().enumerate() {
        if !keep(i) {
            *step = json!({ "note": null });
        }
    }
    Invention::from_json(&piece.to_string()).unwrap()
}

/// An engine playing `piece`, resting on.
fn engine(piece: &Invention) -> RenderEngine {
    let mut engine = RenderEngine::new(RATE);
    engine.set_resting(true);
    engine.load_invention(piece.clone()).unwrap();
    engine.set_block_size(BLOCK);
    engine
}

/// The quickest of five renders of the first `seconds` of `piece`.
fn render_time(piece: &Invention, seconds: f64) -> Duration {
    let blocks = (seconds * f64::from(RATE)) as usize / BLOCK;
    let mut block = [0.0f32; BLOCK * 2];
    (0..5)
        .map(|_| {
            let mut engine = engine(piece);
            let start = Instant::now();
            for _ in 0..blocks {
                engine.render_interleaved(&mut block).unwrap();
            }
            start.elapsed()
        })
        .min()
        .unwrap()
}

#[test]
#[ignore = "local performance check; run with --release --ignored --nocapture"]
fn sixteen_ringing_notes_render_ten_seconds_in_a_second() {
    let took = render_time(&playing(|_| true), 10.0);
    println!("sixteen notes: 10 s in {took:?}");
    assert!(took <= Duration::from_secs(1), "{took:?}");
}

#[test]
#[ignore = "local performance check; run with --release --ignored --nocapture"]
fn silent_voices_cost_almost_nothing() {
    let none = render_time(&playing(|_| false), 10.0);
    let one = render_time(&playing(|i| i == 7), 10.0);
    // The note alone, and what the fifteen voices resting beside it add.
    let alone = render_time(&voiced(1, |i| i == 7), 10.0);
    let each = one.saturating_sub(alone) / 15;
    println!(
        "no note: {none:?}; one note: {one:?} (the note alone {alone:?}, \
         each resting voice {each:?})"
    );
    assert!(none <= Duration::from_millis(50), "{none:?}");
    // An eighth of what sixteen ringing notes may take.
    assert!(one <= Duration::from_millis(125), "{one:?}");
}

/// The first second, in 20 ms frames, from which `audio` stays 80 dB under
/// its peak.
fn rung_down(audio: &[f32]) -> f64 {
    let peak = audio.iter().fold(0.0f32, |most, x| most.max(x.abs()));
    let frame = RATE as usize / 50;
    let last_loud = audio
        .chunks(frame)
        .rposition(|chunk| chunk.iter().any(|x| x.abs() > peak * 1.0e-4))
        .unwrap();
    (last_loud + 1) as f64 / 50.0
}

/// `seconds` of `piece`'s left channel, and after each block how many
/// instances rest.
fn render(piece: &Invention, seconds: f64) -> (Vec<f32>, Vec<usize>) {
    let mut engine = engine(piece);
    let mut block = [0.0f32; BLOCK * 2];
    let (mut left, mut resting) = (Vec::new(), Vec::new());
    for _ in 0..(seconds * f64::from(RATE)) as usize / BLOCK {
        engine.render_interleaved(&mut block).unwrap();
        left.extend(block.iter().step_by(2));
        resting.push(engine.resting_instances());
    }
    (left, resting)
}

#[test]
#[ignore = "local check of a long render; run with --release --ignored --nocapture"]
fn rung_down_voices_rest_with_the_pedal_down() {
    const SECONDS: f64 = 60.0;
    // Each note alone: when it has rung 80 dB under its peak.
    let alone: Vec<Vec<f32>> = (0..16)
        .map(|n| render(&playing(|i| i == n), SECONDS).0)
        .collect();
    let latest = alone
        .iter()
        .map(|audio| rung_down(audio))
        .fold(0.0, f64::max);
    // What resting a second after the 80 dB point would have cut.
    let cut = alone
        .iter()
        .map(|audio| {
            let peak = audio.iter().fold(0.0f32, |most, x| most.max(x.abs()));
            let from = ((rung_down(audio) + 1.0) * f64::from(RATE)) as usize;
            let after = audio[from..]
                .iter()
                .fold(0.0f32, |most, x| most.max(x.abs()));
            20.0 * (after / peak).log10()
        })
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(latest < SECONDS - 7.0, "every note rings down: {latest} s");
    let (_, resting) = render(&playing(|_| true), SECONDS);
    let by = ((latest + 6.0) * f64::from(RATE)) as usize / BLOCK;
    // Sixteen voices and the instance holding them.
    let all = resting.iter().position(|&n| n == 17);
    let at = all.map(|block| (block * BLOCK) as f64 / f64::from(RATE));
    println!(
        "rung down by {latest} s; resting 6 s on {}; all at {at:?} s; \
         a second after rung down, at most {cut:.1} dB under the peak plays on",
        resting[by]
    );
    // The strings still hold the aftersound when the output has rung down.
    assert_eq!(resting[by], 17, "every voice rests within six seconds");
}
