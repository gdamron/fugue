//! The `note_player` module in whole documents, rendered offline and played live:
//! presses sent as any control is written, the notes they are listed as, and
//! what an instrument wired to them plays.

use fugue::rpc::{ControlRequestState, ControlTiming, ControlWhen, StructuralEdit};
use fugue::{ControlValue, ControlWrite, NoteChange, RenderEngine};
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
            { "id": "level", "type": "vca" },
            { "id": "struck", "type": "vca" },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            wire("keys.frequency", "sine.frequency"),
            wire("keys.gate", "env.gate"),
            wire("sine.audio", "level.audio"),
            wire("keys.velocity", "level.level"),
            wire("level.audio", "struck.audio"),
            wire("env.envelope", "struck.level"),
            wire("struck.audio", "dac.audio")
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

/// Pauses, and renders past the fade and well into the hold.
fn pause(rig: &mut Rig) {
    match rig {
        Rig::Offline(engine) => engine.pause(),
        Rig::Live(running, _) => running.pause(),
    }
    rig.interleaved(20 * BLOCK);
}

fn resume(rig: &Rig) {
    match rig {
        Rig::Offline(engine) => engine.resume(),
        Rig::Live(running, _) => running.resume(),
    }
}

/// Sends `writes`, and gives why each was refused, where it was.
fn refusals(rig: &Rig, writes: &[ControlWrite]) -> Vec<Option<String>> {
    let entries = match rig {
        Rig::Offline(engine) => engine.write_controls(writes).unwrap(),
        Rig::Live(running, _) => running.write_controls(writes).controls,
    };
    let refused = |entry: &fugue::rpc::AppliedControl| {
        assert_eq!(
            entry.state == Some(ControlRequestState::Refused),
            entry.reason.is_some()
        );
        entry.reason.clone()
    };
    entries.iter().map(refused).collect()
}

/// Kept, they would all sound at once as the piece resumes.
#[test]
fn keys_pressed_during_a_pause_are_dropped_and_what_else_is_written_is_kept() {
    let why = Some("the piece is paused, so 'keys.note_on' was dropped".to_string());
    for mode in MODES {
        let mut rig = follow(mode, &piece(json!({})));
        rig.interleaved(10 * BLOCK);
        pause(&mut rig);
        let batch = [
            write("note_on", 60.0, 0),
            write("velocity", 0.25, 0),
            write("note_on", "64 1", 0),
            write("note_hold", 64.0, 0),
        ];
        let expected = [why.clone(), None, why.clone(), None];
        assert_eq!(refusals(&rig, &batch), expected, "{mode:?}");
        rig.interleaved(10 * BLOCK);
        assert_eq!(refusals(&rig, &batch[..2]), expected[..2], "{mode:?}");
        // A batch of edits commits without it.
        let press = StructuralEdit::SetControl {
            module_id: "keys".into(),
            key: "note_on".into(),
            value: 67.0.into(),
        };
        let failed = match &mut rig {
            Rig::Offline(engine) => engine.apply_edits(&[press]).unwrap().batch.controls_failed,
            Rig::Live(running, _) => running.apply_edits(&[press]).unwrap().controls_failed,
        };
        assert_eq!(failed.len(), 1, "{mode:?}");
        assert_eq!(Some(&failed[0].error), why.as_ref(), "{mode:?}");

        resume(&rig);
        let heard = rig.interleaved(200 * BLOCK);
        assert_eq!(signal::peak(&heard), 0.0, "{mode:?}");
        // One pressed as it plays again sounds, as hard as was set meanwhile.
        assert_eq!(refusals(&rig, &batch[..1]), [None], "{mode:?}");
        send(&rig, &[write("note_off", 60.0, 640)]);
        rig.interleaved(100 * BLOCK);
        let played = ended(&mut rig);
        assert_eq!(played.len(), 1, "{mode:?}: {played:?}");
        assert_eq!((played[0].0, played[0].1), (60.0, 0.25), "{mode:?}");
    }
}

#[test]
fn keys_pressed_during_a_pause_are_dropped_inside_a_development_too() {
    for mode in MODES {
        let mut rig = Rig::start(mode, &nested());
        pause(&mut rig);
        let taps = [write("note_on", 60.0, 0), write("note_off", 60.0, 0)];
        let why = "the piece is paused, so 'keys.note_on' was dropped".to_string();
        assert_eq!(refusals(&rig, &taps), [Some(why), None], "{mode:?}");
        resume(&rig);
        assert_eq!(signal::peak(&rig.interleaved(100 * BLOCK)), 0.0, "{mode:?}");
        assert_eq!(refusals(&rig, &taps), [None, None], "{mode:?}");
        assert!(signal::peak(&rig.interleaved(100 * BLOCK)) > 0.1);
    }
}

/// The piece holds its place, a sounding note included, however long the
/// pause: here longer than a note nobody holds may sound.
#[test]
fn a_key_held_into_a_pause_sounds_on_after_it_unless_let_go_during_it() {
    for mode in MODES {
        let lasted = [false, true].map(|let_go| {
            let mut rig = follow(mode, &piece(json!({})));
            send(&rig, &[write("note_on", 60.0, 0)]);
            rig.interleaved(100 * BLOCK);
            pause(&mut rig);
            assert_eq!(signal::peak(&rig.interleaved(3200 * BLOCK)), 0.0);
            if let_go {
                assert_eq!(refusals(&rig, &[write("note_off", 60.0, 0)]), [None]);
            }
            resume(&rig);
            rig.interleaved(100 * BLOCK);
            send(&rig, &[write("note_off", 60.0, 0)]);
            rig.interleaved(100 * BLOCK);
            let played = ended(&mut rig);
            assert_eq!(played.len(), 1, "{mode:?}: {played:?}");
            (played[0].3 - played[0].2) as usize
        });
        // The piece plays on through the fade out as it pauses.
        let paused_at = 100 * BLOCK + 480;
        assert_eq!(lasted, [paused_at + 100 * BLOCK, paused_at], "{mode:?}");
    }
}

/// A phrase sent whole during a pause names its times, so it waits for the
/// piece to play them.
#[test]
fn a_press_timed_for_later_during_a_pause_plays_at_its_time() {
    for mode in MODES {
        let mut rig = follow(mode, &piece(json!({})));
        pause(&mut rig);
        let phrase = [write("note_on", 60.0, 640), write("note_off", 60.0, 3840)];
        assert_eq!(refusals(&rig, &phrase), [None, None], "{mode:?}");
        rig.interleaved(100 * BLOCK);
        assert_eq!(ended(&mut rig), [], "{mode:?}");
        resume(&rig);
        rig.interleaved(100 * BLOCK);
        // Paused on frame 480, past the fade out.
        let expected = [(60.0, 0.8, 480 + 640, 480 + 3840)];
        assert_eq!(ended(&mut rig), expected, "{mode:?}");
    }
}

/// Struck strings, one for each key, so a note rings out under the next.
fn strings() -> Value {
    let inputs = ["frequency", "gate", "velocity"]
        .map(|port| json!({ "name": port, "to": "string", "to_port": port }));
    let string = json!({ "version": "1.0.0",
        "modules": [{ "id": "string", "type": "struck_string" }],
        "connections": [],
        "inputs": inputs,
        "outputs": [{ "name": "audio", "from": "string", "from_port": "audio" }] });
    json!({ "version": "1.0.0",
        "developments": [{ "name": "strings", "definition": string }],
        "modules": [
            { "id": "keys", "type": "note_player" },
            { "id": "piano", "type": "strings", "config": { "voice_count": 4 } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            wire("keys.frequency", "piano.frequency"),
            wire("keys.gate", "piano.gate"),
            wire("keys.velocity", "piano.velocity"),
            wire("piano.audio", "dac.audio")
        ] })
}

/// A soft note under a hard one, and a hard one under a soft: each sounds as
/// it does alone, so a press cannot be heard in the note it replaces.
#[test]
fn a_press_leaves_the_note_it_replaces_as_it_was_however_hard_it_is() {
    for mode in MODES {
        let play = |writes: &[ControlWrite]| {
            let mut rig = follow(mode, &strings());
            assert_eq!(send(&rig, writes), None);
            let heard = rig.render(800 * BLOCK);
            (heard, ended(&mut rig))
        };
        let (heard, notes) = play(&[
            write("note_on", "57 0.1", 1000),
            write("note_on", "64 1", 12_000),
            write("note_on", "60 0.1", 24_000),
            write("note_off", 60.0, 36_000),
        ]);
        assert_eq!(notes.len(), 3, "{mode:?}");
        let mut apart = vec![0.0; heard.len()];
        for (pitch, velocity, start, end) in notes {
            let (alone, note) = play(&[
                write("note_on", format!("{pitch} {velocity}"), start),
                write("note_off", pitch, end),
            ]);
            assert_eq!(note, [(pitch, velocity, start, end)], "{mode:?}");
            apart.iter_mut().zip(&alone).for_each(|(sum, v)| *sum += v);
        }
        let (loudest, differs) = (signal::peak(&heard), signal::max_diff(&heard, &apart));
        assert!(
            loudest > 0.01 && differs < 1e-4 * loudest,
            "{mode:?}: {differs} of {loudest}"
        );
    }
}

/// The same piece with all but its `dac` in a development, which takes the
/// presses and releases.
fn nested() -> Value {
    let mut hand = piece(json!({}));
    hand["modules"].as_array_mut().unwrap().pop();
    hand["connections"].as_array_mut().unwrap().pop();
    hand["outputs"] = json!([{ "name": "audio", "from": "struck", "from_port": "audio" }]);
    hand["controls"] = json!(["note_on", "note_off"]
        .map(|control| { json!({ "name": control, "module": "keys", "control": control }) }));
    json!({ "version": "1.0.0",
        "developments": [{ "name": "hand", "definition": hand }],
        "modules": [{ "id": "keys", "type": "hand" }, { "id": "dac", "type": "dac" }],
        "connections": [wire("keys.audio", "dac.audio")] })
}

/// A player inside a development, its presses exposed: it rests with every
/// key up, and a press after a long silence is heard on its own sample.
#[test]
fn a_development_holding_a_player_rests_between_notes_and_sounds_the_same() {
    let piece = nested();
    let render = |resting: bool| {
        let mut engine = RenderEngine::new(RATE);
        engine.set_resting(resting);
        engine.load_json(&piece.to_string()).unwrap();
        let (mut heard, mut rested) = (Vec::new(), 0);
        let mut block = [0.0f32; 2 * BLOCK];
        for n in 0..1200 {
            // Each lands partway through the block it is sent before.
            let sent = match n {
                400 => vec![write("note_on", "60 0.5", 17)],
                500 => vec![write("note_off", 60.0, 7)],
                1000 => vec![write("note_on", "67 0.9", 13), write("note_off", 67.0, 13)],
                _ => vec![],
            };
            engine.write_controls(&sent).unwrap();
            engine.render_interleaved(&mut block).unwrap();
            heard.extend_from_slice(&block);
            rested += usize::from(engine.resting_instances() > 0);
        }
        (heard, rested)
    };
    let ((awake, _), (heard, rested)) = (render(false), render(true));
    assert!(heard == awake, "a rest changed what is heard");
    assert!(rested > 700, "it rested through {rested} blocks of 1200");
    for pressed in [400 * BLOCK + 17, 1000 * BLOCK + 13] {
        let (before, after) = heard.split_at(2 * pressed);
        assert_eq!(signal::peak(&before[before.len() - 200..]), 0.0);
        assert!(signal::peak(&after[..800]) > 0.1, "from {pressed}");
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
