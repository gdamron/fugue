//! The `note_player` module in whole documents, rendered offline and played live:
//! presses sent as any control is written, the notes they are listed as, and
//! what an instrument wired to them plays.

use fugue::rpc::{ControlTiming, ControlWhen};
use fugue::{ControlValue, ControlWrite, NoteChange};
use serde_json::{json, Value};

#[path = "support/document.rs"]
mod doc_parts;
#[path = "support/either_way.rs"]
mod either_way;
#[path = "support/signal.rs"]
mod signal;

use doc_parts::wire;
use either_way::{parse, Mode, Rig, BLOCK, MODES, RATE};

/// A note player playing a sine through an envelope, `config` its own.
fn piece(config: Value) -> Value {
    json!({ "version": "1.0.0",
        "modules": [
            { "id": "keys", "type": "note_player", "config": config },
            { "id": "sine", "type": "oscillator", "config": { "waveform": "sine" } },
            { "id": "env", "type": "adsr",
              "config": { "attack": 0.01, "decay": 0.01, "sustain": 0.8, "release": 0.1 } },
            { "id": "struck", "type": "vca" },
            { "id": "level", "type": "vca" },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            wire("keys.frequency", "sine.frequency"),
            wire("keys.gate", "env.gate"),
            wire("sine.audio", "struck.audio"),
            wire("env.envelope", "struck.level"),
            wire("struck.audio", "level.audio"),
            wire("keys.velocity", "level.level"),
            wire("level.audio", "dac.audio")
        ] })
}

fn write(key: &str, value: impl Into<ControlValue>, after: u64) -> ControlWrite {
    let when = (after > 0).then_some(ControlWhen::AfterSamples { samples: after });
    ControlWrite {
        timing: ControlTiming { when, ttl_ms: None },
        ..ControlWrite::new("keys", key, value.into())
    }
}

/// Sends `writes` as one batch, and gives why it was refused, if it was.
fn send(rig: &Rig, writes: &[ControlWrite]) -> Option<String> {
    match rig {
        Rig::Offline(engine) => engine.write_controls(writes).err().map(|e| e.message),
        Rig::Live(running, _) => running.write_controls(writes).error.map(|e| e.message),
    }
}

fn follow(mode: Mode, doc: &Value) -> Rig {
    let mut rig = Rig::start(mode, doc);
    if let Rig::Offline(engine) = &mut rig {
        engine.follow_notes();
    }
    rig
}

/// Each note that has ended since the last call: its pitch, its velocity,
/// and the frames it started and ended on.
fn ended(rig: &mut Rig) -> Vec<(f32, f32, u64, u64)> {
    let changes = match rig {
        Rig::Offline(engine) => engine.take_notes(),
        Rig::Live(running, _) => running.take_notes(),
    };
    assert_eq!(changes.missed, 0);
    let ended = |note: &NoteChange| {
        assert_eq!(note.module_id, "keys");
        let end = note.end.as_ref()?;
        Some((note.pitch, note.velocity, note.start.frame, end.frame))
    };
    changes.notes.iter().filter_map(ended).collect()
}

#[test]
fn taps_sent_together_are_listed_as_notes_in_the_order_sent() {
    let taps = [
        write("note_on", "60 0.3", 0),
        write("note_off", 60.0, 0),
        write("note_on", 60.0, 0),
        write("note_off", 60.0, 0),
        write("note_on", "72 1", 0),
        write("note_off", 72.0, 0),
        write("note_on", "48 0.55", 0),
        write("note_off", 48.0, 0),
    ];
    for mode in MODES {
        let mut rig = follow(mode, &piece(json!({})));
        rig.interleaved(10 * BLOCK);
        assert_eq!(send(&rig, &taps), None, "{mode:?}");
        rig.interleaved(100 * BLOCK);
        let start = 10 * BLOCK as u64;
        let heard = [(60.0, 0.3), (60.0, 0.8), (72.0, 1.0), (48.0, 0.55)];
        let expected = [0, 1, 2, 3].map(|n| {
            let ((pitch, velocity), at) = (heard[n], start + n as u64 * 481);
            (pitch, velocity, at, at + 480)
        });
        assert_eq!(ended(&mut rig), expected, "{mode:?}");
    }
}

/// A phrase an agent sends whole, each press and release at its time.
#[test]
fn a_phrase_sent_in_one_batch_plays_in_time() {
    let phrase: Vec<ControlWrite> = (0..4u64)
        .flat_map(|n| {
            let (note, at) = (60.0 + n as f32, 640 + n * 6400);
            [
                write("note_on", note, at),
                write("note_off", note, at + 3200),
            ]
        })
        .collect();
    for mode in MODES {
        let mut rig = follow(mode, &piece(json!({ "velocity": 0.5 })));
        assert_eq!(send(&rig, &phrase), None, "{mode:?}");
        rig.interleaved(500 * BLOCK);
        let played = ended(&mut rig);
        let first = played[0].2;
        let expected = [0, 1, 2, 3].map(|n| {
            let at = first + n * 6400;
            (60.0 + n as f32, 0.5, at, at + 3200)
        });
        assert_eq!(played, expected, "{mode:?}");
    }
}

#[test]
fn one_press_out_of_range_refuses_the_batch_and_nothing_sounds() {
    let refused = [
        ("128", "A note is a number from 0 to 127"),
        ("-1 0.5", "A note is a number from 0 to 127"),
        ("60 1.5", "A strength is a number from 0 to 1"),
        ("60 -0.5", "A strength is a number from 0 to 1"),
    ];
    for mode in MODES {
        let mut rig = follow(mode, &piece(json!({})));
        for (press, why) in refused {
            let batch = [write("note_on", 60.0, 0), write("note_on", press, 0)];
            let said = send(&rig, &batch).unwrap_or_default();
            assert!(said.contains(why), "{mode:?} {press}: {said}");
        }
        let heard = rig.interleaved(100 * BLOCK);
        assert_eq!(signal::peak(&heard), 0.0, "{mode:?}");
        assert_eq!(ended(&mut rig), [], "{mode:?}");
    }
}

fn saved(rig: &Rig) -> (Value, u64) {
    let (document, epoch) = match rig {
        Rig::Offline(engine) => engine.document_with_epoch(),
        Rig::Live(running, _) => running.document_with_epoch(),
    };
    (serde_json::to_value(document.unwrap()).unwrap(), epoch)
}

/// A write is authored unless it says it is performed, so each here asks to
/// be in the document.
#[test]
fn what_is_played_is_not_in_the_document_and_a_piece_opens_silent() {
    for mode in MODES {
        let mut rig = Rig::start(mode, &piece(json!({})));
        let before = saved(&rig);
        send(&rig, &[write("note_on", "60 1", 0)]);
        assert!(signal::peak(&rig.interleaved(20 * BLOCK)) > 0.1, "{mode:?}");
        send(&rig, &[write("note_hold", 60.0, 0)]);
        assert_eq!(saved(&rig), before, "{mode:?}: while a note sounds");

        let mut opened = Rig::start(mode, &saved(&rig).0);
        assert_eq!(signal::peak(&opened.interleaved(100 * BLOCK)), 0.0);
        send(&rig, &[write("note_off", 60.0, 0)]);
        rig.interleaved(BLOCK);
        assert_eq!(saved(&rig), before, "{mode:?}: after it");
    }
}

/// An edit to the piece leaves a held note alone, unless it takes the player
/// away: then the note rings out, rather than sounding with nobody to end it.
#[test]
fn a_held_note_plays_through_a_reload_and_ends_with_its_player() {
    for mode in MODES {
        let mut rig = Rig::start(mode, &piece(json!({ "velocity": 0.8 })));
        send(&rig, &[write("note_on", 60.0, 0)]);
        rig.interleaved(100 * BLOCK);
        let next = parse(&piece(json!({ "velocity": 0.5 })));
        match &mut rig {
            Rig::Offline(engine) => drop(engine.reload(next).unwrap()),
            Rig::Live(running, _) => drop(running.reload(next).unwrap()),
        }
        rig.interleaved(100 * BLOCK);
        assert_eq!(rig.get("keys", "velocity"), 0.5, "{mode:?}");
        assert!(signal::peak(&rig.interleaved(100 * BLOCK)) > 0.1);

        match &rig {
            Rig::Offline(engine) => engine.remove_module("keys").unwrap(),
            Rig::Live(running, _) => running.remove_module("keys").unwrap(),
        }
        rig.interleaved(100 * BLOCK);
        assert_eq!(signal::peak(&rig.interleaved(100 * BLOCK)), 0.0, "{mode:?}");
    }
}

/// The largest step a note may take from one sample to the next: a full
/// sine at the highest pitch played, and the envelope's own attack.
#[test]
fn starting_replacing_and_ending_notes_never_steps_the_sound() {
    let highest = 440.0f64;
    let sine = std::f64::consts::TAU * highest / f64::from(RATE);
    let attack = 1.0 / (0.01 * f64::from(RATE));
    let allowed = (sine + attack) as f32 * 1.01;
    let presses = [
        ("note_on", 57.0, 1000),
        ("note_on", 69.0, 20_000),
        ("note_off", 57.0, 25_000),
        ("note_on", 69.0, 30_011),
        ("note_off", 69.0, 40_003),
        ("note_on", 60.0, 41_007),
        ("note_on", 64.0, 41_008),
        ("note_off", 64.0, 41_009),
    ]
    .map(|(key, note, at)| write(key, note, at));
    for mode in MODES {
        let mut rig = Rig::start(mode, &piece(json!({ "velocity": 1 })));
        assert_eq!(send(&rig, &presses), None);
        let heard = rig.render(1000 * BLOCK);
        assert!(signal::peak(&heard) > 0.7, "{mode:?}");
        let step = signal::max_step(&heard);
        assert!(step <= allowed, "{mode:?}: {step} over {allowed}");
    }
}
