//! A drum kit and a sampled instrument played by hand while their piece is
//! paused: every hit is dropped, rather than all of them sounding at once
//! as the piece resumes.

use fugue::rpc::{ControlRequestState, ControlTiming, ControlWhen};
use fugue::{ControlValue, ControlWrite};
use serde_json::{json, Value};

#[path = "support/document.rs"]
mod doc_parts;
#[path = "support/either_way.rs"]
mod either_way;
#[path = "support/signal.rs"]
mod signal;
#[path = "support/wav.rs"]
mod wav;

use doc_parts::wire;
use either_way::{Mode, Rig, BLOCK, MODES, RATE};

/// What each sample holds, for a second.
const LEVEL: f32 = 0.1;

/// Each module with the control that plays it and four hits on it, all on
/// samples in `folder`.
fn played_by_hand(folder: &std::path::Path) -> [(Value, &'static str, [ControlValue; 4]); 2] {
    let hit = folder.join("hit.wav");
    wav::write(&hit, std::iter::repeat_n(LEVEL, RATE as usize));
    let asset = json!({ "path": hit });
    let slots = ["36", "38", "42", "ride"].map(
        |key| json!({ "key": key.parse().map_or(json!(key), |n: u32| json!(n)), "asset": asset }),
    );
    let zone = json!({ "root_note": 60, "key_range": [0, 127], "asset": asset });
    [
        (
            json!({ "id": "hand", "type": "sample_kit", "config": { "samples": slots } }),
            "play",
            ["36", "38", "42", "ride"].map(Into::into),
        ),
        (
            json!({ "id": "hand", "type": "sample_instrument",
                "config": { "voice_count": 8, "release": 0.01, "zones": [zone] } }),
            "note_on",
            [60.0, 64.0, 67.0, 72.0].map(Into::into),
        ),
    ]
}

fn start(mode: Mode, module: &Value) -> Rig {
    let dac = json!({ "id": "dac", "type": "dac", "config": { "soft_clip": false } });
    let piece = json!({ "version": "1.0.0", "modules": [module, dac],
        "connections": [
            wire("hand.audio_left", "dac.audio_left"),
            wire("hand.audio_right", "dac.audio_right")
        ] });
    Rig::start(mode, &piece)
}

/// Pauses, and renders past the fade and well into the hold.
fn pause(rig: &mut Rig) {
    match rig {
        Rig::Offline(engine) => engine.pause(),
        Rig::Live(running, _) => running.pause(),
    }
    rig.interleaved(20 * BLOCK);
}

/// Resumes, and gives the loudest of what follows, past the fade in.
fn peak_after_resume(rig: &mut Rig) -> f32 {
    match rig {
        Rig::Offline(engine) => engine.resume(),
        Rig::Live(running, _) => running.resume(),
    }
    signal::peak(&rig.interleaved(100 * BLOCK)[2000..])
}

/// Writes `value` to `key`, `after` samples from now if any, and gives why
/// it was refused, if it was.
fn refusal(rig: &Rig, key: &str, value: &ControlValue, after: Option<u64>) -> Option<String> {
    let when = after.map(|samples| ControlWhen::AfterSamples { samples });
    let write = ControlWrite {
        timing: ControlTiming { when, ttl_ms: None },
        ..ControlWrite::new("hand", key, value.clone())
    };
    let entry = match rig {
        Rig::Offline(engine) => engine.write_controls(&[write]).unwrap().remove(0),
        Rig::Live(running, _) => running.write_controls(&[write]).controls.remove(0),
    };
    let refused = entry.state == Some(ControlRequestState::Refused);
    assert_eq!(refused, entry.reason.is_some());
    entry.reason
}

fn near(peak: f32, expected: f32) -> bool {
    (peak - expected).abs() < 1e-3
}

#[test]
fn hits_during_a_pause_are_dropped_and_one_after_it_sounds() {
    let folder = tempfile::tempdir().unwrap();
    for (module, key, hits) in played_by_hand(folder.path()) {
        for mode in MODES {
            let mut rig = start(mode, &module);
            pause(&mut rig);
            let why = format!("the piece is paused, so 'hand.{key}' was dropped");
            for hit in &hits {
                let said = refusal(&rig, key, hit, None);
                assert_eq!(said.as_ref(), Some(&why), "{mode:?}");
                rig.interleaved(BLOCK);
            }
            assert_eq!(peak_after_resume(&mut rig), 0.0, "{mode:?} {key}");
            assert_eq!(refusal(&rig, key, &hits[0], None), None);
            let heard = signal::peak(&rig.interleaved(100 * BLOCK));
            assert!(near(heard, LEVEL), "{mode:?} {key}: {heard}");
        }
    }
}

/// Two sounding as the piece pauses still sound after it, and one timed
/// during it plays at its time.
#[test]
fn hits_from_before_a_pause_and_ones_timed_for_later_still_sound() {
    let folder = tempfile::tempdir().unwrap();
    for (module, key, hits) in played_by_hand(folder.path()) {
        for mode in MODES {
            let mut rig = start(mode, &module);
            for hit in &hits[..2] {
                assert_eq!(refusal(&rig, key, hit, None), None);
            }
            rig.interleaved(10 * BLOCK);
            pause(&mut rig);
            assert_eq!(refusal(&rig, key, &hits[2], Some(12_800)), None);
            let heard = peak_after_resume(&mut rig);
            assert!(near(heard, 2.0 * LEVEL), "{mode:?} {key}: {heard}");
            let heard = signal::peak(&rig.interleaved(200 * BLOCK)[12_800 + 2000..]);
            assert!(near(heard, 3.0 * LEVEL), "{mode:?} {key}: {heard}");
        }
    }
}

#[test]
fn a_note_let_go_during_a_pause_has_ended_once_the_piece_plays_on() {
    let folder = tempfile::tempdir().unwrap();
    let [_, (module, key, notes)] = played_by_hand(folder.path());
    for mode in MODES {
        let mut rig = start(mode, &module);
        assert_eq!(refusal(&rig, key, &notes[0], None), None);
        rig.interleaved(10 * BLOCK);
        pause(&mut rig);
        assert_eq!(refusal(&rig, "note_off", &notes[0], None), None);
        assert_eq!(peak_after_resume(&mut rig), 0.0, "{mode:?}");
    }
}

/// A browser stops rendering as it pauses: the piece plays on from the very
/// sample it stopped at, without a second fade, and drops the hits made
/// meanwhile all the same.
#[test]
fn a_pause_nothing_is_rendered_in_leaves_no_trace_but_drops_its_hits() {
    let folder = tempfile::tempdir().unwrap();
    for (module, key, hits) in played_by_hand(folder.path()) {
        let play = |paused: bool| {
            let mut rig = start(Mode::Offline, &module);
            assert_eq!(refusal(&rig, key, &hits[0], None), None);
            let mut heard = rig.interleaved(10 * BLOCK);
            let Rig::Offline(engine) = &rig else {
                unreachable!()
            };
            if paused {
                engine.pause();
                assert!(refusal(&rig, key, &hits[1], None).is_some());
                engine.resume();
            }
            heard.extend(rig.interleaved(100 * BLOCK));
            heard
        };
        let (through, paused) = (play(false), play(true));
        assert!(near(signal::peak(&through), LEVEL));
        assert!(through == paused, "{key}");
    }
}
