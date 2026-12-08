//! The edges of resting: what reaches a resting instance between its
//! blocks. Each plays as if the instance had never rested.

use serde_json::json;

use super::rest_tests::{engine, piece, render, rester, voice, BLOCK};
use crate::Invention;

/// What `piece` plays rendered in calls of `chunks` frames, resting or not.
fn render_chunks(piece: &Invention, resting: bool, chunks: &[usize]) -> Vec<f32> {
    let mut engine = engine(piece, resting);
    let mut out = Vec::new();
    for &frames in chunks {
        let mut block = vec![0.0f32; frames * 2];
        engine.render_interleaved(&mut block).unwrap();
        out.extend(block.iter().step_by(2));
    }
    out
}

/// A voice that rests after a one-frame silent block, following a full
/// block that played: the next full block it sleeps through is silent on
/// every frame, as it would be awake.
#[test]
fn a_short_silent_block_leaves_nothing_stale_behind() {
    let gate = piece(
        voice(json!([rester("out", "gate")]), json!([]), Some("out")),
        json!([]),
    );
    let (off, _) = render(&gate, false, 100);
    let falls = (1..off.len())
        .find(|&i| off[i - 1] != 0.0 && off[i] == 0.0)
        .unwrap();
    assert!(falls > BLOCK, "the gate falls after a whole block");
    let mut chunks = vec![falls - BLOCK, BLOCK, 1];
    chunks.extend([BLOCK; 20]);
    let off = render_chunks(&gate, false, &chunks);
    let on = render_chunks(&gate, true, &chunks);
    assert_eq!(on, off);
}
