//! The master meter of a running invention.

use super::*;
use crate::invention::manual_backend::{start_manual, SAMPLE_RATE};

#[test]
fn master_meter_reports_output_levels_on_the_audio_clock() {
    // Built at one rate and rendered at another: the audio clock counts the
    // backend's frames, so it reports the backend's rate.
    let invention = Invention::from_json(SINE).unwrap();
    let (runtime, _) = InventionBuilder::new(44_100).build(invention).unwrap();
    let (running, pump) = start_manual(runtime);

    // Each reading drains the meter, so together they tile the audio clock.
    let mut end = 0;
    for blocks in [1, 3, 8] {
        pump.render(blocks);
        let levels = running.master_meter();
        for (rms, peak) in [
            (levels.left_rms, levels.left_peak),
            (levels.right_rms, levels.right_peak),
        ] {
            assert!(peak > 0.0 && peak <= 1.0, "peak {peak}");
            let rms = rms.expect("a window with audio has an RMS");
            assert!(rms > 0.0 && rms <= peak, "RMS {rms} with peak {peak}");
        }
        assert_eq!(levels.sample_rate, SAMPLE_RATE);
        assert_eq!(levels.frames, 64 * blocks as u64);
        end += levels.frames;
        assert_eq!(levels.end_frame, end);
    }
}
