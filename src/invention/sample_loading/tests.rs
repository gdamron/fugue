use serde_json::{json, Value};

use crate::invention::Invention;
use crate::{RenderEngine, SampleLoading};

pub(super) fn write_wav(path: &std::path::Path, value: f32) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for _ in 0..4_800 {
        writer.write_sample(value).unwrap();
    }
    writer.finalize().unwrap();
}

/// An `"as_needed"` sampler config over two zones, each its own file.
pub(super) fn two_zones(dir: &std::path::Path) -> Value {
    let zones: Vec<Value> = [48, 72]
        .iter()
        .enumerate()
        .map(|(n, root)| {
            let path = dir.join(format!("zone-{n}.wav"));
            write_wav(&path, 0.25);
            json!({ "root_note": root, "asset": path.to_str().unwrap() })
        })
        .collect();
    json!({ "loading": "as_needed", "zones": zones })
}

#[test]
fn a_sampler_built_in_a_frame_is_collected_and_loads_only_what_it_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    let config = two_zones(dir.path());
    let registry = crate::ModuleRegistry::default();

    // Collected by the frame around it, and by the one around that.
    let (built, outer) = super::collect(|| {
        let (built, inner) = super::collect(|| {
            crate::invention::seeding::within_module("keys", || {
                registry
                    .build("sample_instrument", 48_000, &config)
                    .unwrap()
            })
        });
        assert_eq!(inner.len(), 1);
        built
    });
    assert_eq!(outer.len(), 1);
    assert_eq!(outer[0].path, "keys");
    let loads = outer[0].loads.clone();
    assert_eq!(loads.recordings(), (2, 0), "nothing loads in a frame");
    loads.fill(&[true, false]).unwrap();
    assert_eq!(loads.recordings(), (2, 1));
    drop(built);
    assert!(!loads.alive(), "the instrument it loads for is gone");

    // Dropped as it was built: not collected.
    let ((), probe) = super::collect(|| {
        drop(
            registry
                .build("sample_instrument", 48_000, &config)
                .unwrap(),
        );
    });
    assert!(probe.is_empty());

    // A missing recording refuses it, built anywhere.
    assert!(!super::collecting());
    let config = json!({ "loading": "as_needed", "zones": [
        { "root_note": 60, "asset": dir.path().join("absent.wav").to_str().unwrap() }
    ] });
    let error = registry
        .build("sample_instrument", 48_000, &config)
        .err()
        .unwrap();
    assert!(error.to_string().contains("absent.wav"), "{error}");
}

/// A piece of two instances of a development holding a sampler over
/// `zones`, and a sampler of its own, each set to `loading`.
pub(super) fn piece(zones: &Value, loading: &str) -> String {
    let mut inst = zones.clone();
    inst["loading"] = loading.into();
    json!({
        "version": "1.0.0",
        "developments": [{ "name": "keys", "definition": {
            "version": "1.0.0",
            "modules": [{ "id": "strings", "type": "sample_instrument", "config": inst.clone() }],
            "connections": [],
            "inputs": [
                { "name": "gate", "to": "strings", "to_port": "gate" },
                { "name": "frequency", "to": "strings", "to_port": "frequency" }
            ],
            "outputs": [{ "name": "audio", "from": "strings", "from_port": "audio_left" }]
        } }],
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 240 } },
            { "id": "seq", "type": "step_sequencer", "config": { "root_note": 48,
                "pattern": [{ "note": 0 }, { "note": 24 }, { "note": 5 }, { "note": 30 }] } },
            { "id": "left", "type": "keys", "config": {} },
            { "id": "right", "type": "keys", "config": {} },
            { "id": "solo", "type": "sample_instrument", "config": inst },
            { "id": "out", "type": "dac", "config": {} }
        ],
        "connections": [
            { "from": "clock", "from_port": "beat_x2", "to": "seq", "to_port": "clock" },
            { "from": "seq", "from_port": "gate", "to": "left", "to_port": "gate" },
            { "from": "seq", "from_port": "frequency", "to": "left", "to_port": "frequency" },
            { "from": "seq", "from_port": "gate", "to": "solo", "to_port": "gate" },
            { "from": "seq", "from_port": "frequency", "to": "solo", "to_port": "frequency" },
            { "from": "left", "from_port": "audio", "to": "out", "to_port": "audio_left" },
            { "from": "solo", "from_port": "audio_left", "to": "out", "to_port": "audio_right" }
        ]
    })
    .to_string()
}

pub(super) fn rendered(engine: &mut RenderEngine, frames: usize) -> Vec<f32> {
    let mut output = vec![0.0; frames * 2];
    engine.render_interleaved(&mut output).unwrap();
    output
}

#[test]
fn a_piece_s_as_needed_instruments_load_everything_and_sound_as_all() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let mut lazy = RenderEngine::new(48_000);
    lazy.load_json(&piece(&zones, "as_needed")).unwrap();
    let mut all = RenderEngine::new(48_000);
    all.load_json(&piece(&zones, "all")).unwrap();
    let held = SampleLoading {
        instruments: 3,
        recordings_named: 6,
        recordings_held: 6,
        missed_notes: 0,
    };
    assert_eq!(lazy.sample_loading(), held);
    assert_eq!(all.sample_loading(), SampleLoading::default());
    let heard = rendered(&mut lazy, 48_000);
    assert!(heard.iter().any(|sample| sample.abs() > 0.01), "it plays");
    assert_eq!(heard, rendered(&mut all, 48_000));
    assert_eq!(lazy.sample_loading().missed_notes, 0);
}

#[test]
fn edits_and_reloads_keep_the_report_with_the_piece() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let mut engine = RenderEngine::new(48_000);
    engine.load_json(&piece(&zones, "as_needed")).unwrap();

    // An instrument an edit builds loads all its zones as it is built.
    (engine.add_module("extra", "sample_instrument", &zones)).unwrap();
    assert_eq!(engine.sample_loading().instruments, 4);
    assert_eq!(engine.sample_loading().recordings_held, 8);
    engine.remove_module("solo").unwrap();
    assert_eq!(engine.sample_loading().instruments, 3);

    // A reload keeps what it carries over and counts what it builds.
    let mut document: Value = serde_json::from_str(&piece(&zones, "as_needed")).unwrap();
    (document["modules"].as_array_mut().unwrap()).retain(|module| module["id"] != "right");
    let document = Invention::from_json(&document.to_string()).unwrap();
    engine.reload(document).unwrap();
    let report = engine.sample_loading();
    assert_eq!((report.instruments, report.recordings_held), (2, 4));
    assert_eq!(report.recordings_named, report.recordings_held);
}

#[test]
fn a_missing_recording_refuses_the_piece_either_way() {
    let dir = tempfile::tempdir().unwrap();
    let mut zones = two_zones(dir.path());
    let absent = dir.path().join("absent.wav");
    zones["zones"][1]["asset"] = absent.to_str().unwrap().into();
    for loading in ["all", "as_needed"] {
        let error = (RenderEngine::new(48_000).load_json(&piece(&zones, loading)))
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("absent.wav"),
            "{loading}: {error}"
        );
    }
}

/// The loads of an `"as_needed"` instrument over `zones` built as module
/// `id` of a document's build, nothing loaded yet, with the instrument.
fn built_pending(
    id: &str,
    zones: &Value,
) -> (
    Vec<(String, std::sync::Arc<super::ModuleLoads>)>,
    crate::factory::ModuleBuildResult,
) {
    let registry = crate::ModuleRegistry::default();
    let mut loads = indexmap::IndexMap::new();
    let built = super::collect(|| {
        super::module_build(id.split('/').next().unwrap(), &mut loads, || {
            // An id with a slash is an instance holding the instrument.
            let mut ids = id.split('/');
            let outer = ids.next().unwrap();
            crate::invention::seeding::within_module(outer, || match ids.next() {
                Some(inner) => crate::invention::seeding::within_module(inner, || {
                    registry.build("sample_instrument", 48_000, zones).unwrap()
                }),
                None => registry.build("sample_instrument", 48_000, zones).unwrap(),
            })
        })
    })
    .0;
    (super::SampleLoads::of(loads).all(), built)
}

#[test]
fn a_write_that_can_change_a_note_loads_its_instrument_s_every_zone_first() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let writes = [
        ("keys", "release", false),
        ("keys", "level.1", false),
        ("keys", "note_off", false),
        ("other", "note_on", false),
        ("keys", "note_on", true),
        ("keys", "loading", true),
        ("keys", "asset.0", true),
    ];
    for (module_id, key, loads) in writes {
        let (modules, _instrument) = built_pending("keys", &zones);
        super::fill_reached(modules.clone(), |id, module| {
            super::written_reaches(id, module, module_id, key)
        })
        .check(|_| false)
        .unwrap();
        assert_eq!(modules[0].1.holds_all(), loads, "{module_id}.{key}");
    }

    // A change loads them all, and leaves one holding all as it is.
    let (modules, _instrument) = built_pending("keys", &zones);
    super::fill_reached(modules.clone(), |_, _| true)
        .check(|_| false)
        .unwrap();
    assert!(modules[0].1.holds_all());
    std::fs::remove_file(dir.path().join("zone-1.wav")).unwrap();
    super::fill_reached(modules, |_, _| true)
        .check(|_| false)
        .unwrap();
}

#[test]
fn a_write_whose_recording_is_gone_is_refused_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    let (modules, _instrument) = built_pending("keys", &zones);
    std::fs::remove_file(dir.path().join("zone-1.wav")).unwrap();
    let unloaded = super::fill_reached(modules.clone(), |_, _| true);
    let error = unloaded.check(|_| false).err().unwrap();
    assert!(
        error.contains("zone-1.wav") && error.contains("'keys'"),
        "{error}"
    );
    // A change that removes or replaces it, or rewrites its recordings,
    // goes through.
    let unloaded = super::fill_reached(modules, |_, _| true);
    assert!(unloaded.check(|id| id == "keys").is_ok());
}

#[test]
fn a_development_s_own_keys_may_alias_anything_and_load_every_zone() {
    let dir = tempfile::tempdir().unwrap();
    let zones = two_zones(dir.path());
    for key in ["level", "release", "level.0"] {
        let (modules, _instrument) = built_pending("piano/strings", &zones);
        super::fill_reached(modules.clone(), |id, module| {
            super::written_reaches(id, module, "piano", key)
        })
        .check(|_| false)
        .unwrap();
        assert!(modules[0].1.holds_all(), "{key}");
    }
}
