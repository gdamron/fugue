//! Criterion: an invention whose output stays within the clamp's range
//! renders bit for bit as it would unclamped. The hashes below pin the
//! unclamped render.

use super::support::*;

const FRAMES: usize = 24_000;

/// Where the pinned hashes were computed, and so where they are compared.
/// Everywhere the render is compared sample for sample with the live one.
pub const PINNED_PLATFORM: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));

fn render_hash(json: &str) -> u64 {
    hash(&offline(json, FRAMES, 512))
}

fn assert_untouched(json: &str, pinned: u64, what: &str) {
    let out = offline(json, FRAMES, 512);
    assert!(
        out.iter().all(|x| (-1.0..=MAX_BELOW_ONE).contains(x)),
        "{what} stays within the clamp's range"
    );
    assert!(out.iter().any(|x| x.abs() > 0.1), "{what} is audible");
    assert_eq!(render_hash(json), hash(&out), "{what} repeats");
    let live = Live::start(json);
    let graph_output = live.capture(FRAMES - FRAMES % 64);
    live.running.stop();
    for (i, (got, raw)) in out.iter().zip(&graph_output).enumerate() {
        assert_eq!(got.to_bits(), raw.to_bits(), "{what} sample {i}");
    }
    // Last, so a difference from the live render names its sample first.
    if PINNED_PLATFORM {
        assert_eq!(hash(&out), pinned, "{what} renders as it always did");
    }
}

#[test]
fn a_quiet_sine_is_unchanged() {
    assert_untouched(&tone("sine", 440.0, -9.0), SINE, "quiet sine");
}

#[test]
fn a_soft_clipped_sine_is_unchanged() {
    assert_untouched(&soft_clipped_sine(), SOFT_CLIPPED, "soft-clipped sine");
}

pub const SINE: u64 = 16024865619876545429;
pub const SOFT_CLIPPED: u64 = 16837018566101635605;
