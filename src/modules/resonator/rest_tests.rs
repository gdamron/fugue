//! A resonator rests only once it plays nothing and holds nothing that
//! would sound, and moving it on through a rest is rendering it on its held
//! inputs: what it plays after a strike is the same bit for bit.

use super::tests::resonator;
use super::*;
use crate::traits::rest::{Skip, Unbounded};

const RATE: u32 = 48_000;

/// What drives one resonator: which inputs are patched and what they hold.
#[derive(Clone, Copy)]
struct Drive {
    model: f32,
    /// Struck through `audio` (a burst) rather than `strum`.
    audio: bool,
    /// `frequency` and `damping` patched, holding these.
    patched: Option<(f32, f32)>,
    host: usize,
}

fn build(drive: Drive) -> Resonator {
    let mut r = resonator();
    r.set_control("model", drive.model).unwrap();
    // The sympathetic strings' halo rings far longer: damped all the way,
    // and dark, it sleeps within seconds.
    let sympathetic = drive.model == 1.0;
    let (damping, brightness) = if sympathetic { (0.0, 0.0) } else { (0.1, 0.3) };
    r.set_control("damping", damping).unwrap();
    r.set_control("brightness", brightness).unwrap();
    r.set_input_connected(AUDIO_IN, drive.audio);
    if drive.patched.is_some() {
        r.set_input_connected(FREQUENCY_IN, true);
        r.set_input_connected(DAMPING_IN, true);
    }
    r
}

/// Processes one host block whose strike (if any) lands on frame `at`, and
/// returns the mono sum.
fn block(r: &mut Resonator, drive: Drive, strike: Option<usize>) -> Vec<f32> {
    let host = drive.host;
    let strum = &mut r.inputs[STRUM_IN][..host];
    strum.fill(0.0);
    let audio = &mut r.inputs[AUDIO_IN][..host];
    audio.fill(0.0);
    if let Some(at) = strike {
        if drive.audio {
            for (n, x) in audio[at..].iter_mut().take(48).enumerate() {
                // Hot enough that the limiter limits, so its release over
                // the rest is heard.
                // From its first frame, so a strike on a block's last frame
                // strikes.
                *x = 16.0 * ((n + 1) as f32 * 0.4).sin() * (1.0 - n as f32 / 48.0);
            }
        } else {
            r.inputs[STRUM_IN][at..host].fill(1.0);
        }
    }
    if let Some((hz, damping)) = drive.patched {
        let damping = if drive.model == 1.0 { 0.0 } else { damping };
        r.inputs[FREQUENCY_IN][..host].fill(hz);
        r.inputs[DAMPING_IN][..host].fill(damping);
    }
    r.process(host);
    r.audio[..host].to_vec()
}

/// Strikes, then renders until it says it can be skipped.
fn ring_out(r: &mut Resonator, drive: Drive) {
    block(r, drive, Some(drive.host / 3));
    assert_eq!(
        r.skip(&Unbounded),
        Skip::Never,
        "ringing, it is not skipped"
    );
    assert_eq!(r.silent_while(2), None, "ringing, it may sound");
    for _ in 0..(RATE as usize * 20 / drive.host) {
        if matches!(r.skip(&Unbounded), Skip::Exact(_)) {
            assert!(r.silent_while(2).is_some());
            return;
        }
        block(r, drive, None);
    }
    panic!(
        "model {}, audio {}, {:?}: it never came to rest",
        drive.model, drive.audio, drive.patched
    );
}

/// Every model, each way of striking, with `frequency` and `damping`
/// patched or not, at a host block of 128 and of 37 frames.
const DRIVES: [Drive; 8] = [
    drive(0.0, false, None, 128),
    drive(0.0, true, Some((330.0, 0.15)), 37),
    drive(1.0, false, Some((330.0, 0.0)), 37),
    drive(1.0, true, None, 128),
    drive(2.0, false, None, 37),
    drive(2.0, true, Some((330.0, 0.15)), 128),
    drive(2.0, false, Some((330.0, 0.15)), 128),
    drive(0.0, true, None, 37),
];

const fn drive(model: f32, audio: bool, patched: Option<(f32, f32)>, host: usize) -> Drive {
    Drive {
        model,
        audio,
        patched,
        host,
    }
}

#[test]
fn moving_on_through_a_rest_is_rendering_it() {
    for drive in DRIVES {
        let Drive {
            model,
            audio,
            patched,
            host,
        } = drive;
        let (mut played, mut moved) = (build(drive), build(drive));
        ring_out(&mut played, drive);
        ring_out(&mut moved, drive);
        // Rests of many blocks and of one, each struck on a frame that is
        // not on the voices' 24-frame grid.
        for (blocks, at) in [(400, 1), (1, host - 1)] {
            for _ in 0..blocks {
                assert_eq!(block(&mut played, drive, None), vec![0.0; host]);
            }
            moved.advance((blocks * host) as u64);
            for n in 0..RATE as usize / 2 / host {
                let strike = (n == 0).then_some(at);
                let a = block(&mut played, drive, strike);
                let b = block(&mut moved, drive, strike);
                let same = a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits());
                assert!(
                    same,
                    "model {model}, audio {audio}, {patched:?}, host {host}, at {at}, block {n}"
                );
            }
            ring_out(&mut played, drive);
            ring_out(&mut moved, drive);
        }
    }
}

#[test]
fn a_glide_under_way_keeps_it_awake() {
    let drive = Drive {
        model: 0.0,
        audio: false,
        patched: None,
        host: 128,
    };
    let mut r = build(drive);
    ring_out(&mut r, drive);
    for key in ["structure", "level"] {
        r.set_control(key, 0.9).unwrap();
        assert_eq!(r.skip(&Unbounded), Skip::Never, "{key} gliding");
        for _ in 0..40 {
            block(&mut r, drive, None);
        }
        assert!(
            matches!(r.skip(&Unbounded), Skip::Exact(_)),
            "{key} arrived"
        );
    }
}

/// With host blocks on the voices' 24-frame grid, the frame a block ends on
/// plays the last of the old block just before a silent one is rendered:
/// it rests only once that frame, too, was silent.
#[test]
fn it_rests_only_once_its_last_frame_played_silence() {
    for model in [0.0, 2.0] {
        let drive = drive(model, false, None, ENGINE_BLOCK);
        let mut r = build(drive);
        block(&mut r, drive, Some(0));
        let mut rested = false;
        for _ in 0..RATE as usize * 10 / ENGINE_BLOCK {
            let last = block(&mut r, drive, None)[ENGINE_BLOCK - 1];
            if matches!(r.skip(&Unbounded), Skip::Exact(_)) {
                assert_eq!(last, 0.0, "model {model}: rests after a frame that sounded");
                rested = true;
                break;
            }
        }
        assert!(rested, "model {model} comes to rest");
    }
}

/// A string plucked and then switched to the modal body: the modal path
/// runs no plucker or input blocker, so what they still hold does not keep
/// it awake once the string has rung out.
#[test]
fn a_pluck_left_behind_by_a_change_of_model_does_not_keep_it_awake() {
    let drive = drive(2.0, false, None, 128);
    let mut r = build(drive);
    block(&mut r, drive, Some(0));
    r.set_control("model", 0.0).unwrap();
    let modal = Drive {
        model: 0.0,
        ..drive
    };
    for _ in 0..RATE as usize * 10 / 128 {
        block(&mut r, modal, None);
        if matches!(r.skip(&Unbounded), Skip::Exact(_)) {
            return;
        }
    }
    panic!("the modal body never came to rest");
}

/// A pluck left behind by a change to the modal body resumes when the
/// model changes back, on the voice it was plucked on: that voice must have
/// moved on to the pitch it held through the rest, as it would have
/// playing. The pitch steps just before the rest, and the first strum back
/// on the string moves to the other voice, leaving the pluck where it was.
#[test]
fn a_resumed_pluck_takes_the_pitch_its_voice_held_through_the_rest() {
    let drive = drive(2.0, false, Some((220.0, 0.15)), 128);
    let stepped = Drive {
        patched: Some((330.0, 0.15)),
        ..drive
    };
    let modal = Drive {
        model: 0.0,
        ..stepped
    };
    let (mut played, mut moved) = (build(drive), build(drive));
    for r in [&mut played, &mut moved] {
        r.set_control("polyphony", 2.0).unwrap();
        block(r, drive, Some(0));
        r.set_control("model", 0.0).unwrap();
        // Rung out unstruck, so the plucked voice stays the active one.
        let mut rests = false;
        for _ in 0..RATE as usize * 10 / drive.host {
            block(
                r,
                Drive {
                    model: 0.0,
                    ..drive
                },
                None,
            );
            rests = matches!(r.skip(&Unbounded), Skip::Exact(_));
            if rests {
                break;
            }
        }
        assert!(rests, "the string rings out");
        // The pitch steps on the block's last frames, and then holds.
        let host = drive.host;
        r.inputs[FREQUENCY_IN][..host].fill(220.0);
        r.inputs[FREQUENCY_IN][host - 5..host].fill(330.0);
        r.inputs[STRUM_IN][..host].fill(0.0);
        r.inputs[AUDIO_IN][..host].fill(0.0);
        r.inputs[DAMPING_IN][..host].fill(0.15);
        r.process(host);
        assert!(matches!(r.skip(&Unbounded), Skip::Exact(_)));
    }
    for _ in 0..20 {
        block(&mut played, modal, None);
    }

    moved.advance(20 * 128);
    for r in [&mut played, &mut moved] {
        r.set_control("model", 2.0).unwrap();
    }
    for n in 0..RATE as usize / 2 / 128 {
        let strike = (n == 0).then_some(3);
        let a = block(&mut played, stepped, strike);
        let b = block(&mut moved, stepped, strike);
        let same = a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits());
        assert!(same, "block {n}");
    }
}

/// Whatever `audio` holds is gathered into every block a rest skips, so a
/// sound held there, however quiet, keeps it awake: a block played on it
/// could strike a voice. Ending on the voices' block grid, nothing of it is
/// left gathered, and the sample is too quiet to stay in the excitation
/// filter: only what is held says it.
#[test]
fn anything_held_at_audio_keeps_it_awake() {
    let drive = drive(0.0, true, None, 128);
    let mut r = build(drive);
    ring_out(&mut r, drive);
    let frames = ENGINE_BLOCK - r.gathered;
    r.inputs[AUDIO_IN][..frames].fill(0.0);
    r.inputs[AUDIO_IN][frames - 1] = 1.0e-30;
    r.inputs[STRUM_IN][..frames].fill(0.0);
    r.process(frames);
    assert_eq!(r.gathered, 0, "ends on the grid");
    assert_eq!(r.skip(&Unbounded), Skip::Never);
    assert_eq!(r.silent_while(2), None);
}
