//! Resting changes nothing that is heard. Every playable example renders
//! the same with resting on and off, as do three voices built to rest: a
//! tremolo synced to its tempo and a drone, bit for bit, and a filter swept
//! by a free-running LFO, within -80 dBFS.

#[path = "../src/example_catalog.rs"]
#[allow(dead_code)]
mod example_catalog;
#[path = "support/resting.rs"]
mod resting;
#[path = "support/signal.rs"]
mod signal;

use std::thread;

use example_catalog::playable_examples;
use fugue::Invention;
use resting::{blocks_rested, engine, render_with};
use signal::max_diff;

/// -80 dBFS.
const BAR: f32 = 1.0e-4;

/// Renders with no agent backend contacted.
fn render(piece: &Invention, resting: bool, seconds: f64) -> (Vec<f32>, Vec<usize>) {
    let mut engine = engine();
    engine.stub_agent_backends(true);
    engine.set_resting(resting);
    render_with(engine, piece, seconds)
}

fn fixture(name: &str) -> Invention {
    let path = format!(
        "{}/tests/fixtures/resting/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    Invention::from_file(&path).unwrap_or_else(|err| panic!("{name}: {err}"))
}

#[test]
fn every_playable_example_sounds_the_same_resting() {
    let examples = playable_examples();
    assert!(examples.len() > 20, "{} examples", examples.len());
    let failures: Vec<String> = thread::scope(|scope| {
        let runs: Vec<_> = examples
            .chunks(examples.len().div_ceil(4))
            .map(|chunk| {
                scope.spawn(move || {
                    let mut failures = Vec::new();
                    for example in chunk {
                        let path = example.path();
                        let invention = Invention::from_file(path.to_str().unwrap()).unwrap();
                        let (off, _) = render(&invention, false, 6.0);
                        let (on, _) = render(&invention, true, 6.0);
                        let difference = max_diff(&on, &off);
                        if difference >= BAR {
                            failures.push(format!("{}: {difference}", example.file_name));
                        }
                    }
                    failures
                })
            })
            .collect();
        runs.into_iter()
            .flat_map(|run| run.join().unwrap())
            .collect()
    });
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn a_tempo_synced_tremolo_rests_and_renders_bit_identical() {
    let piece = fixture("synced");
    let (off, _) = render(&piece, false, 30.0);
    let (on, rested) = render(&piece, true, 30.0);
    assert!(blocks_rested(&rested) > 0, "the voices rest");
    assert!(on == off, "differs by {}", max_diff(&on, &off));
}

#[test]
fn a_drone_renders_bit_identical() {
    let piece = fixture("drone");
    let (off, _) = render(&piece, false, 30.0);
    let (on, _) = render(&piece, true, 30.0);
    assert!(on == off, "differs by {}", max_diff(&on, &off));
}

#[test]
fn a_filter_swept_by_a_free_lfo_rests_within_the_bar() {
    let piece = fixture("lfo");
    let (off, _) = render(&piece, false, 30.0);
    let (on, rested) = render(&piece, true, 30.0);
    assert!(blocks_rested(&rested) > 0, "the voices rest");
    let difference = max_diff(&on, &off);
    assert!(difference < BAR, "differs by {difference}");
}
