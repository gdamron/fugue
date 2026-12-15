//! Voices of struck strings keep the audio thread clean as they rest and
//! wake (see `catalog_voices`): one whose damper takes its strings down to
//! exact silence, and one ringing undamped whose tail retires.

use super::catalog::exercise_in;
use super::catalog_voices::voice_rig;
use super::*;
use crate::invention::development::rest::retire::{threshold, RetiringScope};
use crate::invention::development::rest::RestingScope;

/// A development whose voice strikes strings its damper silences.
const DAMPED: &str = "damped_strings_voice";

/// A development whose voice strikes strings that ring undamped.
const UNDAMPED: &str = "undamped_strings_voice";

/// Whether `type_id` is one of the developments the rigs here declare.
pub(super) fn voiced(type_id: &str) -> bool {
    matches!(type_id, DAMPED | UNDAMPED)
}

/// A voice whose gate, through a pedal, strikes struck strings of
/// `config`. It exposes the strings' `level`, whose middle holds nothing
/// ringing.
fn strings_rig(name: &str, config: serde_json::Value) -> Rig {
    let voice = serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "sus", "type": "sustain" },
            { "id": "strings", "type": "struck_string", "config": config }
        ],
        "connections": [
            { "from": "sus", "from_port": "gate", "to": "strings", "to_port": "gate" }
        ],
        "inputs": [
            { "name": "frequency", "to": "strings", "to_port": "frequency" },
            { "name": "gate", "to": "sus", "to_port": "gate" },
            { "name": "pedal", "to": "sus", "to_port": "pedal" }
        ],
        "outputs": [{ "name": "audio", "from": "strings", "from_port": "audio" }],
        "controls": [{ "name": "level", "module": "strings", "control": "level" }]
    });
    voice_rig(name, voice)
}

#[test]
fn resting_struck_string_voices_keep_the_audio_thread_clean() {
    let _on = RestingScope::enter(true);
    // A short release takes a released note to silence within the blocks
    // the voices get to rest in.
    let rig = strings_rig(DAMPED, serde_json::json!({ "release": 0.02 }));
    let config = serde_json::json!({ "voice_count": 4 });
    let reached = exercise_in(rig, DAMPED, &config).unwrap_or_else(|why| panic!("{why}"));
    assert!(reached.scheduled > 0, "a scheduler ramped them");
    assert!(!reached.allocated);
}

#[test]
fn retiring_struck_string_voices_keep_the_audio_thread_clean() {
    let _on = RestingScope::enter(true);
    // 20 dB under its peak, a tail retires within the blocks a voice gets.
    let _retiring = RetiringScope::enter(Some(threshold(20.0)));
    let rig = strings_rig(
        UNDAMPED,
        serde_json::json!({ "release": 10.0, "decay": 0.0 }),
    );
    let config = serde_json::json!({ "voice_count": 4 });
    let reached = exercise_in(rig, UNDAMPED, &config).unwrap_or_else(|why| panic!("{why}"));
    assert!(reached.retired >= 1, "tails retired: {}", reached.retired);
    assert!(!reached.allocated);
}
