//! `loading`: an `"as_needed"` instrument starts with every zone pending,
//! plays no note on a zone still pending, and takes each zone's recording
//! as its handle loads it, freeing nothing on the audio thread.

use std::sync::Arc;

use super::{build_instrument, freq, run, write_level_wav, Surface, TOL};
use crate::alloc_counter::allocator_events;
use crate::audio_thread::AudioThreadScope;
use crate::modules::sample_instrument::config::parse_config;
use crate::modules::sample_instrument::controls;
use crate::modules::sample_instrument::loading::{InstrumentLoads, Loading};
use crate::modules::sample_instrument::{SampleInstrument, SampleInstrumentFactory};
use crate::{ControlValue, Module, ModuleFactory};

/// Two zones, a low one at 0.25 and a high one at 0.5, each its own file.
fn two_zones() -> (serde_json::Value, Vec<std::path::PathBuf>) {
    let low = write_level_wav(0.25, 44_100);
    let high = write_level_wav(0.5, 44_100);
    let config = serde_json::json!({ "loading": "as_needed", "zones": [
        { "root_note": 48, "key_range": [0, 59], "asset": low.to_str().unwrap() },
        { "root_note": 72, "key_range": [60, 127], "asset": high.to_str().unwrap() }
    ] });
    (config, vec![low, high])
}

/// The instrument `config` builds, its zones pending, with the handle that
/// loads them and its surface.
fn pending(config: &serde_json::Value) -> (SampleInstrument, Arc<InstrumentLoads>, Surface) {
    let parsed = parse_config(config).unwrap();
    assert_eq!(parsed.loading, Loading::AsNeeded);
    let built =
        controls::build(44_100, parsed.release, &parsed.specs, parsed.loading, true).unwrap();
    let mut instrument = SampleInstrument::new(
        built.table,
        built.cells,
        &parsed.specs,
        built.audio,
        parsed.voices,
        44_100,
    );
    let loads = instrument.loading_as_needed(&parsed.specs, 44_100);
    (instrument, loads, Arc::new(built.surface))
}

/// Strikes `note` as a gate rising does, after the block takes what has
/// loaded.
fn strike(instrument: &mut SampleInstrument, note: u8) -> f32 {
    instrument.take_fills();
    instrument.note_on(freq(note), 1.0);
    instrument.process(1);
    instrument.get_output("audio_left").unwrap()
}

#[test]
fn a_note_on_a_pending_zone_plays_nothing_and_counts_as_missed() {
    let (config, files) = two_zones();
    let (mut instrument, loads, _) = pending(&config);
    assert_eq!(loads.recordings(), (2, 0));
    assert_eq!(loads.zone_count(), 2);
    assert!(strike(&mut instrument, 50).abs() < TOL);
    assert_eq!(loads.missed(), 1);
    assert_eq!(loads.reached(), [true, false]);
    assert!(!instrument.voices.iter().any(|voice| voice.audible()));

    // The low zone alone loads; its notes sound, the high one's still miss.
    loads.fill(&[true, false]).unwrap();
    assert_eq!(loads.recordings(), (2, 1));
    assert!((strike(&mut instrument, 48) - 0.25).abs() < TOL);
    assert!(strike(&mut instrument, 80).abs() < 0.25 + TOL);
    assert_eq!(loads.missed(), 2);
    assert!(!loads.holds_all());
    loads.fill_all().unwrap();
    assert!(loads.holds_all());
    assert!(loads.alive());
    drop(instrument);
    assert!(!loads.alive(), "the instrument it loads for is gone");
    files
        .iter()
        .for_each(|file| drop(std::fs::remove_file(file)));
}

#[test]
fn taking_a_zone_s_recording_allocates_and_frees_nothing_on_the_audio_thread() {
    let (config, files) = two_zones();
    let (mut instrument, loads, _) = pending(&config);
    loads.fill_all().unwrap();
    let ((), allocs, frees) = allocator_events(|| {
        // Dropping the pending audio here panics in a debug build.
        let _audio = AudioThreadScope::enter();
        instrument.process(1);
    });
    assert_eq!((allocs, frees), (0, 0));
    assert!(instrument.pending.iter().all(|pending| !pending));
    // What it replaced went back to the handle, freed as it next loads.
    loads.fill_all().unwrap();
    assert!((strike(&mut instrument, 72) - 0.5).abs() < TOL);
    files
        .iter()
        .for_each(|file| drop(std::fs::remove_file(file)));
}

#[test]
fn a_note_written_takes_what_has_loaded_first() {
    let (config, files) = two_zones();
    let (mut instrument, loads, _) = pending(&config);
    loads.fill_all().unwrap();
    // Written before any block: the fills are taken as the note applies.
    instrument.set_control("note_on", 72.0).unwrap();
    instrument.process(1);
    assert!((instrument.get_output("audio_left").unwrap() - 0.5).abs() < TOL);
    assert_eq!(loads.missed(), 0);
    files
        .iter()
        .for_each(|file| drop(std::fs::remove_file(file)));
}

#[test]
fn an_instrument_built_alone_sounds_as_one_loading_all() {
    let (config, files) = two_zones();
    let mut all_config = config.clone();
    all_config["loading"] = "all".into();
    let (mut lazy, lazy_surface) = build_instrument(config);
    let (mut all, _) = build_instrument(all_config);
    assert_eq!(
        lazy_surface.get_control("loading").unwrap(),
        ControlValue::String("as_needed".into())
    );
    for note in [50.0, 75.0] {
        lazy.set_control("note_on", note).unwrap();
        all.set_control("note_on", note).unwrap();
        for _ in 0..64 {
            run(&mut lazy, 1);
            run(&mut all, 1);
            let heard = lazy.get_output("audio_left").unwrap();
            assert_eq!(heard, all.get_output("audio_left").unwrap());
        }
    }
    files
        .iter()
        .for_each(|file| drop(std::fs::remove_file(file)));
}

#[test]
fn loading_is_all_or_as_needed() {
    for (value, loading) in [
        (serde_json::Value::Null, Loading::All),
        ("all".into(), Loading::All),
        ("as_needed".into(), Loading::AsNeeded),
    ] {
        assert_eq!(Loading::parse(Some(&value)).unwrap(), loading);
    }
    assert_eq!(Loading::parse(None).unwrap(), Loading::All);
    for bad in [serde_json::json!("sometimes"), serde_json::json!(1)] {
        let config = serde_json::json!({ "loading": bad, "zones": [] });
        let error = SampleInstrumentFactory
            .build(44_100, &config)
            .err()
            .unwrap();
        assert!(error.to_string().contains("'loading'"), "{error}");
    }
}

#[test]
fn an_instance_refuses_a_loading_its_instrument_refuses() {
    let piece = |loading: &str| {
        serde_json::json!({
            "version": "1.0.0",
            "developments": [{ "name": "keys", "definition": {
                "version": "1.0.0",
                "modules": [{ "id": "inst", "type": "sample_instrument", "config": { "zones": [] } }],
                "connections": [],
                "outputs": [{ "name": "audio", "from": "inst", "from_port": "audio_left" }],
                "controls": [{ "name": "loading", "module": "inst", "control": "loading" }]
            } }],
            "modules": [{ "id": "piano", "type": "keys", "config": { "loading": loading } }],
            "connections": []
        })
        .to_string()
    };
    let mut engine = crate::RenderEngine::new(44_100);
    engine.load_json(&piece("as_needed")).unwrap();
    let error = engine.load_json(&piece("sometimes")).err().unwrap();
    assert!(error.to_string().contains("'loading'"), "{error}");
}

#[test]
fn an_instrument_built_to_inspect_loads_nothing_but_refuses_a_missing_recording() {
    let (config, files) = two_zones();
    let mut all_config = config.clone();
    all_config["loading"] = "all".into();
    for config in [&config, &all_config] {
        let built = SampleInstrumentFactory
            .build_for_inspection(44_100, config)
            .unwrap();
        let mut instrument = match built.module {
            crate::factory::GraphModule::Module(module) => module,
            crate::factory::GraphModule::Sink(_) => unreachable!(),
        };
        instrument.set_control("note_on", 72.0).unwrap();
        instrument.process(1);
        assert_eq!(instrument.get_output("audio_left").unwrap(), 0.0);
    }
    std::fs::remove_file(&files[1]).unwrap();
    for config in [&config, &all_config] {
        let error = SampleInstrumentFactory
            .build_for_inspection(44_100, config)
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("Failed to open sample"),
            "{error}"
        );
    }
    let _ = std::fs::remove_file(&files[0]);
}

#[test]
fn a_recording_written_to_a_pending_zone_is_kept_over_the_one_it_was_built_with() {
    let (config, files) = two_zones();
    let (mut instrument, loads, surface) = pending(&config);
    let louder = write_level_wav(0.75, 44_100);
    let (payload, _) = (surface.prepare_payload("asset.1", &louder.to_str().unwrap().into()))
        .unwrap()
        .unwrap();
    // The write loads every zone first, then lands before the next block.
    loads.fill_all().unwrap();
    let index = controls::index_of(controls::InstrumentControl::Asset(1), 2);
    drop(instrument.apply_payload(index, payload).ok().unwrap());
    assert!((strike(&mut instrument, 72) - 0.75).abs() < TOL);
    files
        .iter()
        .chain([&louder])
        .for_each(|file| drop(std::fs::remove_file(file)));
}
