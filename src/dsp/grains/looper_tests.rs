use super::*;
use crate::test_support::signal::{largest_step, peak};

const SR: usize = 48_000;

fn tone(n: usize) -> f32 {
    (std::f32::consts::TAU * 220.0 * n as f32 / SR as f32).sin()
}

fn silence(_: usize) -> f32 {
    0.0
}

/// A looper over a recording of its own. The input goes in on the left; on
/// the right goes each frame's number, so what is heard there is the number
/// of the frame being read.
struct Bench {
    looper: Looper,
    buffer: Recording,
    shape: LoopShape,
    /// The number of the next frame.
    now: usize,
}

/// Frames heard: the input as the looper played it, and the number of the
/// frame each was read from.
#[derive(Debug, Default, PartialEq)]
struct Heard {
    sound: Vec<f32>,
    read: Vec<f32>,
}

impl Heard {
    fn extend(&mut self, more: Heard) {
        self.sound.extend(more.sound);
        self.read.extend(more.read);
    }

    /// The read speed, 1 at the recording's own, over each 64 frames: far
    /// outside an octave either way in a crossfade between distant places.
    fn speeds(&self) -> impl Iterator<Item = f32> + '_ {
        self.read.windows(65).map(|w| (w[64] - w[0]) / 64.0)
    }
}

impl Bench {
    /// A looper over `seconds` of silence.
    fn new(seconds: usize, shape: LoopShape) -> Self {
        Self {
            looper: Looper::new(SR as u32),
            buffer: Recording::new(SR as u32, seconds * SR),
            shape,
            now: 0,
        }
    }

    /// `frames` more, written before they are read.
    fn run(&mut self, recording: bool, frames: usize, input: impl Fn(usize) -> f32) -> Heard {
        let mut heard = Heard::default();
        for n in self.now..self.now + frames {
            self.buffer.write(input(n), n as f32, recording);
            let (sound, read) = self.looper.tick(&self.buffer, &self.shape, recording);
            heard.sound.push(sound);
            heard.read.push(read);
        }
        self.now += frames;
        heard
    }

    /// How long ago, in frames, the last frame of `heard` was recorded.
    fn delay(&self, heard: &Heard) -> f32 {
        (self.now - 1) as f32 - heard.read[heard.read.len() - 1]
    }
}

/// The delay at `position` 1 of a buffer of `seconds`, as heard.
fn longest_delay(seconds: usize) -> f32 {
    let shape = LoopShape {
        position: 1.0,
        ..LoopShape::default()
    };
    let mut bench = Bench::new(seconds, shape);
    let heard = bench.run(true, 2 * seconds * SR, silence);
    bench.delay(&heard)
}

#[test]
fn position_reaches_nearly_the_whole_buffer() {
    for seconds in [1, 4] {
        let unused = (seconds * SR) as f32 - longest_delay(seconds);
        assert!(
            unused > 0.0 && unused < 0.015 * SR as f32,
            "{unused} of {seconds} s unused"
        );
    }
}

#[test]
fn recording_it_delays_the_input_by_position() {
    let shape = LoopShape {
        position: 0.25,
        ..LoopShape::default()
    };
    let click = |n: usize| if n == 20_000 { 1.0 } else { 0.0 };
    let out = Bench::new(1, shape).run(true, 40_000, click).sound;
    let heard = out.iter().position(|x| x.abs() > 0.5).unwrap();
    assert_eq!((heard - 20_000) as f32, (0.25 * longest_delay(1)).round());
}

#[test]
fn two_taps_set_the_delay_to_the_time_between() {
    let mut bench = Bench::new(1, LoopShape::default());
    bench.run(true, 1_000, silence);
    bench.looper.tap();
    bench.run(true, 6_000, silence);
    bench.looper.tap();
    let heard = bench.run(true, 10_000, silence);
    assert_eq!(bench.delay(&heard), 6_000.0);
}

#[test]
fn a_stray_tap_long_after_the_last_starts_afresh() {
    let mut bench = Bench::new(1, LoopShape::default());
    bench.looper.tap();
    let heard = bench.run(true, 2 * SR, silence);
    let before = bench.delay(&heard);
    bench.looper.tap();
    let heard = bench.run(true, 1_000, silence);
    assert_eq!(bench.delay(&heard), before);
}

#[test]
fn freezing_loops_what_was_heard_without_a_click() {
    // A loop a little under 0.1 s, so the tone's phase jumps at each seam.
    let shape = LoopShape {
        position: 0.3,
        size: 0.42,
        ..LoopShape::default()
    };
    let mut bench = Bench::new(1, shape);
    let steady = largest_step(&bench.run(true, SR, tone).sound[SR / 2..]);
    // Frozen, nothing new is recorded: silence in, the loop out.
    let frozen = bench.run(false, SR, silence);
    let thawed = bench.run(true, SR / 2, tone);
    for (label, part) in [("frozen", &frozen), ("thawed", &thawed)] {
        let step = largest_step(&part.sound);
        assert!(step <= 1.5 * steady, "{label}: {step} vs {steady}");
    }
    let late = peak(&frozen.sound[SR / 2..]);
    assert!(late > 0.5, "the loop plays on, at {late}");
}

#[test]
fn a_synced_period_sets_the_frozen_loop() {
    const PERIOD: usize = 12_000;
    let shape = LoopShape {
        position: 0.9,
        period: Some(PERIOD as u32),
        ..LoopShape::default()
    };
    let mut bench = Bench::new(1, shape);
    bench.run(true, SR, tone);
    let read = bench.run(false, 3 * PERIOD, silence).read;
    // It crossfades as the loop comes round, then reads straight on until
    // the next time.
    let (round, straight) = read[PERIOD..2 * PERIOD].split_at(SR / 50);
    assert!(round.windows(2).any(|w| w[1] < w[0]), "it comes round");
    assert!(straight.windows(2).all(|w| w[1] == w[0] + 1.0));
    assert_eq!(read[PERIOD..2 * PERIOD], read[2 * PERIOD..]);
    assert!(
        read.iter().all(|&n| n < SR as f32),
        "nothing after it froze"
    );
}

/// What is heard once frozen at `freeze_at`, then fed `input`.
fn frozen_loop(size: f32, freeze_at: usize, input: fn(usize) -> f32) -> Vec<f32> {
    let shape = LoopShape {
        position: 0.1,
        size,
        ..LoopShape::default()
    };
    let mut bench = Bench::new(1, shape);
    bench.run(true, freeze_at - 200, tone);
    // Move the delay just before the freeze, so it lands mid-jump.
    bench.shape.position = 0.05;
    bench.run(true, 200, tone);
    bench.run(false, SR, input).sound
}

#[test]
fn the_frozen_loop_never_reads_what_the_write_fade_overwrites() {
    // The head runs on for its fade after a freeze, still writing: the
    // loop must not reach it, from the first cycle or any after.
    for size in [0.0, 0.3, 1.0] {
        let quiet = frozen_loop(size, 30_000, silence);
        let loud = frozen_loop(size, 30_000, |n| tone(n * 3));
        assert_eq!(quiet, loud, "size {size}");
        assert!(quiet.iter().any(|x| x.abs() > 0.5), "size {size} plays");
    }
}

/// A looper with `glide` seconds set over a buffer full of tone, and the
/// tone's own largest step.
fn gliding(glide: f32, position: f32) -> (Bench, f32) {
    let shape = LoopShape {
        position,
        ..LoopShape::default()
    };
    let mut bench = Bench::new(4, shape);
    bench.looper.set_glide(glide);
    let steady = largest_step(&bench.run(true, 4 * SR, tone).sound[2 * SR..]);
    (bench, steady)
}

#[test]
fn a_slow_sweep_glides_smoothly_and_bends_the_pitch() {
    let (mut bench, steady) = gliding(0.5, 0.1);
    let mut heard = Heard::default();
    // 0.1 to 0.3 over four seconds, a 512-frame block at a time.
    for block in 0..375 {
        bench.shape.position = 0.1 + 0.2 * block as f32 / 375.0;
        heard.extend(bench.run(true, 512, tone));
    }
    let step = largest_step(&heard.sound);
    assert!(step <= 1.5 * steady, "{step} vs {steady}");
    // The delay grows 0.2 of ~4 s over 4 s: the reader slows by 20% and holds
    // there, where a jump each block would lurch.
    for (n, speed) in heard.speeds().enumerate() {
        assert!(speed > 0.79 && speed < 1.01, "read speed {speed} at {n}");
        assert!(n < SR || speed < 0.81, "read speed {speed} at {n}");
    }
}

#[test]
fn a_leap_still_crossfades_and_lands_on_the_new_delay() {
    let (mut bench, steady) = gliding(0.5, 0.1);
    bench.shape.position = 0.9;
    // Far sooner than the glide time.
    let mut heard = bench.run(true, SR / 50, tone);
    let due = (0.9 * longest_delay(4)).round();
    assert_eq!(bench.delay(&heard), due);
    heard.extend(bench.run(true, 1_000, tone));
    assert_eq!(bench.delay(&heard), due);
    let step = largest_step(&heard.sound);
    assert!(step <= 1.5 * steady, "{step} vs {steady}");
}

#[test]
fn a_gliding_reader_keeps_clear_of_the_write_head() {
    let longest = longest_delay(4);
    for glide in [0.001, 0.05, 2.0] {
        let (mut bench, _) = gliding(glide, 0.0);
        // Back and forth across the whole range, within each glide's reach.
        for step in 0..2_000 {
            let phase = (step % 400) as f32 / 400.0;
            bench.shape.position =
                0.24 * (1.0 - (2.0 * phase - 1.0).abs()) + if step >= 1_000 { 0.75 } else { 0.0 };
            // Across the head, the newest audio meets the oldest.
            for _ in 0..48 {
                let heard = bench.run(true, 1, silence);
                let delay = bench.delay(&heard);
                assert!(delay > 0.0 && delay <= longest + 1.0, "{glide}: {delay}");
            }
        }
    }
}

#[test]
fn turning_glide_on_and_off_mid_move_does_not_click() {
    let (mut bench, steady) = gliding(0.0, 0.1);
    let mut sound = Vec::new();
    for (block, glide) in [(0, 0.3), (40, 0.0), (80, 1.0), (120, 0.0)] {
        bench.looper.set_glide(glide);
        for i in 0..40 {
            bench.shape.position = 0.1 + 0.002 * (block + i) as f32;
            sound.extend(bench.run(true, 512, tone).sound);
        }
    }
    let step = largest_step(&sound);
    assert!(step <= 1.5 * steady, "{step} vs {steady}");
}

#[test]
fn thawing_mid_crossfade_of_the_loop_glides_on_without_a_click() {
    // The shortest loop crossfades each time it comes round, and what is
    // read then runs backward: thaw in one.
    let (mut bench, steady) = gliding(0.5, 0.1);
    bench.shape.size = 0.0;
    let mut heard = bench.run(false, 4_000, tone);
    while heard.read[heard.read.len() - 2..].is_sorted() {
        heard.extend(bench.run(false, 1, tone));
        assert!(heard.read.len() < 10 * SR, "the loop never came round");
    }
    heard.extend(bench.run(true, SR / 2, tone));
    let step = largest_step(&heard.sound[3_000..]);
    assert!(step <= 1.5 * steady, "{step} vs {steady}");
    assert_eq!(bench.delay(&heard), (0.1 * longest_delay(4)).round());
}

/// Frames until a move from 0.1 to 0.11 is nine-tenths done, and the
/// read speed's furthest from 1, at `inertia` and a glide of half a second.
fn a_move_at(inertia: f32) -> (usize, f32) {
    let (mut bench, _) = gliding(0.5, 0.1);
    bench.looper.set_inertia(inertia);
    let from = bench.now;
    bench.shape.position = 0.11;
    let heard = bench.run(true, 4 * SR, tone);
    let longest = longest_delay(4);
    let due = longest * (0.1 + 0.9 * 0.01);
    let done = heard
        .read
        .iter()
        .enumerate()
        .position(|(i, read)| (from + i) as f32 - read >= due);
    let furthest = heard.speeds().fold(0.0, |far, s| (s - 1.0).abs().max(far));
    (done.expect("it arrives"), furthest)
}

#[test]
fn heavier_tape_bends_longer_and_more_gently() {
    let moves: Vec<_> = [0.0, 0.25, Looper::MIDDLE_INERTIA, 0.75, 1.0]
        .into_iter()
        .map(a_move_at)
        .collect();
    for pair in moves.windows(2) {
        let ((light, light_speed), (heavy, heavy_speed)) = (pair[0], pair[1]);
        assert!(heavy > light, "{moves:?}");
        assert!(heavy_speed < light_speed, "{moves:?}");
    }
    // At middle inertia both stages take a quarter of the glide time, which
    // is nine-tenths of the way at 0.97 of it.
    let (middle, _) = moves[2];
    let glide = SR as f32 / 2.0;
    assert!((middle as f32 / glide - 0.97).abs() < 0.02, "{moves:?}");
}

#[test]
fn the_furthest_glide_bends_an_octave_either_way_and_no_more() {
    let (mut bench, _) = gliding(0.5, 0.1);
    bench.looper.set_inertia(0.0);
    // Just within reach. Unlimited, the lightest tape would run backward on
    // the way out, and past double speed on the way back.
    bench.shape.position = 0.16;
    let slowest = bench.run(true, SR, tone).speeds().fold(1.0, f32::min);
    bench.shape.position = 0.1;
    let fastest = bench.run(true, SR, tone).speeds().fold(1.0, f32::max);
    assert!((slowest - 0.5).abs() < 0.01, "read speed {slowest}");
    assert!((fastest - 2.0).abs() < 0.01, "read speed {fastest}");
}

#[test]
fn inertia_back_at_the_middle_glides_as_if_never_moved() {
    let play = |inertias: &[f32]| {
        let (mut bench, _) = gliding(0.5, 0.1);
        for &inertia in inertias {
            bench.looper.set_inertia(inertia);
        }
        bench.shape.position = 0.11;
        bench.run(true, SR / 2, tone)
    };
    assert!(play(&[0.9, Looper::MIDDLE_INERTIA]) == play(&[]));
}

#[test]
fn heavy_tape_glides_a_steady_sweep_without_jumping() {
    // Shortening the delay by 0.45 frames a frame lags the heaviest tape's
    // speed stage by more than the reach, but never the glide's heading.
    let (mut bench, _) = gliding(1.0, 0.6);
    bench.looper.set_inertia(1.0);
    let longest = longest_delay(4);
    let mut heard = Heard::default();
    for block in 0..400 {
        bench.shape.position = 0.6 - 0.45 * 512.0 * block as f32 / longest;
        heard.extend(bench.run(true, 512, tone));
    }
    // It speeds up toward 1.45 and never past it, as a crossfade would.
    let fastest = heard.speeds().fold(0.0, f32::max);
    assert!(fastest > 1.4 && fastest < 1.46, "read speed {fastest}");
}
