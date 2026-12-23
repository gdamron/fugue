//! A soft-clipped piece and a hash of its samples, on top of the shared
//! device rig.

use serde_json::json;

#[path = "../support/device.rs"]
mod device_rig;

pub use device_rig::*;

#[path = "../support/signal.rs"]
mod signal;

pub use signal::hash;

/// A sine through the dac's default soft clip, no gain stage.
pub fn soft_clipped_sine() -> String {
    document(
        vec![
            osc("sine", 440.0),
            json!({ "id": "dac", "type": "dac", "config": {} }),
        ],
        vec![wire("osc", "dac")],
    )
}
