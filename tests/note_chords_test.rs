//! Chords held on a `note_player` in whole documents, rendered offline and
//! played live: which notes sound, and how they are listed.

use fugue::rpc::{ControlTiming, ControlWhen};
use fugue::{ControlValue, ControlWrite};
use serde_json::{json, Value};

#[path = "support/document.rs"]
mod doc_parts;
#[path = "support/either_way.rs"]
mod either_way;

use doc_parts::wire;
use either_way::{Mode, Rig, BLOCK, MODES, RATE};

/// Keys that hold `keys` notes playing `voices` single sines, given out by an
/// instance's `voice_count` or by a `divisi` in the piece.
fn piece(keys: usize, voices: usize) -> Value {
    json!({ "version": "1.0.0",
        "developments": [{ "name": "tone", "definition": { "version": "1.0.0",
            "modules": [
                { "id": "sine", "type": "oscillator", "config": { "waveform": "sine" } },
                { "id": "env", "type": "adsr",
                  "config": { "attack": 0.005, "decay": 0.005, "sustain": 1.0, "release": 0.02 } },
                { "id": "level", "type": "vca" }
            ],
            "connections": [
                wire("sine.audio", "level.audio"),
                wire("env.envelope", "level.level")
            ],
            "inputs": [
                { "name": "frequency", "to": "sine", "to_port": "frequency" },
                { "name": "gate", "to": "env", "to_port": "gate" }
            ],
            "outputs": [{ "name": "audio", "from": "level", "from_port": "audio" }]
        } }],
        "modules": [
            { "id": "keys", "type": "note_player", "config": { "voice_count": keys } },
            { "id": "tones", "type": "tone", "config": { "voice_count": voices } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            wire("keys.frequency", "tones.frequency"),
            wire("keys.gate", "tones.gate"),
            wire("keys.note_off", "tones.note_off"),
            wire("tones.audio", "dac.audio")
        ] })
}

fn write(key: &str, note: u8, after: u64) -> ControlWrite {
    let when = (after > 0).then_some(ControlWhen::AfterSamples { samples: after });
    ControlWrite {
        timing: ControlTiming { when, ttl_ms: None },
        ..ControlWrite::new("keys", key, ControlValue::Number(note.into()))
    }
}

fn send(rig: &Rig, writes: &[ControlWrite]) {
    match rig {
        Rig::Offline(engine) => drop(engine.write_controls(writes).unwrap()),
        Rig::Live(running, _) => assert!(running.write_controls(writes).error.is_none()),
    }
}

fn follow(mode: Mode, doc: &Value) -> Rig {
    let mut rig = Rig::start(mode, doc);
    if let Rig::Offline(engine) = &mut rig {
        engine.follow_notes();
    }
    rig
}

/// Each note that has ended: its pitch, voice, start and end.
fn ended(rig: &mut Rig) -> Vec<(u8, usize, u64, u64)> {
    let changes = match rig {
        Rig::Offline(engine) => engine.take_notes(),
        Rig::Live(running, _) => running.take_notes(),
    };
    assert_eq!(changes.missed, 0);
    let mut notes: Vec<_> = (changes.notes.iter())
        .filter_map(|note| {
            let end = note.end.as_ref()?.frame;
            Some((note.pitch as u8, note.voice as usize, note.start.frame, end))
        })
        .collect();
    notes.sort_by_key(|&(_, _, start, _)| start);
    notes
}

/// How loud the pitch of `note` is in `heard`, interleaved stereo.
fn level(heard: &[f32], note: u8) -> f32 {
    let step = std::f32::consts::TAU * frequency(note) / RATE as f32;
    let (mut re, mut im) = (0.0, 0.0);
    let left = heard.iter().step_by(2);
    let frames = left.len() as f32;
    for (i, x) in left.enumerate() {
        let window = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / frames).cos();
        re += x * window * (step * i as f32).cos();
        im += x * window * (step * i as f32).sin();
    }
    4.0 * (re * re + im * im).sqrt() / frames
}

fn frequency(note: u8) -> f32 {
    440.0 * 2f32.powf((f32::from(note) - 69.0) / 12.0)
}

/// Which of `among` sound over the next 200 ms.
fn sounding(rig: &mut Rig, among: &[u8]) -> Vec<u8> {
    let heard = rig.interleaved(RATE as usize / 5 / BLOCK * BLOCK);
    let sounds = |&note: &u8| level(&heard, note) > 0.1;
    among.iter().copied().filter(sounds).collect()
}

const CHORD: [u8; 5] = [60, 64, 67, 72, 76];

#[test]
fn each_note_of_a_chord_sounds_until_its_own_key_comes_up() {
    for mode in MODES {
        let mut rig = follow(mode, &piece(4, 4));
        send(&rig, &[60, 64, 67].map(|note| write("note_on", note, 0)));
        assert_eq!(sounding(&mut rig, &CHORD), [60, 64, 67], "{mode:?}");
        send(&rig, &[write("note_off", 64, 0)]);
        rig.interleaved(40 * BLOCK);
        assert_eq!(sounding(&mut rig, &CHORD), [60, 67], "{mode:?}");
        send(&rig, &[write("note_on", 72, 0), write("note_off", 67, 0)]);
        rig.interleaved(40 * BLOCK);
        assert_eq!(sounding(&mut rig, &CHORD), [60, 72], "{mode:?}");
        send(&rig, &[write("note_off", 60, 0), write("note_off", 72, 0)]);
        rig.interleaved(40 * BLOCK);
        assert_eq!(sounding(&mut rig, &CHORD), [0u8; 0], "{mode:?}");
        let listed: Vec<_> = (ended(&mut rig).iter())
            .map(|&(pitch, voice, ..)| (pitch, voice))
            .collect();
        // 72 is listed on the voice 64 left.
        assert_eq!(listed, [(60, 0), (64, 1), (67, 2), (72, 1)], "{mode:?}");
    }
}

#[test]
fn with_every_voice_held_the_oldest_note_gives_way() {
    for mode in MODES {
        let mut rig = follow(mode, &piece(3, 3));
        send(&rig, &[60, 64, 67].map(|note| write("note_on", note, 0)));
        rig.interleaved(100 * BLOCK);
        send(&rig, &[write("note_on", 72, 0)]);
        rig.interleaved(40 * BLOCK);
        assert_eq!(sounding(&mut rig, &CHORD), [64, 67, 72], "{mode:?}");
        send(&rig, &[write("note_off", 60, 0)]);
        assert_eq!(sounding(&mut rig, &CHORD), [64, 67, 72], "{mode:?}");
        let [(60, 0, start, end)] = ended(&mut rig)[..] else {
            panic!("only the oldest has ended: {mode:?}");
        };
        assert_eq!(end - start, 100 * BLOCK as u64, "{mode:?}");
    }
}

/// Timed to the sample, each note is listed where it starts and ends.
#[test]
fn each_note_is_listed_with_its_own_start_and_end() {
    for mode in MODES {
        let mut rig = follow(mode, &piece(4, 4));
        let writes = [
            write("note_on", 60, 1000),
            write("note_on", 64, 2000),
            write("note_off", 60, 3000),
            write("note_on", 67, 4000),
            write("note_off", 67, 6000),
            write("note_off", 64, 7000),
        ];
        send(&rig, &writes);
        rig.interleaved(120 * BLOCK);
        let notes = ended(&mut rig);
        // A strike beside a held note waits a sample, for the gate to fall.
        assert_eq!(
            notes,
            [
                (60, 0, 1000, 3000),
                (64, 1, 2001, 7000),
                (67, 0, 4001, 6000)
            ],
            "{mode:?}"
        );
    }
}

/// Their signals add up where both are wired to one input.
#[test]
fn a_note_ends_beside_a_second_player_on_the_same_instrument() {
    for (mode, keys) in [(Mode::Offline, 1), (Mode::Offline, 4), (Mode::Live, 4)] {
        let mut doc = piece(keys, 4);
        let more =
            json!({ "id": "more", "type": "note_player", "config": { "voice_count": keys } });
        doc["modules"].as_array_mut().unwrap().push(more);
        let wires = ["frequency", "gate", "note_off"]
            .map(|port| wire(&format!("more.{port}"), &format!("tones.{port}")));
        doc["connections"].as_array_mut().unwrap().extend(wires);
        let mut rig = follow(mode, &doc);
        rig.interleaved(BLOCK);
        send(&rig, &[write("note_on", 60, 0)]);
        assert_eq!(sounding(&mut rig, &CHORD), [60], "{mode:?}, {keys}");
        send(&rig, &[write("note_off", 60, 0)]);
        rig.interleaved(40 * BLOCK);
        assert_eq!(sounding(&mut rig, &CHORD), [0u8; 0], "{mode:?}, {keys}");
    }
}

/// Beats before and after are not on one line, so each note is listed as one
/// that ended and one that began.
#[test]
fn a_chord_held_as_the_piece_gains_a_clock_is_listed_on_it() {
    for mode in MODES {
        let mut rig = follow(mode, &piece(4, 4));
        send(&rig, &[60, 64, 67].map(|note| write("note_on", note, 0)));
        rig.interleaved(100 * BLOCK);
        let mut timed = piece(4, 4);
        let clock = json!({ "id": "clock", "type": "clock", "config": { "bpm": 120 } });
        timed["modules"].as_array_mut().unwrap().push(clock);
        match &mut rig {
            Rig::Offline(engine) => drop(engine.reload(either_way::parse(&timed)).unwrap()),
            Rig::Live(running, _) => drop(running.reload(either_way::parse(&timed)).unwrap()),
        }
        rig.interleaved(100 * BLOCK);
        assert_eq!(sounding(&mut rig, &CHORD), [60, 64, 67], "{mode:?}");
        send(&rig, &[write("note_off", 64, 0)]);
        rig.interleaved(100 * BLOCK);
        send(&rig, &[write("note_off", 60, 0), write("note_off", 67, 0)]);
        rig.interleaved(100 * BLOCK);
        let notes = ended(&mut rig);
        let listed = |at: std::ops::Range<usize>| {
            let mut listed: Vec<_> = (notes[at].iter())
                .map(|&(pitch, voice, ..)| (pitch, voice))
                .collect();
            listed.sort();
            listed
        };
        let chord = [(60, 0), (64, 1), (67, 2)];
        assert_eq!((listed(0..3), notes.len()), (chord.to_vec(), 6), "{mode:?}");
        assert_eq!(listed(3..6), chord, "{mode:?}");
        let changed = notes[0].3;
        assert!(notes[..3].iter().all(|&(.., end)| end == changed));
        assert!(notes[3..].iter().all(|&(_, _, start, _)| start == changed));
        let end = |note| notes[3..].iter().find(|n| n.0 == note).unwrap().3;
        assert!(end(64) < end(60) && end(60) <= end(67), "{notes:?}");
    }
}
