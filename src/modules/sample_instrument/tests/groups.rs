//! Zones in groups: `groups` builds and loads one group's zones (and those
//! in none), keeps every zone's place, and plays notes among them without
//! allocating on the audio thread.

use super::{build_instrument, TOL};
use crate::alloc_counter::allocator_events;
use crate::audio_thread::AudioThreadScope;
use crate::factory::ModuleFactory;
use crate::modules::sample_instrument::controls::{control_at, index_of, InstrumentControl};
use crate::modules::sample_instrument::SampleInstrumentFactory;
use crate::test_support::wav::{self, write_level_wav};
use crate::ControlValue;
use tempfile::TempDir;

/// Two velocity layers over every key, `soft` and `loud`, recorded in `dir`
/// at 0.25 and 0.75, and a zone in no group at the top key at 0.5.
/// `missing` names a group whose recording is not on disk.
fn layered(dir: &TempDir, groups: Option<&str>, missing: Option<&str>) -> serde_json::Value {
    let recording = |group: &str, level: f32| {
        let path = dir.path().join(format!("{group}.wav"));
        if missing != Some(group) {
            wav::write(&path, wav::int16(1, 44_100), [wav::as_i16(level); 44_100]);
        }
        path.to_str().unwrap().to_string()
    };
    let mut config = serde_json::json!({ "zones": [
        { "root_note": 60, "key_range": [0, 126], "velocity_range": [0.0, 0.5],
          "asset": recording("soft", 0.25), "group": "soft" },
        { "root_note": 60, "key_range": [0, 126], "velocity_range": [0.5, 1.0],
          "asset": recording("loud", 0.75), "group": "loud" },
        { "root_note": 127, "key_range": [127, 127], "asset": recording("top", 0.5) },
    ] });
    if let Some(groups) = groups {
        config["groups"] = groups.into();
    }
    config
}

#[test]
fn groups_is_listed_after_every_zone_control() {
    for zones in [0, 1, 3] {
        let index = index_of(InstrumentControl::Groups, zones);
        assert_eq!(control_at(index, zones), Some(InstrumentControl::Groups));
        assert_eq!(usize::from(index.0), 3 + 3 * zones);
    }
}

#[test]
fn a_named_group_plays_every_velocity_from_its_zones_without_allocating() {
    let dir = tempfile::tempdir().unwrap();
    let (mut instrument, surface) = build_instrument(layered(&dir, Some("loud"), Some("soft")));
    assert_eq!(surface.get_control("groups").unwrap(), "loud".into());
    let ((), allocs, frees) = allocator_events(|| {
        let _audio = AudioThreadScope::enter();
        // `note_on` strikes at full velocity; the gate below at a soft one.
        instrument.set_control("note_on", 60.0).unwrap();
        instrument.process(1);
    });
    assert_eq!((allocs, frees), (0, 0));
    assert!((instrument.get_output("audio_left").unwrap() - 0.75).abs() < TOL);

    let (mut instrument, _) = build_instrument(layered(&dir, Some("loud"), Some("soft")));
    instrument.set_input("velocity", 0.1).unwrap();
    instrument.set_input("frequency", 261.6256).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    let sounded = instrument.get_output("audio_left").unwrap();
    assert!(
        (sounded - 0.1 * 0.75).abs() < TOL,
        "soft strike, loud zone: {sounded}"
    );
}

/// The sound of a strike at `velocity` on middle C, on its first frame.
fn struck(config: serde_json::Value, velocity: f32) -> f32 {
    let (mut instrument, _) = build_instrument(config);
    instrument.set_input("velocity", velocity).unwrap();
    instrument.set_input("frequency", 261.6256).unwrap();
    instrument.set_input("gate", 1.0).unwrap();
    instrument.process(1);
    instrument.get_output("audio_left").unwrap()
}

#[test]
fn a_note_from_another_group_sounds_as_loud_as_the_full_instrument_plays_it() {
    let dir = tempfile::tempdir().unwrap();
    let with_loudness = |groups| {
        let mut config = layered(&dir, groups, None);
        config["zones"][0]["loudness"] = 0.25.into();
        config["zones"][1]["loudness"] = 0.75.into();
        config["zones"][1]["level"] = 0.5.into();
        config
    };
    let full = struck(with_loudness(None), 0.1);
    assert!((full - 0.1 * 0.25).abs() < TOL, "{full}");
    let loud = struck(with_loudness(Some("loud")), 0.1);
    assert!((loud - full).abs() < TOL, "loud alone {loud}, full {full}");
    // Within its own range the chosen zone plays as it always does.
    let strike = struck(with_loudness(Some("loud")), 0.8);
    assert!((strike - 0.8 * 0.5 * 0.75).abs() < TOL, "{strike}");
}

#[test]
fn a_mistyped_loudness_scales_a_note_at_most_sixteen_times() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = layered(&dir, Some("soft"), None);
    config["zones"][0]["loudness"] = 0.001.into();
    config["zones"][1]["loudness"] = 1.0.into();
    let strike = struck(config, 0.8);
    assert!((strike - 0.8 * 0.25 * 16.0).abs() < TOL, "{strike}");
}

#[test]
fn a_note_the_full_instrument_mutes_stays_muted_and_an_overflow_is_not_scaled() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = layered(&dir, Some("loud"), None);
    config["zones"][0]["loudness"] = 0.25.into();
    config["zones"][1]["loudness"] = 0.75.into();
    config["zones"][0]["level"] = 0.0.into();
    assert_eq!(struck(config, 0.1), 0.0);
    let mut config = layered(&dir, Some("loud"), None);
    for zone in 0..2 {
        config["zones"][zone]["loudness"] = 3.0e38.into();
        config["zones"][zone]["level"] = 2.0.into();
    }
    let strike = struck(config, 0.1);
    assert!((strike - 0.1 * 2.0 * 0.75).abs() < TOL, "{strike}");
}

#[test]
fn a_zone_loudness_must_be_positive() {
    let dir = tempfile::tempdir().unwrap();
    for loudness in [
        serde_json::json!(0.0),
        serde_json::json!(-1.0),
        serde_json::json!("x"),
    ] {
        let mut config = layered(&dir, None, None);
        config["zones"][1]["loudness"] = loudness.clone();
        let error = SampleInstrumentFactory
            .build(44_100, &config)
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("zones[1]: 'loudness'"),
            "{loudness}: {error}"
        );
    }
}

#[test]
fn a_zone_outside_the_group_takes_no_recording() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_level_wav(0.5, 8);
    let (_, surface) = build_instrument(layered(&dir, Some("loud"), Some("soft")));
    let refused = surface
        .prepare_payload("asset.0", &path.to_str().unwrap().into())
        .unwrap()
        .err()
        .unwrap();
    assert!(refused.contains("outside the group"), "{refused}");
    assert!(surface
        .prepare_payload("asset.1", &path.to_str().unwrap().into())
        .unwrap()
        .is_ok());
}

#[test]
fn a_zone_group_must_be_a_name_other_than_all() {
    let dir = tempfile::tempdir().unwrap();
    for group in [
        serde_json::json!("all"),
        serde_json::json!(""),
        serde_json::json!(3),
    ] {
        let mut config = layered(&dir, None, None);
        config["zones"][0]["group"] = group.clone();
        let error = SampleInstrumentFactory
            .build(44_100, &config)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("zones[0]: 'group'"), "{group}: {error}");
    }
}

#[test]
fn groups_must_be_a_name() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = layered(&dir, None, None);
    config["groups"] = serde_json::json!(["soft"]);
    let error = SampleInstrumentFactory
        .build(44_100, &config)
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("'groups' must be a name"),
        "{error}"
    );
}

#[test]
fn a_live_write_to_groups_names_what_it_takes() {
    let dir = tempfile::tempdir().unwrap();
    let (_, surface) = build_instrument(layered(&dir, Some("soft"), None));
    let unknown = surface
        .prepare_payload("groups", &ControlValue::String("forte".into()))
        .unwrap()
        .err()
        .unwrap();
    assert!(unknown.contains(r#""all", "soft", "loud""#), "{unknown}");
    let known = surface
        .prepare_payload("groups", &ControlValue::String("loud".into()))
        .unwrap()
        .err()
        .unwrap();
    assert!(
        known.contains("edit") && known.contains("reload"),
        "{known}"
    );
}

#[test]
fn a_probe_loads_no_recording() {
    let dir = tempfile::tempdir().unwrap();
    // Every recording missing: a build refuses, a probe still answers.
    let mut config = layered(&dir, None, Some("soft"));
    config["zones"][1]["asset"] = config["zones"][0]["asset"].clone();
    config["zones"][2]["asset"] = config["zones"][0]["asset"].clone();
    assert!(SampleInstrumentFactory.build(44_100, &config).is_err());
    let probed = SampleInstrumentFactory
        .build_for_probe(44_100, &config)
        .unwrap();
    let surface = probed.control_surface.unwrap();
    assert_eq!(surface.get_control("groups").unwrap(), "all".into());
}

#[test]
fn a_development_playing_several_voices_takes_one_group_for_all() {
    let dir = tempfile::tempdir().unwrap();
    let strings = layered(&dir, None, Some("soft"));
    let definition = serde_json::json!({
        "version": "1.0.0",
        "modules": [{ "id": "strings", "type": "sample_instrument", "config": strings }],
        "connections": [],
        "inputs": [{ "name": "frequency", "to": "strings", "to_port": "frequency" },
                   { "name": "gate", "to": "strings", "to_port": "gate" }],
        "outputs": [{ "name": "audio", "from": "strings", "from_port": "audio_left" }],
        "controls": [{ "name": "dynamics", "module": "strings", "control": "groups" }]
    });
    let document = |dynamics: &str| {
        serde_json::json!({
            "version": "1.0.0",
            "developments": [{ "name": "piano", "definition": definition }],
            "modules": [{ "id": "keys", "type": "piano",
                          "config": { "voice_count": 2, "dynamics": dynamics } }],
            "connections": []
        })
        .to_string()
    };
    let mut engine = crate::RenderEngine::new(44_100);
    engine.load_json(&document("loud")).unwrap();
    let refused = engine
        .perform_control("keys", "dynamics", "all".into())
        .unwrap_err()
        .to_string();
    assert!(refused.contains("reload"), "{refused}");
    // Every voice needs its group's recordings: soft's are missing.
    let mut engine = crate::RenderEngine::new(44_100);
    assert!(engine.load_json(&document("soft")).is_err());
}
