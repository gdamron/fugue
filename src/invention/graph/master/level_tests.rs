use super::*;
use crate::alloc_counter::allocator_events;

const SAMPLE_RATE: u32 = 48_000;
const FRAMES: usize = 128;

/// One block of `left`/`right` on fresh live observers, ending at `end`.
fn observe(observers: &MasterObservers, left: &[f32], right: &[f32], end: u64) {
    observers.observe(left, right, left.len(), end, 0);
}

fn drain(observers: &MasterObservers) -> MasterLevels {
    observers.levels.drain(SAMPLE_RATE)
}

/// Observing is the audio thread's work: no allocation or free, and no
/// lock, so a sampler holding the drain lock cannot hold it up, nor a
/// spectrum reader that never reads.
#[test]
fn observing_neither_allocates_nor_waits_for_the_sampler() {
    let observers = MasterObservers::live();
    #[cfg(feature = "spectrogram")]
    let _reader = observers.spectrum.as_ref().unwrap().reader();
    let block = vec![0.5f32; FRAMES];
    let held = observers.levels.drain.lock().unwrap();
    let ((), allocs, frees) =
        allocator_events(|| observe(&observers, &block, &block, FRAMES as u64));
    assert_eq!((allocs, frees), (0, 0));
    drop(held);
    assert_eq!(drain(&observers).frames, FRAMES as u64);
}

#[test]
fn a_window_reads_peak_and_rms_of_every_block_since_the_last_drain() {
    let observers = MasterObservers::live();
    // A full-scale sine (RMS 1/sqrt 2) on the left and a quiet constant on
    // the right, over two blocks.
    let sine: Vec<f32> = (0..FRAMES)
        .map(|i| (std::f32::consts::TAU * i as f32 / FRAMES as f32).sin())
        .collect();
    let quiet = vec![-0.3f32; FRAMES];
    observe(&observers, &sine, &quiet, FRAMES as u64);
    observe(&observers, &sine, &quiet, 2 * FRAMES as u64);

    let levels = drain(&observers);
    assert!((levels.left_peak - 1.0).abs() < 1e-6, "{levels:?}");
    let left_rms = levels.left_rms.unwrap();
    assert!(
        (left_rms - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5,
        "{levels:?}"
    );
    // A constant magnitude's RMS is its peak, never a rounding error above.
    assert_eq!(levels.right_peak, 0.3);
    let right_rms = levels.right_rms.unwrap();
    assert!(right_rms <= 0.3 && 0.3 - right_rms < 1e-6, "{levels:?}");
    let two_blocks = 2 * FRAMES as u64;
    assert_eq!((levels.frames, levels.end_frame), (two_blocks, two_blocks));
    assert_eq!(levels.sample_rate, SAMPLE_RATE);

    // Draining started a new window.
    observe(&observers, &quiet, &quiet, 3 * FRAMES as u64);
    let next = drain(&observers);
    assert_eq!(next.left_peak, 0.3);
    assert_eq!(
        (next.frames, next.end_frame),
        (FRAMES as u64, 3 * FRAMES as u64)
    );
}

/// Blocks need not be a multiple of the pass's lanes: the last few frames
/// count too.
#[test]
fn a_short_block_counts_every_frame() {
    const SHORT: usize = 13;
    let observers = MasterObservers::live();
    let mut left = vec![0.0f32; SHORT];
    left[SHORT - 1] = -0.9;
    let right = vec![0.5f32; SHORT];
    observe(&observers, &left, &right, SHORT as u64);
    let levels = drain(&observers);
    assert_eq!((levels.left_peak, levels.frames), (0.9, SHORT as u64));
    let expected = (0.81f32 / SHORT as f32).sqrt();
    assert!(
        (levels.left_rms.unwrap() - expected).abs() < 1e-6,
        "{levels:?}"
    );
    assert_eq!(levels.right_rms, Some(0.5));
}

#[test]
fn a_window_without_audio_has_no_rms_and_does_not_move_the_clock() {
    let observers = MasterObservers::live();
    let empty = drain(&observers);
    assert_eq!(
        (empty.left_peak, empty.left_rms, empty.end_frame),
        (0.0, None, 0)
    );

    let block = vec![0.5f32; FRAMES];
    observe(&observers, &block, &block, 4_800);
    assert_eq!(drain(&observers).end_frame, 4_800);
    let idle = drain(&observers);
    assert_eq!((idle.frames, idle.end_frame), (0, 4_800));
    assert_eq!((idle.right_peak, idle.right_rms), (0.0, None));
}

#[test]
fn silence_measures_as_zero_not_as_missing() {
    let observers = MasterObservers::live();
    let silence = vec![0.0f32; FRAMES];
    observe(&observers, &silence, &silence, FRAMES as u64);
    let levels = drain(&observers);
    assert_eq!((levels.left_peak, levels.left_rms), (0.0, Some(0.0)));
}

#[test]
fn peak_reads_before_the_clamp_and_rms_reads_what_the_dac_sends() {
    let observers = MasterObservers::live();
    let mut over = vec![2.0f32; FRAMES];
    over[0] = f32::INFINITY;
    let mut broken = vec![0.5f32; FRAMES];
    broken[1] = f32::NAN;
    observe(&observers, &over, &broken, FRAMES as u64);
    let levels = drain(&observers);
    // The over shows in the peak; the DAC sends it at full scale, and the
    // infinite sample as silence.
    assert_eq!(levels.left_peak, f32::INFINITY);
    let heard = ((FRAMES - 1) as f64 / FRAMES as f64).sqrt() as f32;
    let left = levels.left_rms.unwrap();
    assert!((left - heard).abs() < 1e-6, "{levels:?}");
    // The peak skips a NaN sample; the DAC silences it.
    assert_eq!(levels.right_peak, 0.5);
    let right = levels.right_rms.unwrap();
    assert!((right - 0.5 * heard).abs() < 1e-6, "{levels:?}");
}

#[test]
fn the_window_end_converts_to_milliseconds_at_the_stated_rate() {
    let levels = |end_frame, sample_rate| MasterLevels {
        left_peak: 0.0,
        right_peak: 0.0,
        left_rms: None,
        right_rms: None,
        end_frame,
        frames: 0,
        sample_rate,
        non_finite_samples: 0,
    };
    assert_eq!(levels(96_000, 48_000).end_ms(), 2_000.0);
    // Rounded to the microsecond: 4_864 frames at 48 kHz is 101.3333... ms.
    assert_eq!(levels(4_864, 48_000).end_ms(), 101.333);
    assert_eq!(levels(44_100, 44_100).end_ms(), 1_000.0);
}

/// Draining is the sampler's job; on the audio thread it would mean a
/// lock there, so debug builds refuse.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "control-only")]
fn draining_on_the_audio_thread_is_refused() {
    let observers = MasterObservers::live();
    let _audio_thread = crate::audio_thread::AudioThreadScope::enter();
    drain(&observers);
}

/// Prints what the observers cost the audio thread a block, idle and with a
/// spectrum reader attached that never reads: the writer keeps overwriting.
///
/// ```text
/// cargo test --release --lib observing_costs -- --ignored --nocapture
/// ```
///
/// Each figure is the cheapest of many short batches, so a batch a loaded
/// machine preempted does not count against the observers.
#[test]
#[ignore = "a measurement to read, not a check"]
fn observing_costs() {
    use std::hint::black_box;
    use std::time::Instant;

    const BATCHES: u32 = 200;
    const BLOCKS_PER_BATCH: u32 = 100;
    let left: Vec<f32> = (0..FRAMES).map(|i| (i as f32 * 0.01).sin()).collect();
    let right: Vec<f32> = (0..FRAMES).map(|i| (i as f32 * 0.013).cos()).collect();
    let per_block = |observers: &MasterObservers| {
        (0..BATCHES)
            .map(|_| {
                let start = Instant::now();
                for _ in 0..BLOCKS_PER_BATCH {
                    observe(observers, black_box(&left), black_box(&right), 0);
                }
                start.elapsed() / BLOCKS_PER_BATCH
            })
            .min()
            .unwrap()
    };

    let observers = MasterObservers::live();
    let idle = per_block(&observers);
    eprintln!("master observers, a {FRAMES}-frame block: idle {idle:?}");
    #[cfg(feature = "spectrogram")]
    {
        let _reader = observers.spectrum.as_ref().unwrap().reader();
        let read = per_block(&observers);
        eprintln!("with a spectrum reader {read:?}");
    }
}
