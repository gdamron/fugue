//! Resting changes nothing that is heard. Every playable example renders
//! the same with resting on and off, as do three voices built to rest: a
//! tremolo synced to its tempo and a drone, bit for bit, and a filter swept
//! by a free-running LFO, within -80 dBFS.

#[path = "../src/example_catalog.rs"]
#[allow(dead_code)]
mod example_catalog;

use std::thread;

use example_catalog::playable_examples;
use fugue::{Invention, RenderEngine};

const RATE: u32 = 48_000;
const BLOCK: usize = 128;
/// -80 dBFS.
const BAR: f32 = 1.0e-4;

/// `seconds` of `invention`, interleaved, and the resting instances summed
/// over its blocks.
fn render(invention: &Invention, resting: bool, seconds: usize) -> (Vec<f32>, usize) {
    let mut engine = RenderEngine::new(RATE);
    engine.set_seed(Some(7));
    engine.stub_agent_backends(true);
    engine.set_resting(resting);
    engine.load_invention(invention.clone()).unwrap();
    engine.set_block_size(BLOCK);
    let mut out = Vec::with_capacity(seconds * RATE as usize * 2);
    let mut block = [0.0f32; BLOCK * 2];
    let mut rested = 0;
    for _ in 0..seconds * RATE as usize / BLOCK {
        engine.render_interleaved(&mut block).unwrap();
        out.extend_from_slice(&block);
        rested += engine.resting_instances();
    }
    (out, rested)
}

fn biggest_difference(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .fold(0.0, |most, (a, b)| most.max((a - b).abs()))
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
                        let (off, _) = render(&invention, false, 6);
                        let (on, _) = render(&invention, true, 6);
                        let difference = biggest_difference(&on, &off);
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
    let (off, _) = render(&piece, false, 30);
    let (on, rested) = render(&piece, true, 30);
    assert!(rested > 0, "the voices rest");
    assert!(on == off, "differs by {}", biggest_difference(&on, &off));
}

#[test]
fn a_drone_renders_bit_identical() {
    let piece = fixture("drone");
    let (off, _) = render(&piece, false, 30);
    let (on, _) = render(&piece, true, 30);
    assert!(on == off, "differs by {}", biggest_difference(&on, &off));
}

#[test]
fn a_filter_swept_by_a_free_lfo_rests_within_the_bar() {
    let piece = fixture("lfo");
    let (off, _) = render(&piece, false, 30);
    let (on, rested) = render(&piece, true, 30);
    assert!(rested > 0, "the voices rest");
    let difference = biggest_difference(&on, &off);
    assert!(difference < BAR, "differs by {difference}");
}
