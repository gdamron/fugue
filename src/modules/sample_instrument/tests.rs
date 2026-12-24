use super::*;
use crate::factory::ModuleFactory;
use crate::test_support::wav::{write_level_wav, write_levels_wav};
use crate::{ControlSurface, ControlValue};

type Surface = Arc<dyn ControlSurface + Send + Sync>;

/// An instrument and its surface. A test writes the instrument's controls
/// on the module itself, applied at once, as the audio thread applies a
/// request; [`swap_asset`] writes a zone's sample.
fn build_instrument(config: serde_json::Value) -> (Box<dyn crate::Module + Send>, Surface) {
    let result = SampleInstrumentFactory.build(44_100, &config).unwrap();
    let surface = result.control_surface.unwrap();
    let module = match result.module {
        crate::factory::GraphModule::Module(module) => module,
        crate::factory::GraphModule::Sink(_) => panic!("sample_instrument is not a sink"),
    };
    (module, surface)
}

/// Loads `asset` into zone `zone` of an instrument of `zones` zones, as a
/// control thread does, and applies it, as the audio thread does.
fn swap_asset(
    instrument: &mut Box<dyn crate::Module + Send>,
    surface: &Surface,
    (zone, zones): (usize, usize),
    asset: &str,
) {
    let key = format!("asset.{zone}");
    let (payload, _) = surface
        .prepare_payload(&key, &asset.into())
        .expect("a declared surface with context")
        .unwrap();
    let index = index_of(InstrumentControl::Asset(zone), zones);
    let retired = instrument.apply_payload(index, payload).ok().unwrap();
    drop(retired);
}

fn freq(note: u8) -> f32 {
    crate::music::Note::new(note).frequency()
}

/// Runs `frames` frames one block-of-one at a time, so `get_output` (which
/// reads frame 0 of the last block) reports the most recent frame.
fn run(instrument: &mut Box<dyn crate::Module + Send>, frames: usize) {
    for _ in 0..frames {
        instrument.process(1);
    }
}

/// 16-bit WAV quantization tolerance.
const TOL: f32 = 2e-3;

#[test]
fn test_gate_starts_note_at_zone_root() {
    let path = write_level_wav(0.5, 8);
    let config = serde_json::json!({
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    // No gate yet: silence.
    instrument.process(1);
    assert_eq!(instrument.get_output("audio_left").unwrap(), 0.0);

    instrument.set_input("frequency", freq(60)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.5).abs() < TOL);
    assert!((instrument.get_output("audio_right").unwrap() - 0.5).abs() < TOL);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_note_resolves_to_containing_zone() {
    let low = write_level_wav(0.2, 8);
    let high = write_level_wav(0.4, 8);
    let config = serde_json::json!({
        "zones": [
            { "root_note": 48, "key_range": [36, 59], "asset": low.to_str().unwrap() },
            { "root_note": 72, "key_range": [60, 84], "asset": high.to_str().unwrap() }
        ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    // Note 62 lands in the second zone's range (constant sample, so the
    // pitch ratio does not change the level).
    instrument.set_input("frequency", freq(62)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.4).abs() < TOL);

    let _ = std::fs::remove_file(low);
    let _ = std::fs::remove_file(high);
}

#[test]
fn test_note_outside_all_ranges_resolves_to_nearest_zone() {
    let low = write_level_wav(0.2, 64);
    let high = write_level_wav(0.4, 64);
    let config = serde_json::json!({
        "zones": [
            { "root_note": 48, "key_range": [40, 56], "asset": low.to_str().unwrap() },
            { "root_note": 72, "key_range": [64, 80], "asset": high.to_str().unwrap() }
        ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    // Note 30 is below every range: nearest is the low zone.
    instrument.set_input("frequency", freq(30)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.2).abs() < TOL);

    // Note 61 sits between the ranges, nearer the high zone's edge (64)
    // than the low zone's (56).
    instrument.set_input("gate", 0.0).unwrap();
    instrument.process(1);
    instrument.set_input("frequency", freq(61)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    // Both notes sound (the first is releasing); the new one adds 0.4.
    let level = instrument.get_output("audio_left").unwrap();
    assert!(level > 0.4 - TOL, "{level}");

    let _ = std::fs::remove_file(low);
    let _ = std::fs::remove_file(high);
}

#[test]
fn test_pitch_ratio_derives_from_zone_root() {
    // A rising staircase distinguishes read-head speeds: at an octave above
    // the root the head advances two frames per output frame.
    let path = write_levels_wav(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8]);
    let config = serde_json::json!({
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    instrument.set_input("frequency", freq(72)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.1).abs() < TOL);
    instrument.process(1);
    // One frame later the head sits at source frame ~2.
    assert!((instrument.get_output("audio_left").unwrap() - 0.3).abs() < 2.0 * TOL);
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.5).abs() < 2.0 * TOL);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_gate_fall_releases_with_fade() {
    let path = write_level_wav(0.4, 44_100);
    let config = serde_json::json!({
        // The 1 ms floor: a ~44-frame release fade at 44.1 kHz.
        "release": 0.001,
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    instrument.set_input("frequency", freq(60)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(2);

    instrument.set_input("gate", 0.0).unwrap();
    // The release frame still sounds at full level, then fades strictly
    // (no jump to silence) and reaches zero within ~45 frames.
    instrument.process(1);
    let mut last = instrument.get_output("audio_left").unwrap();
    assert!((last - 0.4).abs() < TOL);
    for frame in 0..50 {
        instrument.process(1);
        let level = instrument.get_output("audio_left").unwrap();
        assert!(
            level < last || (level == 0.0 && last == 0.0),
            "fade stalled at frame {frame}: {last} -> {level}"
        );
        assert!(last - level < 0.02, "fade jumped at frame {frame}");
        last = level;
    }
    assert_eq!(last, 0.0);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_two_notes_in_same_zone_do_not_choke() {
    let path = write_level_wav(0.3, 44_100);
    let config = serde_json::json!({
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    // Two held notes resolving to the same zone, via control-thread events.
    instrument.set_control("note_on", 60.0).unwrap();
    instrument.set_control("note_on", 64.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.6).abs() < 2.0 * TOL);

    // Releasing one leaves the other sustaining: after the default 0.1 s
    // release has run out, exactly one voice's level remains.
    instrument.set_control("note_off", 60.0).unwrap();
    run(&mut instrument, 44_100 / 5);
    assert!((instrument.get_output("audio_left").unwrap() - 0.3).abs() < 2.0 * TOL);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_retrigger_same_note_reuses_its_voice() {
    // A sample that opens loud then holds quiet distinguishes a restart from
    // a continuation.
    let mut levels = vec![0.5];
    levels.extend(std::iter::repeat_n(0.1, 2000));
    let path = write_levels_wav(&levels);
    let config = serde_json::json!({
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    instrument.set_control("note_on", 60.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.5).abs() < TOL);
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.1).abs() < TOL);

    instrument.set_control("note_on", 60.0).unwrap();
    instrument.process(1);
    // Restarted from the top of the sample on the same voice. The taken-over
    // note's 0.1 tail rides along under the declick ramp, so the frame is
    // the restart plus that tail — not two full voices.
    assert!((instrument.get_output("audio_left").unwrap() - 0.6).abs() < 2.0 * TOL);

    // Once the ramp has run out only the restarted note remains.
    run(&mut instrument, 300);
    assert!((instrument.get_output("audio_left").unwrap() - 0.1).abs() < TOL);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_gate_fall_releases_held_note_after_frequency_moves() {
    // A sequencer may move `frequency` to the next note before the current
    // note's gate falls; the falling edge must still release the sounding
    // voice rather than leaving it stuck on forever.
    let path = write_level_wav(0.4, 44_100);
    let config = serde_json::json!({
        "release": 0.001,
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    instrument.set_input("frequency", freq(60)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(2);
    assert!((instrument.get_output("audio_left").unwrap() - 0.4).abs() < TOL);

    instrument.set_input("frequency", freq(67)).unwrap();
    instrument.set_input("gate", 0.0).unwrap();
    run(&mut instrument, 64);
    assert_eq!(instrument.get_output("audio_left").unwrap(), 0.0);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_note_off_control_only_releases_its_own_note() {
    // The explicit control is strictly keyed: releasing a note the pool
    // already stole must not cut an unrelated held note.
    let path = write_level_wav(0.4, 44_100);
    let config = serde_json::json!({
        "release": 0.001,
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    instrument.set_control("note_on", 60.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.4).abs() < TOL);

    instrument.set_control("note_off", 64.0).unwrap();
    run(&mut instrument, 64);
    // Note 60 is still held.
    assert!((instrument.get_output("audio_left").unwrap() - 0.4).abs() < TOL);

    instrument.set_control("note_off", 60.0).unwrap();
    run(&mut instrument, 64);
    assert_eq!(instrument.get_output("audio_left").unwrap(), 0.0);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_velocity_scales_note_level() {
    let path = write_level_wav(0.5, 8);
    let config = serde_json::json!({
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    instrument.set_input("frequency", freq(60)).unwrap();
    instrument.set_input("velocity", 0.5).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.25).abs() < TOL);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_zone_level_control_scales_output() {
    let path = write_level_wav(0.5, 1_000);
    let config = serde_json::json!({
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap(), "level": 0.5 } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    instrument.set_input("frequency", freq(60)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.25).abs() < TOL);

    // A sounding zone glides to its new level (see `tests/levels`).
    instrument.set_control("level.0", 1.0).unwrap();
    run(
        &mut instrument,
        crate::modules::mixer::gain_ramp_frames(44_100) as usize,
    );
    assert!((instrument.get_output("audio_left").unwrap() - 0.5).abs() < TOL);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_asset_swap_keeps_sounding_voice_on_old_buffer() {
    let original = write_level_wav(0.5, 44_100);
    let replacement = write_level_wav(0.25, 44_100);
    let config = serde_json::json!({
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": original.to_str().unwrap() } ]
    });
    let (mut instrument, surface) = build_instrument(config);

    instrument.set_control("note_on", 60.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.5).abs() < TOL);

    swap_asset(
        &mut instrument,
        &surface,
        (0, 1),
        replacement.to_str().unwrap(),
    );
    // The sounding voice latched the old buffer at note-on.
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.5).abs() < TOL);

    // A different note starts on the new buffer; both sound together.
    instrument.set_control("note_on", 64.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.75).abs() < 2.0 * TOL);

    let _ = std::fs::remove_file(original);
    let _ = std::fs::remove_file(replacement);
}

#[test]
fn test_voice_pool_steals_oldest_when_exhausted() {
    let path = write_level_wav(0.2, 44_100);
    let config = serde_json::json!({
        "voice_count": 2,
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    for note in [60.0, 64.0, 67.0] {
        instrument.set_control("note_on", note).unwrap();
    }
    instrument.process(1);
    // Three notes into a 2-voice pool: the oldest was stolen. Two notes
    // sound, plus the stolen note's declick tail on the frame it was taken.
    assert!((instrument.get_output("audio_left").unwrap() - 0.6).abs() < 3.0 * TOL);

    // After the ramp only the two live notes remain.
    run(&mut instrument, 300);
    assert!((instrument.get_output("audio_left").unwrap() - 0.4).abs() < 2.0 * TOL);

    let _ = std::fs::remove_file(path);
}

#[test]
fn test_stealing_a_sounding_voice_does_not_step_the_output() {
    // Pool exhaustion must ramp the taken-over note out, not cut it: a hard
    // cut mid-waveform is an audible click. The sample opens with an attack
    // (as a real instrument recording does), so a stealing note contributes
    // ~0 on its first frame and the only thing that could step the mix is
    // the disappearance of the note being taken over.
    const ATTACK: usize = 200;
    let mut levels: Vec<f32> = (0..ATTACK)
        .map(|i| 0.4 * i as f32 / ATTACK as f32)
        .collect();
    levels.extend(std::iter::repeat_n(0.4, 44_100));
    let path = write_levels_wav(&levels);
    let config = serde_json::json!({
        "voice_count": 1,
        "release": 5.0,
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, _surface) = build_instrument(config);

    instrument.set_control("note_on", 60.0).unwrap();
    run(&mut instrument, ATTACK + 64);
    let before = instrument.get_output("audio_left").unwrap();
    assert!((before - 0.4).abs() < TOL, "{before}");

    // A different note steals the only voice while the first is sounding.
    instrument.set_control("note_on", 67.0).unwrap();
    instrument.process(1);
    let after = instrument.get_output("audio_left").unwrap();
    assert!(
        (after - before).abs() < 0.05,
        "steal stepped the output: {before} -> {after}"
    );

    // Every frame across the take-over stays continuous, not just the first.
    for frame in 0..ATTACK {
        instrument.process(1);
        let level = instrument.get_output("audio_left").unwrap();
        assert!(
            (level - before).abs() < 0.08,
            "steal stepped at frame {frame}: {before} -> {level}"
        );
    }

    // The ramp is short: the stolen note's tail is gone well under 10 ms,
    // leaving the new note alone at its own level.
    run(&mut instrument, 441);
    assert!((instrument.get_output("audio_left").unwrap() - 0.4).abs() < TOL);

    let _ = std::fs::remove_file(path);
}

/// Every note written before the instrument runs plays as it binds, in
/// the order written: a chord whole, a release where it was written.
#[test]
fn every_note_written_before_the_instrument_runs_plays_as_it_binds() {
    let asset = write_level_wav(0.5, 44_100);
    let config = serde_json::json!({
        "release": 0.001,
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": asset.to_str().unwrap() } ]
    });
    let (mut instrument, surface) = build_instrument(config);
    let notes = [
        ("note_on", 60.0),
        ("note_on", 64.0),
        ("note_on", 67.0),
        ("note_off", 60.0),
        ("note_off", 72.0),
    ];
    for (key, note) in notes {
        surface.set_control(key, note.into()).unwrap();
    }
    surface.bind(
        crate::invention::declared::Route::Inner,
        instrument.as_mut(),
    );
    run(&mut instrument, 200);
    let heard = instrument.get_output("audio_left").unwrap();
    assert!((heard - 1.0).abs() < 2.0 * TOL, "64 and 67: {heard}");

    let _ = std::fs::remove_file(asset);
}

#[test]
fn test_note_control_validation() {
    let path = write_level_wav(0.5, 8);
    let config = serde_json::json!({
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    });
    let (mut instrument, surface) = build_instrument(config);

    // Past MIDI's range a note is refused as it applies; a fraction rounds.
    for note in [200.0, -1.0, 127.6] {
        assert!(instrument.set_control("note_on", note).is_err(), "{note}");
        assert!(instrument.set_control("note_off", note).is_err(), "{note}");
    }
    instrument.process(1);
    assert_eq!(instrument.get_output("audio_left").unwrap(), 0.0);
    instrument.set_control("note_on", 59.6).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.5).abs() < TOL);
    assert_eq!(instrument.get_control("note_on").unwrap(), 0.0);
    // Not a number: refused as it is written.
    let err = surface
        .set_control("note_on", ControlValue::String("loud".to_string()))
        .unwrap_err();
    assert!(err.contains("Expected numeric control value"), "{err}");

    let _ = std::fs::remove_file(path);
}

mod config;
mod groups;
mod levels;
mod loops;
mod pedal;
mod release_order;
mod release_zero;
mod swaps;
mod velocity;
