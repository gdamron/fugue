//! A development instance playing several voices keeps the audio thread
//! clean, as every module type does (see `catalog`): published beside a
//! dac, wired, written through every control it exposes, ramped by a
//! scheduler, contended, and given notes its allocator hands out.

use super::catalog::exercise_in;
use super::*;

/// The development the rig declares: the bundled pad's voice.
pub(super) const VOICED: &str = "voiced_pad";

#[test]
fn a_development_playing_voices_keeps_the_audio_thread_clean() {
    let voice: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/voices/pad_voice.json"
    ))
    .unwrap();
    let rig = serde_json::json!({
        "version": "1.0.0",
        "developments": [{ "name": VOICED, "definition": voice }],
        "modules": [{ "id": "dac", "type": "dac", "config": { "soft_clip": false } }],
        "connections": []
    });
    for config in [
        serde_json::json!({ "voice_count": 4, "warmth": 900 }),
        serde_json::json!({ "voice_count": 16, "reuse_pitch": true }),
    ] {
        let reached = exercise_in(Rig::new(&rig.to_string()), VOICED, &config)
            .unwrap_or_else(|why| panic!("{config}: {why}"));
        assert!(
            reached.writes >= 4,
            "{config}: every exposed control written"
        );
        assert!(reached.scheduled > 0, "{config}: a scheduler ramped them");
        assert!(!reached.allocated);
    }
}
