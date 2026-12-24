//! A zone's `velocity_range` picks the recording a strike plays: zones on
//! the same keys at different ranges are the dynamics of one note.

use super::{build_instrument, freq, TOL};
use crate::alloc_counter::allocator_events;
use crate::audio_thread::AudioThreadScope;
use crate::modules::sample_instrument::config::parse_config;
use crate::modules::sample_instrument::{controls, SampleInstrument, MAX_VOICES, VELOCITY_IN};
use crate::test_support::wav::write_level_wav;

/// Two zones over every key: `soft` at [0, 0.5] and `loud` at [0.5, 1].
fn two_dynamics(soft: &std::path::Path, loud: &std::path::Path) -> serde_json::Value {
    serde_json::json!({
        "release": 30.0,
        "zones": [
            { "root_note": 60, "key_range": [0, 127], "velocity_range": [0, 0.5],
              "asset": soft.to_str().unwrap() },
            { "root_note": 60, "key_range": [0, 127], "velocity_range": [0.5, 1],
              "asset": loud.to_str().unwrap() },
        ]
    })
}

/// The first frame of a note at C4 struck at `velocity`, over velocity:
/// the level of the recording it plays.
fn recording_heard(config: &serde_json::Value, velocity: f32) -> f32 {
    let (mut instrument, _surface) = build_instrument(config.clone());
    instrument.set_input("frequency", freq(60)).unwrap();
    instrument.set_input("velocity", velocity).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    instrument.get_output("audio_left").unwrap() / velocity
}

#[test]
fn a_strike_plays_the_zone_whose_velocity_range_holds_it() {
    let (soft, loud) = (write_level_wav(0.2, 64), write_level_wav(0.6, 64));
    let config = two_dynamics(&soft, &loud);
    for (velocity, expected) in [(0.3, 0.2), (0.8, 0.6), (0.01, 0.2), (1.0, 0.6)] {
        let heard = recording_heard(&config, velocity);
        assert!(
            (heard - expected).abs() < TOL / velocity,
            "{velocity}: {heard}"
        );
    }
    let _ = std::fs::remove_file(soft);
    let _ = std::fs::remove_file(loud);
}

#[test]
fn a_velocity_connected_but_not_yet_written_is_a_full_strike() {
    let path = write_level_wav(0.5, 8);
    let (mut instrument, _surface) = build_instrument(serde_json::json!({
        "zones": [ { "root_note": 60, "key_range": [0, 127], "asset": path.to_str().unwrap() } ]
    }));
    instrument.set_input_connected(VELOCITY_IN, true);
    instrument.set_input("frequency", freq(60)).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.5).abs() < TOL);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_shared_boundary_goes_up_and_a_gap_goes_to_the_nearest_range() {
    let (soft, loud) = (write_level_wav(0.2, 64), write_level_wav(0.6, 64));
    let shared = two_dynamics(&soft, &loud);
    assert!((recording_heard(&shared, 0.5) - 0.6).abs() < 2.0 * TOL);

    let mut gapped = shared.clone();
    gapped["zones"][0]["velocity_range"] = serde_json::json!([0.0, 0.3]);
    gapped["zones"][1]["velocity_range"] = serde_json::json!([0.7, 0.9]);
    for (velocity, expected) in [(0.4, 0.2), (0.6, 0.6), (0.95, 0.6)] {
        let heard = recording_heard(&gapped, velocity);
        assert!((heard - expected).abs() < 2.0 * TOL, "{velocity}: {heard}");
    }
    // Only a soft zone: a hard strike still sounds, on it.
    let mut soft_only = gapped.clone();
    soft_only["zones"] = serde_json::json!([gapped["zones"][0]]);
    assert!((recording_heard(&soft_only, 1.0) - 0.2).abs() < TOL);
    let _ = std::fs::remove_file(soft);
    let _ = std::fs::remove_file(loud);
}

#[test]
fn a_key_struck_again_at_another_dynamic_leaves_the_first_ringing() {
    let (soft, loud) = (write_level_wav(0.2, 4096), write_level_wav(0.6, 4096));
    let (mut instrument, _surface) = build_instrument(two_dynamics(&soft, &loud));
    instrument.set_input("frequency", freq(60)).unwrap();
    instrument.set_input("velocity", 0.3).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    instrument.set_input("gate", 0.0).unwrap();
    instrument.process(1);
    instrument.set_input("velocity", 0.8).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    // The soft note rings on under its 30 s release beside the loud one.
    let both = instrument.get_output("audio_left").unwrap();
    assert!((both - (0.2 * 0.3 + 0.6 * 0.8)).abs() < 2.0 * TOL, "{both}");

    // The key's note off stops the loud note; the soft one rings on.
    instrument.set_control("release", 0.0).unwrap();
    instrument.set_control("note_off", 60.0).unwrap();
    super::run(&mut instrument, 2000);
    let soft_alone = instrument.get_output("audio_left").unwrap();
    assert!((soft_alone - 0.2 * 0.3).abs() < 2.0 * TOL, "{soft_alone}");
    let _ = std::fs::remove_file(soft);
    let _ = std::fs::remove_file(loud);
}

#[test]
fn eighty_eight_keys_at_four_dynamics_play_sixteen_notes_on_their_zones() {
    let wav = write_level_wav(0.5, 44_100);
    let asset = wav.to_str().unwrap();
    let dynamics = [[0.0, 0.25], [0.25, 0.5], [0.5, 0.75], [0.75, 1.0]];
    let zones: Vec<serde_json::Value> = (21..=108)
        .flat_map(|key| {
            dynamics.iter().map(move |range| {
                serde_json::json!({ "root_note": key, "key_range": [key, key],
                    "velocity_range": range, "asset": asset })
            })
        })
        .collect();
    let config = serde_json::json!({ "voice_count": MAX_VOICES, "zones": zones });
    let parsed = parse_config(&config).unwrap();
    let (specs, voices) = (parsed.specs, parsed.voices);
    assert_eq!(specs.len(), 352);
    let built = controls::build(44_100, parsed.release, &specs, None, true).unwrap();
    let mut instrument = SampleInstrument::new(
        built.table,
        built.cells,
        &specs,
        (built.audio, built.sounding),
        voices,
        44_100,
    );

    let strikes: Vec<(u8, f32)> = (0..16)
        .map(|n| (21 + n * 5, [0.1, 0.3, 0.6, 0.9][usize::from(n) % 4]))
        .collect();
    let ((), allocs, frees) = allocator_events(|| {
        let _audio = AudioThreadScope::enter();
        for &(key, velocity) in &strikes {
            instrument.note_on(freq(key), velocity);
            crate::Module::process(&mut instrument, 1);
        }
    });
    assert_eq!((allocs, frees), (0, 0));
    for (n, &(key, velocity)) in strikes.iter().enumerate() {
        let voice = instrument
            .voices
            .iter()
            .find(|voice| voice.active && voice.note == key)
            .unwrap_or_else(|| panic!("note {n} ({key}) still sounds"));
        let expected = usize::from(key - 21) * 4 + (velocity * 4.0) as usize;
        assert_eq!(voice.zone, expected, "note {n} at {key}, {velocity}");
    }
    let _ = std::fs::remove_file(wav);
}

#[test]
fn a_velocity_range_that_cannot_work_is_refused_naming_its_zone() {
    let wav = write_level_wav(0.5, 8);
    let asset = wav.to_str().unwrap();
    let ok = serde_json::json!({ "root_note": 60, "asset": asset });
    for (range, expected) in [
        (
            serde_json::json!([0.8, 0.2]),
            "zones[1]: 'velocity_range' low (0.8) exceeds high (0.2)",
        ),
        (
            serde_json::json!([0.0, 1.5]),
            "zones[1]: 'velocity_range' bounds must be from 0 to 1",
        ),
        (
            serde_json::json!([-0.1, 0.5]),
            "zones[1]: 'velocity_range' bounds must be from 0 to 1",
        ),
        (
            serde_json::json!([0.5]),
            "zones[1]: 'velocity_range' must be [low, high]",
        ),
        (
            serde_json::json!(["soft", 1]),
            "'zones[1].velocity_range[0]' expects a finite number",
        ),
    ] {
        let bad = serde_json::json!({ "root_note": 62, "asset": asset, "velocity_range": range });
        let config = serde_json::json!({ "zones": [ok, bad] });
        let error = parse_config(&config).err().unwrap();
        assert!(error.contains(expected), "{range}: {error}");
    }
    let _ = std::fs::remove_file(wav);
}
