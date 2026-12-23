//! Tests for the spectrum analyser.

use super::*;
use crate::spectrum::{SpectrumTap, MAX_HISTORY_FRAMES};
use std::f32::consts::PI;

mod encoding;
mod timeline;

const RATE: u32 = 48_000;

fn config() -> SpectrumConfig {
    SpectrumConfig {
        fft_size: 256,
        hop_size: 128,
        max_frames_per_tile: 4,
        // Decibels as numbers, so levels can be checked to 0.1 dB.
        encoding: SpectrogramEncoding::F32Json,
        ..Default::default()
    }
}

fn analyzer(config: SpectrumConfig) -> (SpectrumTap, SpectrumAnalyzer) {
    let tap = SpectrumTap::new();
    let reader = tap.reader();
    let analyzer = SpectrumAnalyzer::new(reader, RATE, "test", config).unwrap();
    (tap, analyzer)
}

/// Feeds `samples` of a sine at `hz`, peaking at `amplitude`.
fn feed_tone(tap: &SpectrumTap, hz: f32, amplitude: f32, samples: usize, phase: &mut f32) {
    let block: Vec<f32> = (0..samples)
        .map(|_| {
            let value = amplitude * (*phase).sin();
            *phase += 2.0 * PI * hz / RATE as f32;
            value
        })
        .collect();
    tap.observe_block(&block, &block, block.len());
}

fn feed_silence(tap: &SpectrumTap, samples: usize) {
    let block = vec![0.0; samples];
    tap.observe_block(&block, &block, block.len());
}

fn feed_constant(tap: &SpectrumTap, value: f32, samples: usize) {
    let block = vec![value; samples];
    tap.observe_block(&block, &block, block.len());
}

/// Every tile the analyser will currently produce.
fn drain(analyzer: &mut SpectrumAnalyzer) -> Vec<SpectrogramTile> {
    let mut tiles = Vec::new();
    while let Some(tile) = analyzer.poll() {
        tiles.push(tile);
    }
    tiles
}

/// A tile's decibel levels, from JSON numbers.
fn levels(tile: &SpectrogramTile) -> &[f32] {
    match &tile.magnitudes {
        SpectrogramMagnitudes::Numbers(values) => values,
        other => panic!("expected decibels as numbers, got {other:?}"),
    }
}

/// Loudest bin of a tile's first frame.
fn peak_bin(tile: &SpectrogramTile, bin_count: usize) -> usize {
    levels(tile)[..bin_count]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
        .map(|(bin, _)| bin)
        .unwrap()
}

#[test]
fn describes_its_own_analysis() {
    let (_tap, analyzer) = analyzer(config());
    let meta = analyzer.meta();
    assert_eq!(meta.stream_id, "test");
    assert_eq!(meta.provenance.fft_size, 256);
    assert_eq!(meta.provenance.hop_size, 128);
    assert_eq!(meta.frequency.bin_count, 129);
    assert_eq!(meta.frequency.bin_hz, RATE as f32 / 256.0);
    assert_eq!(meta.encoding, SpectrogramEncoding::F32Json);
    assert_eq!(meta.frequency.spacing, SpectrogramBinSpacing::Linear);
    assert_eq!(
        meta.provenance.source, "sink:master",
        "the source comes from the reader, not from configuration"
    );
}

#[test]
fn rejects_settings_a_stream_cannot_recover_from() {
    for bad in [
        SpectrumConfig {
            fft_size: 300,
            ..config()
        },
        SpectrumConfig {
            fft_size: 16,
            hop_size: 16,
            ..config()
        },
        SpectrumConfig {
            hop_size: 0,
            ..config()
        },
        SpectrumConfig {
            hop_size: 512,
            fft_size: 256,
            ..config()
        },
        SpectrumConfig {
            floor_db: 0.0,
            ceiling_db: -100.0,
            ..config()
        },
        SpectrumConfig {
            floor_db: 0.0,
            ceiling_db: 0.0,
            ..config()
        },
        SpectrumConfig {
            floor_db: f32::NEG_INFINITY,
            ..config()
        },
        SpectrumConfig {
            ceiling_db: f32::NAN,
            ..config()
        },
        SpectrumConfig {
            encoding: SpectrogramEncoding::Unsupported,
            ..config()
        },
        SpectrumConfig {
            history_frames: 0,
            ..config()
        },
        SpectrumConfig {
            fft_size: 8_192,
            hop_size: 4_096,
            ..config()
        },
        SpectrumConfig {
            history_frames: MAX_HISTORY_FRAMES + 1,
            ..config()
        },
        SpectrumConfig {
            // Would ask for terabytes when a tile is allocated.
            max_frames_per_tile: u32::MAX,
            ..config()
        },
        SpectrumConfig {
            max_frames_per_tile: 0,
            ..config()
        },
    ] {
        assert!(bad.validate().is_err(), "accepted {bad:?}");
    }
    let tap = SpectrumTap::new();
    assert!(SpectrumAnalyzer::new(tap.reader(), 0, "s", config()).is_err());
}

#[test]
fn produces_nothing_until_a_whole_frame_is_available() {
    let (tap, mut analyzer) = analyzer(config());
    feed_silence(&tap, 255);
    assert!(analyzer.poll().is_none());
    feed_silence(&tap, 1);
    let tile = analyzer.poll().expect("a full frame completed");
    assert_eq!(tile.start_frame, 0);
    assert_eq!(tile.frame_count, 1);
}

#[test]
fn reports_silence_at_the_floor() {
    let (tap, mut analyzer) = analyzer(config());
    feed_silence(&tap, 1024);
    let tile = analyzer.poll().unwrap();
    assert!(levels(&tile).iter().all(|db| *db == -100.0));
}

#[test]
fn puts_a_tone_in_its_own_bin_at_the_right_level_whatever_the_window_and_size() {
    use crate::rpc::SpectrogramWindow::{Blackman, Hamming, Hann, Rectangular};
    let bin = 20;
    for window in [Rectangular, Hann, Hamming, Blackman] {
        for fft_size in [256, 1024] {
            let (tap, mut analyzer) = analyzer(SpectrumConfig {
                window,
                fft_size,
                ..config()
            });
            let hz = bin as f32 * RATE as f32 / fft_size as f32;
            feed_tone(&tap, hz, 1.0, 4096, &mut 0.0);

            let tile = analyzer.poll().expect("whole frames");
            assert_eq!(peak_bin(&tile, fft_size / 2 + 1), bin);
            let peak = levels(&tile)[bin];
            assert!(
                peak.abs() < 0.5,
                "{window:?} at {fft_size}: a full-scale sine reads {peak} dBFS"
            );
        }
    }
}

#[test]
fn does_not_overstate_dc_or_nyquist() {
    // Both bins lack a mirror image, so the doubling a real sine needs
    // would report them 6 dB high.
    let (dc_tap, mut dc_analyzer) = analyzer(config());
    feed_constant(&dc_tap, 1.0, 4096);
    dc_analyzer.poll().expect("the start-up frame");
    let dc = levels(&dc_analyzer.poll().expect("a steady-state frame"))[0];
    assert!(dc.abs() < 0.5, "full-scale DC should read 0 dBFS, got {dc}");

    let (nyquist_tap, mut nyquist_analyzer) = analyzer(config());
    let alternating: Vec<f32> = (0..4096)
        .map(|i| if i % 2 == 0 { 1.0 } else { -1.0 })
        .collect();
    nyquist_tap.observe_block(&alternating, &alternating, alternating.len());
    nyquist_analyzer.poll().expect("the start-up frame");
    let tile = nyquist_analyzer.poll().expect("a steady-state frame");
    let nyquist = levels(&tile)[128];
    assert!(
        nyquist.abs() < 0.5,
        "full-scale Nyquist should read 0 dBFS, got {nyquist}"
    );
}

#[test]
fn scales_levels_with_amplitude() {
    let mut found = Vec::new();
    for amplitude in [1.0, 0.5, 0.25] {
        let (tap, mut analyzer) = analyzer(config());
        let mut phase = 0.0;
        feed_tone(
            &tap,
            20.0 * RATE as f32 / 256.0,
            amplitude,
            4096,
            &mut phase,
        );
        analyzer.poll().expect("the start-up frame");
        let tile = analyzer.poll().expect("a steady-state frame");
        found.push(levels(&tile)[20]);
    }
    // Halving amplitude is 6 dB down, twice over.
    assert!((found[0] - found[1] - 6.0).abs() < 0.5, "{found:?}");
    assert!((found[1] - found[2] - 6.0).abs() < 0.5, "{found:?}");
}

#[test]
fn fills_tiles_up_to_the_declared_limit() {
    let (tap, mut analyzer) = analyzer(config());
    feed_silence(&tap, 256 + 128 * 9);
    let first = analyzer.poll().unwrap();
    assert_eq!(first.frame_count, 4, "a full tile is four frames here");
    assert_eq!(first.start_frame, 0);
    assert_eq!(first.tile_seq, 0);
    assert_eq!(levels(&first).len(), 4 * 129);
    assert!(first.matches(analyzer.meta()));

    let second = analyzer.poll().unwrap();
    assert_eq!(second.start_frame, 4, "tiles continue where the last ended");
    assert_eq!(second.tile_seq, 1);
    assert_eq!(second.frame_count, 4);
}

#[test]
fn numbers_frames_by_position_in_the_stream() {
    let (tap, mut analyzer) = analyzer(config());
    let hop = 128u64;
    let mut fed = 0u64;
    let mut expected = 0u64;
    for _ in 0..6 {
        feed_silence(&tap, 128 * 4);
        fed += 128 * 4;
        for tile in drain(&mut analyzer) {
            assert_eq!(tile.start_frame, expected);
            expected += tile.frame_count as u64;
        }
        // Every frame whose window has arrived in full, and no more.
        let complete = (fed.saturating_sub(256) / hop) + 1;
        assert_eq!(expected, complete, "after {fed} samples");
    }
}

#[test]
fn dropping_the_analyser_stops_collecting() {
    let (tap, analyzer) = analyzer(config());
    assert!(tap.is_collecting());
    drop(analyzer);
    assert!(
        !tap.is_collecting(),
        "an abandoned analyser must not leave the audio thread collecting"
    );
}
