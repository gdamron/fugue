//! Which zones a planned instrument's notes reach: a private copy of the
//! piece's modules that play them, built with every instrument's zones
//! pending, runs silently for one turn of its lanes, and each instrument
//! notes the zones its notes resolve to. Nothing else of the piece is in
//! the copy, so nothing it records or streams starts twice. Zone choice
//! depends only on a note's pitch and velocity, so the copy needs no
//! recording loaded and no audio kept.

use std::collections::{HashMap, HashSet};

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
        super::as_planning(|| {
            copy.load_invention(document.clone())
                .map_err(|e| e.to_string())
        })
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

/// The copy of `document` [`run`] plays: only the modules in `keep`, and a
/// `dac` pulling the `holders` (the piece's modules holding the planned
/// instruments) by the outputs the piece takes from them.
pub(super) fn pruned(
    document: &Invention,
    keep: &HashSet<String>,
    holders: &HashSet<String>,
) -> Option<Invention> {
    let mut copy = document.clone();
    copy.modules.retain(|spec| keep.contains(&spec.id));
    let kept = |id: &str| keep.contains(id);
    let mut out = String::from("planning_out");
    while document.modules.iter().any(|spec| spec.id == out) {
        out.push('_');
    }
    let pulled: Vec<serde_json::Value> = (document.connections.iter())
        .filter(|connection| holders.contains(&connection.from) && !kept(&connection.to))
        .map(|connection| {
            serde_json::json!({
                "from": connection.from,
                "from_port": connection.from_port,
                "to": out,
                "to_port": "audio_left",
            })
        })
        .collect();
    copy.connections
        .retain(|connection| kept(&connection.from) && kept(&connection.to));
    copy.modules
        .push(serde_json::from_value(serde_json::json!({ "id": out, "type": "dac" })).ok()?);
    for connection in pulled {
        copy.connections
            .push(serde_json::from_value(connection).ok()?);
    }
    copy.inputs.clear();
    copy.outputs.clear();
    copy.controls.clear();
    copy.shown_controls.clear();
    copy.layout = Default::default();
    copy.main_clock = copy.main_clock.filter(|clock| kept(clock));
    Some(copy)
}
