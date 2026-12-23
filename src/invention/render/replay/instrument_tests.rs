//! A replay finishes a late note off before the late release due after it
//! applies, as the live session did: the note fades over the release in
//! force at its own sample, live and in the replay alike.

use crate::control_request::{RtValue, When};
use crate::test_support::sampler::wav;
use crate::RequestLog;

use super::test_support::{first_difference, replayed, Session, BLOCK};

/// A sample instrument with a 1 ms release, its zone a second of half
/// scale at `asset`, into the DAC.
fn doc(asset: &str) -> String {
    serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "inst", "type": "sample_instrument", "config": {
                "release": 0.001,
                "zones": [{ "root_note": 60, "key_range": [0, 127], "asset": asset }]
            } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "inst", "from_port": "audio_left", "to": "dac", "to_port": "audio_left" }
        ]
    })
    .to_string()
}

/// A live session: note 60 held, then, both late, its note off and a
/// one-second release due two samples after it. Returns the log and what
/// played.
fn live_session(doc: &str) -> (RequestLog, Vec<f32>) {
    let mut session = Session::start(doc);
    let note = 60.0.into();
    session
        .running
        .set_control("inst", "note_on", note)
        .unwrap();
    session.play(10);
    let now = 10 * BLOCK as u64;
    let live = &session.running.live;
    let late = |key, value, due| {
        live.submit_logged(
            ("inst", key),
            RtValue::F32(value),
            When::AtSample(due),
            None,
        );
    };
    late("note_off", 60.0, now - 4);
    late("release", 1.0, now - 2);
    session.play(10);
    session.finish()
}

#[test]
fn a_replay_finishes_a_late_note_off_before_a_later_late_release() {
    let dir = tempfile::tempdir().unwrap();
    let doc = doc(&wav(dir.path(), "a.wav", 44_100));
    let (log, played) = live_session(&doc);
    let left = |frame: usize| played[2 * frame];
    assert!(left(10 * BLOCK - 1) > 0.4, "held: {}", left(10 * BLOCK - 1));
    assert_eq!(left(20 * BLOCK - 1), 0.0, "the old release ended it");
    let replayed = replayed(&doc, &log, &played);
    assert_eq!(first_difference(&played, &replayed), None);
}
