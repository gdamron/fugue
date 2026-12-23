//! The master spectrum tap, end to end through a running invention.

use super::*;
use crate::invention::manual_backend::{start_manual, Pump};
use crate::rpc::{SpectrogramEncoding, SpectrogramMagnitudes};
use crate::spectrum::{SpectrumAnalyzer, SpectrumConfig};

fn running_sine() -> (RunningInvention, Pump) {
    let invention = Invention::from_json(
        r#"{
            "version": "1.0.0",
            "modules": [
                { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
                { "id": "dac", "type": "dac" }
            ],
            "connections": [
                { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
            ]
        }"#,
    )
    .unwrap();
    let (runtime, _) = InventionBuilder::new(48_000).build(invention).unwrap();
    start_manual(runtime)
}

#[test]
fn spectrum_reader_hears_the_master_output() {
    let (running, pump) = running_sine();
    assert!(
        !running.spectrum_collecting(),
        "collection stays off until asked for"
    );

    let mut reader = running.spectrum_reader();
    assert!(
        running.spectrum_collecting(),
        "a reader turns collection on"
    );

    let played = pump.render(16);
    let mut out = vec![0.0; 4_096];
    let read = reader.read(&mut out);
    let peak = |samples: &[f32]| samples.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
    assert_eq!(read.count, played.len());
    assert!(peak(&played) > 0.1);
    assert_eq!(peak(&out[..read.count]), peak(&played));

    drop(reader);
    assert!(
        !running.spectrum_collecting(),
        "a dropped reader stops collection"
    );
    running.stop();
}

#[test]
fn an_analyser_finds_the_tone_in_the_master_output() {
    let (running, pump) = running_sine();
    let config = SpectrumConfig {
        fft_size: 2048,
        hop_size: 1024,
        encoding: SpectrogramEncoding::F32Json,
        ..Default::default()
    };
    let bin_hz = 48_000.0 / config.fft_size as f32;
    let mut analyzer =
        SpectrumAnalyzer::new(running.spectrum_reader(), 48_000, "master:1", config).unwrap();

    // Enough blocks to fill several frames.
    let mut tile = None;
    for _ in 0..16 {
        pump.render(16);
        while let Some(next) = analyzer.poll() {
            tile = Some(next);
        }
    }
    let tile = tile.expect("the analyser should have produced a tile");
    assert!(tile.matches(analyzer.meta()));

    let bin_count = analyzer.meta().frequency.bin_count as usize;
    let SpectrogramMagnitudes::Numbers(levels) = &tile.magnitudes else {
        panic!("asked for decibels as numbers");
    };
    let peak = levels[..bin_count]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
        .map(|(bin, _)| bin)
        .unwrap();
    let peak_hz = peak as f32 * bin_hz;
    assert!(
        (peak_hz - 440.0).abs() < bin_hz,
        "expected the peak near 440 Hz, got {peak_hz} Hz"
    );

    drop(analyzer);
    assert!(
        !running.spectrum_collecting(),
        "a finished analyser stops collection"
    );
    running.stop();
}
