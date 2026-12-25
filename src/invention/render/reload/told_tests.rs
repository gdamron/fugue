//! What a render told another's reload does with what is its own: a write
//! that fails here alone, and an instance whose config here is not the
//! planner's.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::invention::render::test_support::{
    author, edits, first_difference, loaded, pad, render,
};
use crate::test_support::sampler::wav;
use crate::{ControlValue, ControlWrite, Invention, RenderEngine};

/// A sample read from `dir` beside a sine at `frequency`, and a tone made
/// by a development at `tone`.
fn sampled(dir: &Path, asset: &str, frequency: f64, tone: f64) -> Invention {
    let mut document: Invention = serde_json::from_value(json!({
        "version": "1.0.0",
        "developments": [{ "name": "tone", "definition": {
            "version": "1.0.0",
            "modules": [{ "id": "osc", "type": "oscillator", "config": { "frequency": tone } }],
            "connections": [],
            "outputs": [{ "name": "audio", "from": "osc", "from_port": "audio" }]
        } }],
        "modules": [
            { "id": "kick", "type": "sample_player", "config": { "asset": asset } },
            { "id": "osc", "type": "oscillator", "config": { "frequency": frequency } },
            { "id": "tone", "type": "tone" },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    }))
    .unwrap();
    document.source_path = Some(dir.join("piece.json"));
    document
}

fn config(engine: &RenderEngine, id: &str) -> Value {
    let document = engine.document().unwrap();
    let spec = document.modules.into_iter().find(|spec| spec.id == id);
    spec.unwrap().config
}

/// The sample is gone by the time the second render makes the change: the
/// rest of the change is made, and the document keeps the sample that plays.
#[test]
fn a_write_that_fails_here_alone_is_reported_and_the_document_keeps_what_it_held() {
    // Patched in place, and patched ahead as a definition changes; read from
    // the same directory, and from another.
    for (tone, moved) in [(300.0, false), (400.0, false), (300.0, true), (400.0, true)] {
        let dir = tempfile::tempdir().unwrap();
        let old = PathBuf::from(wav(dir.path(), "old.wav", 480));
        let to = match moved {
            true => dir.path().join("moved"),
            false => dir.path().to_path_buf(),
        };
        std::fs::create_dir_all(&to).unwrap();
        let new = wav(&to, "new.wav", 480);
        // Each rate decodes a file for itself, so the first render's decode
        // of the new sample does not serve the second.
        let load = |sample_rate| {
            let mut engine = RenderEngine::new(sample_rate);
            let piece = sampled(dir.path(), "old.wav", 220.0, 300.0);
            engine.load_invention(piece).unwrap();
            engine
        };
        let (mut checked, mut told) = (load(48_000), load(44_100));
        let reloaded = sampled(&to, "new.wav", 330.0, tone);
        let reloaded = checked.reload(reloaded).unwrap();
        assert!(reloaded.report.controls_failed.is_empty());
        std::fs::remove_file(new).unwrap();

        let report = told.apply_reload(reloaded.change).unwrap();
        let failed: Vec<_> = (report.controls_failed.iter())
            .map(|failed| (failed.module_id.as_str(), failed.key.as_str()))
            .collect();
        assert_eq!(failed, [("kick", "asset")], "{report:?}");
        assert_eq!(report.controls_updated, ["osc.frequency"]);
        let kept = config(&told, "kick")["asset"].as_str().unwrap().to_string();
        let kept = to.join(kept).canonicalize();
        assert_eq!(kept.ok(), old.canonicalize().ok(), "moved: {moved}, {tone}");
        assert_eq!(config(&told, "osc")["frequency"], 330.0);
    }
}

/// Where the pad's config is the planner's too, a change of its count alone
/// takes over the voices that sound. Where a value was authored here alone
/// it changes more than the count, and the pad is built afresh, as a swap to
/// the same config builds it.
#[test]
fn an_instance_is_taken_over_only_where_its_config_here_changes_by_its_count_alone() {
    let playing = |warmth: Option<f32>| {
        let mut engine = loaded(&pad(2));
        render(&mut engine, 500);
        let authored = warmth.map(|warmth| author("pad", "warmth", warmth));
        engine.write_controls(authored.as_slice()).unwrap();
        engine
    };
    let grown = Invention::from_json(&pad(4)).unwrap();
    let mut checked = playing(None);
    let reloaded = checked.reload(grown).unwrap();
    assert_eq!(reloaded.report.carried, ["pad"]);
    let taken_over = render(&mut checked, 200);

    let mut told = playing(None);
    let report = told.apply_reload(reloaded.change.clone()).unwrap();
    assert_eq!(report.carried, ["pad"]);
    assert_eq!(first_difference(&render(&mut told, 200), &taken_over), None);

    let mut told = playing(Some(1500.0));
    let report = told.apply_reload(reloaded.change).unwrap();
    assert_eq!(report.swapped, ["pad"]);
    assert!(report.carried.is_empty(), "{report:?}");
    let heard = render(&mut told, 200);
    assert!(first_difference(&heard, &taken_over).is_some());
    let mut swapped = playing(Some(1500.0));
    let swap = r#"[{"op":"swap_module","id":"pad","module_type":"pad",
        "config":{"voice_count":4,"warmth":900.0}}]"#;
    swapped.apply_edits(&edits(swap)).unwrap();
    assert_eq!(first_difference(&render(&mut swapped, 200), &heard), None);
    assert_eq!(told.document(), checked.document());
}

/// A reload that adds voices and narrows a control they share, which the
/// voices playing on hold outside it: every voice comes within it, as a
/// write after the reload brings them.
#[test]
fn it_holds_the_voices_that_play_on_when_it_adds_some() {
    let document = |max: Option<f64>| {
        let mut document: serde_json::Value = serde_json::from_str(&pad(8)).unwrap();
        if let Some(max) = max {
            document["shown_controls"] = serde_json::json!([
                { "module": "pad", "control": "warmth", "range": { "min": 200.0, "max": max } }
            ]);
        }
        serde_json::from_value::<Invention>(document).unwrap()
    };
    let (mut ranged, mut written) = (loaded(&pad(4)), loaded(&pad(4)));
    for engine in [&mut ranged, &mut written] {
        render(engine, 400);
    }
    let reloaded = ranged.reload(document(Some(300.0))).unwrap();
    assert_eq!(reloaded.report.carried, ["pad"]);
    written.reload(document(None)).unwrap();
    let write = [ControlWrite::new(
        "pad",
        "warmth",
        ControlValue::Number(300.0),
    )];
    written.write_controls(&write).unwrap();
    let (heard, wanted) = (render(&mut ranged, 1_500), render(&mut written, 1_500));
    let settled = heard.len() / 2;
    let off = (heard[settled..].iter().zip(&wanted[settled..]))
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(wanted[settled..].iter().any(|s| s.abs() > 0.01), "it plays");
    assert!(off < 1e-4, "{off} from a write");
}
