//! A file at another rate than the engine's reads exactly as it did when the
//! whole file was converted to the engine rate at load. The conversion below
//! is that load-time one, kept here as the reference.

use super::SampleData;

/// The 4-point cubic read every sample read shares.
fn cubic(input: &[f32], pos: f64) -> f32 {
    let n = input.len();
    if n == 0 {
        return 0.0;
    }
    let base = pos.floor() as isize;
    let t = (pos - base as f64) as f32;
    let at = |i: isize| input[i.clamp(0, n as isize - 1) as usize];
    let (y0, y1, y2, y3) = (at(base - 1), at(base), at(base + 1), at(base + 2));
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + y1
}

/// The whole channel converted to `target` at load.
fn converted(input: &[f32], rate: u32, target: u32) -> Vec<f32> {
    let len = ((input.len() as f64 * target as f64) / rate as f64)
        .round()
        .max(1.0) as usize;
    let ratio = rate as f64 / target as f64;
    (0..len).map(|i| cubic(input, i as f64 * ratio)).collect()
}

/// Noise-like content with energy up to the file's Nyquist, the hardest case
/// for an interpolator, quantized to 16 bits as a decoded file would be.
fn channel(frames: usize, seed: u32) -> Vec<f32> {
    let mut state = seed;
    (0..frames)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 16) as i16) as f32 / 32768.0
        })
        .collect()
}

fn bits((left, right): (f32, f32)) -> (u32, u32) {
    (left.to_bits(), right.to_bits())
}

#[test]
fn a_file_at_another_rate_reads_as_its_load_time_conversion() {
    for (rate, target) in [
        (44_100, 48_000),
        (48_000, 44_100),
        (22_050, 44_100),
        (96_000, 48_000),
    ] {
        let (left, right) = (channel(1_000, 1), channel(1_000, 2));
        let interleaved = left
            .iter()
            .zip(&right)
            .flat_map(|(l, r)| [*l, *r])
            .collect();
        let sample = SampleData::from_interleaved(2, rate, target, interleaved);
        let (old_left, old_right) = (
            converted(&left, rate, target),
            converted(&right, rate, target),
        );
        assert_eq!(sample.len(), old_left.len(), "{rate} -> {target}");
        for frame in 0..sample.len() {
            let old = (old_left[frame], old_right[frame]);
            assert_eq!(
                bits(sample.frame_at(frame)),
                bits(old),
                "frame {frame}, {rate} -> {target}"
            );
        }
        // Pitched reads, past both ends too.
        for step in 0..3_000 {
            let pos = step as f64 * 0.37 - 3.0;
            let old = (cubic(&old_left, pos), cubic(&old_right, pos));
            assert_eq!(
                bits(sample.sample_at(pos)),
                bits(old),
                "at {pos}, {rate} -> {target}"
            );
        }
    }
}

#[test]
fn a_mono_file_reads_the_same_on_both_sides_at_any_rate() {
    let mono = channel(500, 3);
    let doubled: Vec<f32> = mono.iter().flat_map(|s| [*s, *s]).collect();
    for target in [44_100, 48_000] {
        let once = SampleData::from_interleaved(1, 44_100, target, mono.clone());
        let twice = SampleData::from_interleaved(2, 44_100, target, doubled.clone());
        assert_eq!(once.len(), twice.len());
        for step in 0..2_000 {
            let pos = step as f64 * 0.29;
            assert_eq!(bits(once.sample_at(pos)), bits(twice.sample_at(pos)));
        }
        for frame in 0..once.len() {
            assert_eq!(bits(once.frame_at(frame)), bits(twice.frame_at(frame)));
        }
    }
}

#[test]
fn a_read_at_the_end_of_the_longest_length_does_not_overflow() {
    let held = super::store::Frames::F32(super::store::Channels::new(
        channel(64, 7),
        Some(channel(64, 8)),
    ));
    let len = isize::MAX as usize;
    let ratio = 64.0 / len as f64;
    for pos in [len as f64 - 1.0, len as f64 - 0.5, len as f64 * 2.0] {
        let (left, right) = held.cubic_converted(pos, len, ratio);
        assert!(left.is_finite() && right.is_finite(), "at {pos}");
        let (left, right) = held.cubic(pos);
        assert!(left.is_finite() && right.is_finite(), "at {pos}");
    }
}
