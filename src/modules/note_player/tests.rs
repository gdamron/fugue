use serde_json::json;

mod chords;

use super::controls::Press;
use super::*;
use crate::control_request::apply_declared;
use crate::music::Note;
use crate::ControlValue;

const RATE: u32 = 48_000;
/// The shortest a note sounds: 10 ms.
const SHORTEST: usize = 480;
/// The softest a note is struck.
const SOFTEST: f32 = 1.0 / 127.0;
/// How long one sounds with nobody holding it: 4 s.
const LEASE: usize = 192_000;

fn player() -> NotePlayer {
    player_of(1)
}

/// A player that holds up to `voices` notes at once.
fn player_of(voices: usize) -> NotePlayer {
    let cells = Arc::new(ControlCells::new(TABLE.defaults()));
    NotePlayer::with_cells(RATE, voices, cells)
}

fn press(player: &mut NotePlayer, note: u8, strength: Option<f32>) -> Result<(), Refusal> {
    let RtValue::I32(packed) = read("note_on", said(note, strength)).unwrap() else {
        unreachable!("a press is one whole number")
    };
    apply_declared(player, NOTE_ON, RtValue::I32(packed))
}

fn said(note: u8, strength: Option<f32>) -> ControlValue {
    match strength {
        Some(strength) => format!("{note} {strength}").into(),
        None => f32::from(note).into(),
    }
}

fn release(player: &mut NotePlayer, note: u8) {
    apply_declared(player, NOTE_OFF, RtValue::I32(note.into())).unwrap();
}

fn hold(player: &mut NotePlayer, note: u8) {
    apply_declared(player, NOTE_HOLD, RtValue::I32(note.into())).unwrap();
}

/// What `key` makes of `value` before it reaches the audio thread.
fn read(key: &str, value: ControlValue) -> Result<RtValue, String> {
    let (decl, _) = TABLE.decl(TABLE.resolve(key).unwrap()).unwrap();
    let context = crate::control_request::ControlContext::NONE;
    (decl.reader.unwrap().read)(&context, &value)
}

/// A stretch of one gate, one note and one velocity: how many frames, and
/// the note sounding, if one is, with its velocity.
type Stretch = (usize, Option<(u8, f32)>);

/// Plays `frames` frames, as stretches.
fn play(player: &mut NotePlayer, frames: usize) -> Vec<Stretch> {
    let mut stretches: Vec<Stretch> = Vec::new();
    let mut left = frames;
    while left > 0 {
        let block = left.min(crate::MAX_BLOCK);
        player.process(block);
        for i in 0..block {
            let [frequency, gate, velocity] = [0, 1, 2].map(|port| player.output_block(port)[i]);
            let sounds =
                (gate > 0.5).then(|| (Note::from_frequency(frequency).midi_note, velocity));
            match stretches.last_mut() {
                Some((frames, last)) if *last == sounds => *frames += 1,
                _ => stretches.push((1, sounds)),
            }
        }
        left -= block;
    }
    stretches
}

#[test]
fn a_key_sounds_from_the_sample_it_is_pressed_until_it_is_let_go() {
    let mut player = player();
    assert_eq!(play(&mut player, 100), [(100, None)]);
    press(&mut player, 60, Some(0.3)).unwrap();
    assert_eq!(play(&mut player, 1000), [(1000, Some((60, 0.3)))]);
    release(&mut player, 60);
    assert_eq!(play(&mut player, 100), [(100, None)]);
}

#[test]
fn a_press_that_names_no_strength_is_as_hard_as_the_velocity_control() {
    let mut player = player();
    press(&mut player, 60, None).unwrap();
    assert_eq!(play(&mut player, 1000), [(1000, Some((60, 0.8)))]);
    apply_declared(&mut player, VELOCITY, RtValue::F32(0.25)).unwrap();
    // The note sounding keeps the strength it was struck with.
    assert_eq!(play(&mut player, 10), [(10, Some((60, 0.8)))]);
    press(&mut player, 62, None).unwrap();
    let played = play(&mut player, 1000);
    assert_eq!(played, [(1, None), (999, Some((62, 0.25)))]);
}

/// An instrument may take a velocity of 0 for an unwired one, and play it at
/// full strength.
#[test]
fn a_press_of_no_strength_is_the_softest_touch_and_never_a_velocity_of_0() {
    let mut keys = player();
    press(&mut keys, 60, Some(0.0)).unwrap();
    assert_eq!(play(&mut keys, 1000), [(1000, Some((60, SOFTEST)))]);
    apply_declared(&mut keys, VELOCITY, RtValue::F32(0.0)).unwrap();
    press(&mut keys, 62, None).unwrap();
    assert_eq!(play(&mut keys, 1000)[1], (999, Some((62, SOFTEST))));
}

#[test]
fn a_press_ends_the_note_before_it_and_only_the_last_key_can_end_one() {
    let mut player = player();
    press(&mut player, 60, None).unwrap();
    play(&mut player, 1000);
    press(&mut player, 64, None).unwrap();
    // Low for one sample, so the second note strikes.
    assert_eq!(play(&mut player, 1000), [(1, None), (999, Some((64, 0.8)))]);
    release(&mut player, 60);
    assert_eq!(play(&mut player, 1000), [(1000, Some((64, 0.8)))]);
    release(&mut player, 64);
    assert_eq!(play(&mut player, 10), [(10, None)]);
}

#[test]
fn the_same_key_twice_strikes_twice() {
    let mut player = player();
    press(&mut player, 60, None).unwrap();
    play(&mut player, 1000);
    press(&mut player, 60, None).unwrap();
    assert_eq!(play(&mut player, 1000), [(1, None), (999, Some((60, 0.8)))]);
    release(&mut player, 60);
    press(&mut player, 60, None).unwrap();
    assert_eq!(play(&mut player, 1000), [(1, None), (999, Some((60, 0.8)))]);
}

#[test]
fn taps_landing_on_one_sample_play_in_order_within_50_ms() {
    let mut player = player();
    let notes = [(60, 0.1), (60, 0.2), (72, 0.3), (48, 0.4)];
    for (note, strength) in notes {
        press(&mut player, note, Some(strength)).unwrap();
        release(&mut player, note);
    }
    let played = play(&mut player, 2400);
    let sounded: Vec<Stretch> = (notes.iter())
        .flat_map(|&note| [(SHORTEST, Some(note)), (1, None)])
        .collect();
    let rest = 2400 - 4 * (SHORTEST + 1) + 1;
    assert_eq!(played[..7], sounded[..7]);
    assert_eq!(played[7..], [(rest, None)]);
}

#[test]
fn letting_go_of_a_key_still_waiting_its_turn_ends_that_note_and_no_other() {
    let mut player = player();
    press(&mut player, 60, None).unwrap();
    press(&mut player, 64, None).unwrap();
    release(&mut player, 60);
    let played = play(&mut player, 10_000);
    let first = (SHORTEST, Some((60, 0.8)));
    let held = 10_000 - SHORTEST - 1;
    assert_eq!(played, [first, (1, None), (held, Some((64, 0.8)))]);
    release(&mut player, 64);
    assert_eq!(play(&mut player, 10), [(10, None)]);
}

/// As when a finger rolls off two keys at once.
#[test]
fn a_key_let_go_stays_so_as_other_keys_come_up() {
    let mut player = player();
    press(&mut player, 60, None).unwrap();
    release(&mut player, 60);
    press(&mut player, 64, None).unwrap();
    release(&mut player, 64);
    release(&mut player, 62);
    let played = play(&mut player, 10_000);
    let (first, second) = (Some((60, 0.8)), Some((64, 0.8)));
    let rest = 10_000 - 2 * SHORTEST - 1;
    let taps = [(SHORTEST, first), (1, None), (SHORTEST, second)];
    assert_eq!(played, [&taps[..], &[(rest, None)]].concat());

    press(&mut player, 60, None).unwrap();
    play(&mut player, 10);
    release(&mut player, 60);
    release(&mut player, 62);
    let tap = [(SHORTEST - 10, first), (10_010 - SHORTEST, None)];
    assert_eq!(play(&mut player, 10_000), tap);
}

/// Room is kept for it, so a crowd of presses cannot leave a note sounding.
#[test]
fn letting_go_is_never_crowded_out_and_only_presses_may_be() {
    let reserved = |index: ControlIndex| TABLE.decl(index).unwrap().0.reserved;
    let presses = [NOTE_ON, NOTE_HOLD, VELOCITY].map(reserved);
    assert_eq!((reserved(NOTE_OFF), presses), (true, [false; 3]));
}

#[test]
fn a_note_nobody_holds_ends_by_itself_and_one_still_held_goes_on() {
    let mut player = player();
    press(&mut player, 60, None).unwrap();
    let played = play(&mut player, 5 * RATE as usize);
    assert_eq!(played[0], (LEASE, Some((60, 0.8))));
    assert_eq!(played.len(), 2);
    // Word of a key whose note is over does not start it again.
    hold(&mut player, 60);
    assert_eq!(play(&mut player, 10), [(10, None)]);

    press(&mut player, 60, None).unwrap();
    for _ in 0..10 {
        let second = RATE as usize;
        assert_eq!(play(&mut player, second), [(second, Some((60, 0.8)))]);
        hold(&mut player, 60);
    }
    // Word of another key holds nothing.
    let half = LEASE / 2;
    assert_eq!(play(&mut player, half), [(half, Some((60, 0.8)))]);
    hold(&mut player, 61);
    let sounding = Some((60, 0.8));
    assert_eq!(play(&mut player, LEASE), [(half, sounding), (half, None)]);
}

#[test]
fn pitch_and_velocity_stay_as_a_note_rings_out() {
    let mut player = player();
    press(&mut player, 69, Some(0.5)).unwrap();
    play(&mut player, 1000);
    release(&mut player, 69);
    play(&mut player, 1000);
    assert_eq!(player.get_output("frequency"), Ok(440.0));
    assert_eq!(player.get_output("velocity"), Ok(0.5));
    press(&mut player, 57, Some(1.0)).unwrap();
    release(&mut player, 57);
    press(&mut player, 60, Some(0.1)).unwrap();
    player.process(SHORTEST + 1);
    // The sample between the two notes still carries the first.
    let between = [0, 1, 2].map(|port| player.output_block(port)[SHORTEST]);
    assert_eq!(between, [220.0, 0.0, 1.0]);
}

#[test]
fn presses_past_its_room_are_refused_and_none_taken_is_lost() {
    let mut player = player();
    let room = hand::WAITING;
    for note in 0..room as u8 {
        press(&mut player, note, None).unwrap();
    }
    assert_eq!(press(&mut player, 100, None), Err(Refusal::PendingFull));
    // Letting go needs no room.
    release(&mut player, room as u8 - 1);
    let played = play(&mut player, RATE as usize);
    let notes: Vec<u8> = (played.iter())
        .filter_map(|(_, note)| note.map(|(note, _)| note))
        .collect();
    assert_eq!(notes, (0..room as u8).collect::<Vec<_>>());
    assert_eq!(played.last().unwrap().1, None);
}

#[test]
fn it_can_be_skipped_only_with_every_key_up() {
    let mut player = player();
    let gate = 1;
    let rests = |player: &NotePlayer| (player.skip(&crate::Unbounded), player.silent_while(gate));
    assert_eq!(rests(&player), (Skip::Still(0), Some(0)));
    press(&mut player, 60, None).unwrap();
    assert_eq!(rests(&player), (Skip::Never, None));
    play(&mut player, 1000);
    assert_eq!(rests(&player), (Skip::Never, None));
    release(&mut player, 60);
    play(&mut player, 1);
    assert_eq!(rests(&player), (Skip::Still(0), Some(0)));
    // Its pitch stays, so whatever hears it is not silent.
    assert_eq!(player.silent_while(0), None);
}

#[test]
fn every_note_and_strength_reaches_the_audio_thread_as_said() {
    let press = |value: ControlValue| match read("note_on", value) {
        Ok(RtValue::I32(packed)) => Press::unpacked(packed).unwrap(),
        other => panic!("not a press: {other:?}"),
    };
    for note in 0..=127 {
        let strength = None;
        assert_eq!(press(said(note, None)), Press { note, strength });
        for strength in [0.0, 0.0001, 0.3, 0.8, 0.9999, 1.0].map(Some) {
            assert_eq!(press(said(note, strength)), Press { note, strength });
        }
    }
    let strength = Some(0.5);
    assert_eq!(press(" 60   .5 ".into()), Press { note: 60, strength });
    let strength = None;
    assert_eq!(press("60".into()), Press { note: 60, strength });
    assert_eq!(press(60.4.into()), Press { note: 60, strength });
    assert_eq!(read("note_off", 60.0.into()), Ok(RtValue::I32(60)));
    assert_eq!(read("note_hold", " 61 ".into()), Ok(RtValue::I32(61)));
}

#[test]
fn a_note_or_a_strength_out_of_range_is_refused_with_the_range() {
    let refused = |key: &str, value: ControlValue| read(key, value).unwrap_err();
    for key in ["note_on", "note_off", "note_hold"] {
        for note in [-1.0, -0.1, 127.1, 128.0, f32::NAN, f32::INFINITY] {
            let expected = format!("A note is a number from 0 to 127 (60 is middle C), not {note}");
            assert_eq!(refused(key, note.into()), expected);
        }
        for text in ["", "C4", "128", "-1"] {
            let why = refused(key, text.into());
            assert!(why.contains("from 0 to 127"), "{key} {text}: {why}");
        }
        assert!(refused(key, true.into()).contains("from 0 to 127"));
    }
    for strength in ["-0.1", "1.01", "2", "loud", "NaN", "inf"] {
        let why = refused("note_on", format!("60 {strength}").into());
        let expected = format!("A strength is a number from 0 to 1, not {strength}");
        assert_eq!(why, expected);
    }
    assert!(refused("note_on", "60 0.5 0.5".into()).contains("not '60 0.5 0.5'"));
    // Only a press has a strength.
    assert!(refused("note_off", "60 0.5".into()).contains("from 0 to 127"));
}

#[test]
fn its_presses_list_as_text_and_read_back_empty() {
    let built = NotePlayerFactory
        .build(RATE, &json!({ "velocity": 2 }))
        .unwrap();
    let controls = built.control_surface.unwrap();
    let listed: Vec<String> = controls.controls().into_iter().map(|c| c.key).collect();
    assert_eq!(listed, ["note_on", "note_off", "note_hold", "velocity"]);
    assert_eq!(controls.get_control("note_on"), Ok("".into()));
    // The config's velocity is held in range, as a write's is.
    assert_eq!(controls.get_control("velocity"), Ok(1.0.into()));
}
