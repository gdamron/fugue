//! Which zones a planned instrument's notes reach: a private copy of the
//! piece, built with every instrument's zones pending, runs silently for
//! one turn of its lanes, and each instrument notes the zones its notes
//! resolve to. Zone choice depends only on a note's pitch and velocity, so
//! the copy needs no recording loaded and no audio kept.

use std::collections::HashMap;

use crate::invention::format::Invention;
use crate::invention::render::RenderEngine;

/// Frames rendered at a time.
const CHUNK: usize = 512;

/// The zones each instrument of `document` reached in its first `seconds`
/// at `sample_rate`, under the invention seed `seed`, by where it is in
/// the piece; `None` when the copy does not build or render.
pub(super) fn run(
    document: &Invention,
    sample_rate: u32,
    seed: Option<u64>,
    seconds: f64,
) -> Option<HashMap<String, Vec<bool>>> {
    let mut copy = RenderEngine::new(sample_rate);
    copy.set_seed(seed);
    let (loaded, registered) = super::collect(|| {
        copy.load_invention(document.clone())
            .map_err(|e| e.to_string())
    });
    loaded.ok()?;
    // A step past the turn, so a last note's rising edge is in.
    let frames = ((seconds + 0.1) * f64::from(sample_rate)).ceil() as usize;
    let mut buffer = vec![0.0f32; CHUNK * 2];
    let mut done = 0;
    while done < frames {
        let n = CHUNK.min(frames - done);
        copy.render_interleaved(&mut buffer[..n * 2]).ok()?;
        done += n;
    }
    let mut reached: HashMap<String, Vec<bool>> = HashMap::new();
    for entry in registered {
        let zones = entry.loads.reached();
        let merged = reached
            .entry(entry.path)
            .or_insert_with(|| vec![false; zones.len()]);
        if merged.len() != zones.len() {
            return None;
        }
        for (merged, zone) in merged.iter_mut().zip(zones) {
            *merged |= zone;
        }
    }
    Some(reached)
}
