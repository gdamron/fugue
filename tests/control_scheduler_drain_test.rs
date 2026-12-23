//! A top-level scheduler is played by the graph's request drain, offline
//! and live alike: the curated example renders the same samples both ways.

use fugue::{Invention, RenderEngine};

#[path = "support/pump.rs"]
mod pump;

use pump::{BLOCK, RATE as SAMPLE_RATE};

fn offline(doc: Invention, blocks: usize) -> Vec<f32> {
    let mut engine = RenderEngine::new(SAMPLE_RATE);
    engine.load_invention(doc).unwrap();
    engine.set_block_size(BLOCK);
    let mut out = vec![0.0f32; blocks * BLOCK * 2];
    engine.render_interleaved(&mut out).unwrap();
    out
}

fn live(doc: Invention, blocks: usize) -> Vec<f32> {
    let (running, pump) = pump::play(doc);
    let out = pump.interleaved(blocks);
    running.stop();
    out
}

#[test]
fn the_curated_example_plays_the_same_samples_offline_and_live() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/control_scheduler.json"
    );
    let doc = Invention::from_file(path).unwrap();
    // 40 beats at 120 bpm, then 90: past the tempo change at step 24 and
    // both hairpins.
    let blocks = SAMPLE_RATE as usize * 22 / BLOCK;
    let rendered = offline(doc.clone(), blocks);
    let heard = live(doc, blocks);
    assert!(rendered.iter().any(|&sample| sample != 0.0));
    let first = rendered.iter().zip(&heard).position(|(a, b)| a != b);
    assert_eq!(first, None, "offline and live differ from this sample on");
}
