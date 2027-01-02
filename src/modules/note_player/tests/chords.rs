//! A player that holds several notes: what its outputs say of each.

use super::*;
use crate::alloc_counter::allocator_events;
use crate::modules::note_off::{NoteOff, EARLIER_TOO, LATEST_ONLY};

/// A note starting (`true`) or ending, and the frame it does so on.
type Edge = (usize, u8, bool);

/// Reads the outputs as an instrument does, one frame after another.
#[derive(Default)]
struct Follower {
    frame: usize,
    /// In the order struck.
    held: Vec<u8>,
    high: bool,
}

impl Follower {
    fn play(&mut self, player: &mut NotePlayer, frames: usize) -> Vec<Edge> {
        let mut edges = Vec::new();
        for _ in 0..frames {
            player.process(1);
            let [frequency, gate, _, note_off] = [0, 1, 2, 3].map(|p| player.output_block(p)[0]);
            let note = |frequency| Note::from_frequency(frequency).midi_note;
            let high = gate > 0.5;
            let struck = high && !self.high;
            let latest = self.held.last().copied().filter(|_| high && !struck);
            let over: Vec<u8> = match NoteOff::read(note_off) {
                NoteOff::Unsaid => panic!("it always says"),
                NoteOff::EarlierToo => vec![],
                NoteOff::Ends(pitch) => vec![note(pitch)],
                NoteOff::LatestOnly => {
                    let held = self.held.iter().copied();
                    held.filter(|&held| Some(held) != latest).collect()
                }
            };
            for over in over {
                assert!(self.held.contains(&over), "{over} ends, and is not held");
                self.held.retain(|&held| held != over);
                edges.push((self.frame, over, false));
            }
            if struck {
                self.held.push(note(frequency));
                edges.push((self.frame, note(frequency), true));
            }
            self.high = high;
            self.frame += 1;
        }
        edges
    }
}

#[test]
fn each_key_ends_its_own_note_in_any_order() {
    for order in [[60, 64, 67], [67, 60, 64], [64, 67, 60], [67, 64, 60]] {
        let (mut player, mut follower) = (player_of(8), Follower::default());
        for note in [60, 64, 67] {
            press(&mut player, note, None).unwrap();
        }
        assert_eq!(
            follower.play(&mut player, 1000),
            [(0, 60, true), (2, 64, true), (4, 67, true)]
        );
        for (n, note) in order.into_iter().enumerate() {
            release(&mut player, note);
            let at = 1000 * (n + 1);
            assert_eq!(follower.play(&mut player, 1000), [(at, note, false)]);
        }
        assert!(player.hand.idle());
    }
}

#[test]
fn a_press_between_leaves_what_is_held() {
    let (mut player, mut follower) = (player_of(4), Follower::default());
    press(&mut player, 60, None).unwrap();
    press(&mut player, 64, None).unwrap();
    follower.play(&mut player, 1000);
    release(&mut player, 64);
    press(&mut player, 67, None).unwrap();
    // The gate drops as 64 ends, and 67 is struck on the next sample.
    let edges = follower.play(&mut player, 1000);
    assert_eq!(edges, [(1000, 64, false), (1001, 67, true)]);
    assert_eq!(follower.held, [60, 67]);
    release(&mut player, 60);
    assert_eq!(follower.play(&mut player, 1000), [(2000, 60, false)]);
    assert_eq!(player.outputs.block(1)[0], 1.0, "67 is held still");
}

#[test]
fn ten_pressed_and_let_go_together_are_heard_together() {
    let (mut player, mut follower) = (player_of(10), Follower::default());
    for note in 60..70 {
        press(&mut player, note, None).unwrap();
    }
    let struck: Vec<Edge> = (0..10).map(|n| (2 * n, 60 + n as u8, true)).collect();
    assert_eq!(follower.play(&mut player, 1000), struck);
    for note in 60..70 {
        release(&mut player, note);
    }
    let ended = follower.play(&mut player, 1000);
    let mut notes: Vec<u8> = ended.iter().map(|&(_, note, _)| note).collect();
    notes.sort_unstable();
    assert_eq!(notes, (60..70).collect::<Vec<_>>());
    assert!(
        ended.iter().all(|&(at, _, on)| !on && at < 1010),
        "{ended:?}"
    );
}

#[test]
fn one_more_than_it_holds_ends_the_note_held_longest() {
    let (mut player, mut follower) = (player_of(3), Follower::default());
    for note in [60, 64, 67] {
        press(&mut player, note, None).unwrap();
    }
    follower.play(&mut player, 1000);
    press(&mut player, 72, None).unwrap();
    let edges = follower.play(&mut player, 1000);
    assert_eq!(edges, [(1000, 60, false), (1001, 72, true)]);
    // Its key coming up changes nothing.
    release(&mut player, 60);
    assert_eq!(follower.play(&mut player, 1000), []);
    assert_eq!(follower.held, [64, 67, 72]);
}

#[test]
fn a_note_about_to_end_spares_the_one_held_longest() {
    let (mut player, mut follower) = (player_of(2), Follower::default());
    press(&mut player, 60, None).unwrap();
    follower.play(&mut player, 1000);
    press(&mut player, 64, None).unwrap();
    release(&mut player, 64);
    press(&mut player, 67, None).unwrap();
    let edges = follower.play(&mut player, 1000);
    // 64 sounds its shortest first.
    let over = 1001 + SHORTEST;
    assert_eq!(
        edges,
        [(1001, 64, true), (over, 64, false), (over + 1, 67, true)]
    );
    assert_eq!(follower.held, [60, 67]);
}

#[test]
fn a_held_key_pressed_again_strikes_again_alone() {
    let (mut player, mut follower) = (player_of(4), Follower::default());
    press(&mut player, 60, None).unwrap();
    press(&mut player, 64, None).unwrap();
    follower.play(&mut player, 1000);
    press(&mut player, 60, Some(0.2)).unwrap();
    let edges = follower.play(&mut player, 1000);
    assert_eq!(edges, [(1000, 60, false), (1001, 60, true)]);
    assert_eq!(follower.held, [64, 60]);
    assert_eq!(player.outputs.block(2)[0], 0.2);
    // One release lets its one note go.
    release(&mut player, 60);
    assert_eq!(follower.play(&mut player, 1000), [(2000, 60, false)]);
}

/// The key pressed again makes its own room.
#[test]
fn the_latest_key_pressed_again_spares_the_one_held_longest() {
    let (mut player, mut follower) = (player_of(2), Follower::default());
    press(&mut player, 60, None).unwrap();
    press(&mut player, 64, None).unwrap();
    // Before the note has sounded as long as every note does.
    follower.play(&mut player, 100);
    press(&mut player, 64, None).unwrap();
    let edges = follower.play(&mut player, 5000);
    let played: Vec<_> = edges.iter().map(|&(_, note, on)| (note, on)).collect();
    assert_eq!(played, [(64, false), (64, true)]);
    assert_eq!(follower.held, [60, 64]);
}

#[test]
fn each_key_nobody_holds_ends_by_itself() {
    let (mut player, mut follower) = (player_of(4), Follower::default());
    press(&mut player, 60, None).unwrap();
    press(&mut player, 64, None).unwrap();
    follower.play(&mut player, LEASE / 2);
    hold(&mut player, 60);
    let edges = follower.play(&mut player, LEASE + 10);
    assert_eq!(
        edges,
        [(LEASE + 2, 64, false), (LEASE / 2 + LEASE, 60, false)]
    );
}

#[test]
fn it_says_nothing_of_earlier_notes_while_there_are_none() {
    // One note at a time, there never are.
    let mut one = player();
    for note in [60, 64, 60] {
        press(&mut one, note, None).unwrap();
        for _ in 0..1000 {
            one.process(1);
            assert_eq!(one.output_block(3)[0], LATEST_ONLY);
        }
        release(&mut one, note);
    }
    let mut player = player_of(2);
    let says = |player: &mut NotePlayer| {
        player.process(1);
        player.output_block(3)[0]
    };
    assert_eq!(says(&mut player), LATEST_ONLY);
    press(&mut player, 60, None).unwrap();
    press(&mut player, 64, None).unwrap();
    let said = [0; 4].map(|_| says(&mut player));
    assert_eq!(said, [LATEST_ONLY, EARLIER_TOO, EARLIER_TOO, EARLIER_TOO]);
    play(&mut player, 1000);
    release(&mut player, 60);
    assert_eq!(says(&mut player), LATEST_ONLY);
    // At rest it says so on, for as long as it is skipped.
    release(&mut player, 64);
    assert_eq!(says(&mut player), LATEST_ONLY);
    assert_eq!(player.skip(&crate::Unbounded), Skip::Still(0));
}

#[test]
fn playing_chords_allocates_and_frees_nothing() {
    let mut player = player_of(16);
    let ((), allocated, freed) = allocator_events(|| {
        for round in 0..4 {
            for note in 0..20 {
                let packed = RtValue::I32((note + 40 + round) * 10_002);
                apply_declared(&mut player, NOTE_ON, packed).unwrap();
            }
            for _ in 0..100 {
                player.process(crate::MAX_BLOCK);
            }
            for note in 0..20 {
                apply_declared(&mut player, NOTE_OFF, RtValue::I32(note + 40 + round)).unwrap();
            }
            player.process(crate::MAX_BLOCK);
        }
    });
    assert_eq!((allocated, freed), (0, 0));
}

#[test]
fn how_many_it_holds_is_a_whole_number_to_sixteen() {
    let build = |count: serde_json::Value| {
        let config = json!({ "voice_count": count });
        NotePlayerFactory.build(RATE, &config).map(|_| ())
    };
    for count in [1, 8, 16] {
        assert!(build(json!(count)).is_ok(), "{count}");
    }
    for count in [json!(0), json!(17), json!(2.5), json!("4")] {
        let why = build(count.clone()).unwrap_err().to_string();
        assert!(why.contains("voice_count"), "{count}: {why}");
    }
}
