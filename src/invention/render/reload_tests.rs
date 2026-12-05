//! A reload on an offline render: it plays as the live engine's reload of
//! the same document plays, sample for sample; modules it leaves keep their
//! state; and a render told what another render's reload did makes the
//! same change, or refuses with nothing changed when the two have drifted.

use std::sync::Arc;

use crate::invention::manual_backend::{start_manual, SAMPLE_RATE};
use crate::invention::runtime::GraphCommandError;
use crate::rpc::{EditWhen, RequestState, StructuralEdit};
use crate::{
    ControlValue, ControlWriteIntent, Invention, InventionBuilder, ReloadChange, ReloadError,
    Reloaded, RenderEngine,
};

/// The device's callback size, which is also the graph's block size.
const BLOCK: usize = 64;

/// Two voices, one a side, so what one plays is heard apart from the other.
const DOC: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "left", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
        { "id": "right", "type": "oscillator", "config": { "waveform": "triangle", "frequency": 220.0 } },
        { "id": "dac", "type": "dac" }
    ],
    "connections": [
        { "from": "left", "from_port": "audio", "to": "dac", "to_port": "audio_left" },
        { "from": "right", "from_port": "audio", "to": "dac", "to_port": "audio_right" }
    ]
}"#;

/// [`DOC`] with one starting value changed: the right voice's frequency.
fn retuned() -> Invention {
    doc(&DOC.replace("\"frequency\": 220.0", "\"frequency\": 330.0"))
}

/// [`DOC`] with a third voice added and the right one of another type,
/// which builds it anew.
fn rebuilt() -> Invention {
    let mut document: serde_json::Value = serde_json::from_str(DOC).unwrap();
    document["modules"][1]["type"] = "macro_oscillator".into();
    document["modules"][1]["config"] = serde_json::json!({});
    let voice = serde_json::json!({ "id": "third", "type": "oscillator", "config": { "frequency": 660.0 } });
    document["modules"].as_array_mut().unwrap().insert(2, voice);
    let wire = serde_json::json!({ "from": "third", "from_port": "audio", "to": "dac", "to_port": "audio" });
    document["connections"].as_array_mut().unwrap().push(wire);
    serde_json::from_value(document).unwrap()
}

fn doc(json: &str) -> Invention {
    Invention::from_json(json).unwrap()
}

fn loaded() -> RenderEngine {
    let mut engine = RenderEngine::new(SAMPLE_RATE);
    engine.load_json(DOC).unwrap();
    engine
}

/// `blocks` device-sized renders of `engine`, interleaved.
fn render(engine: &mut RenderEngine, blocks: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(blocks * BLOCK * 2);
    let mut buffer = [0.0f32; BLOCK * 2];
    for _ in 0..blocks {
        engine.render_interleaved(&mut buffer).unwrap();
        out.extend_from_slice(&buffer);
    }
    out
}

/// One side of interleaved `frames`.
fn side(frames: &[f32], right: bool) -> Vec<f32> {
    frames
        .iter()
        .skip(usize::from(right))
        .step_by(2)
        .copied()
        .collect()
}

fn same(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits())
}

/// The largest step from one sample to the next in `samples`.
fn largest_step(samples: &[f32]) -> f32 {
    (samples.windows(2))
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}

#[test]
fn a_reload_plays_as_the_live_engines_reload_plays() {
    // The live engine on a hand-driven backend, as an audio device drives
    // it; the same reloads between the same blocks.
    let (runtime, _) = InventionBuilder::new(SAMPLE_RATE).build(doc(DOC)).unwrap();
    let (mut running, pump) = start_manual(runtime);
    let mut live = Vec::new();
    let mut play = |blocks| {
        let (left, right) = pump.render_stereo(blocks);
        live.extend(left.into_iter().zip(right).flat_map(|(l, r)| [l, r]));
    };
    play(100);
    let live_retuned = running.reload(retuned()).unwrap();
    play(100);
    let live_rebuilt = running.reload(rebuilt()).unwrap();
    play(100);
    running.stop();

    let mut engine = loaded();
    let mut offline = render(&mut engine, 100);
    assert_eq!(engine.reload(retuned()).unwrap().report, live_retuned);
    offline.extend(render(&mut engine, 100));
    assert_eq!(engine.reload(rebuilt()).unwrap().report, live_rebuilt);
    offline.extend(render(&mut engine, 100));

    assert_eq!(live_retuned.controls_updated, ["right.frequency"]);
    assert_eq!(
        (live_rebuilt.added.len(), live_rebuilt.swapped.len()),
        (1, 1)
    );
    assert!(
        same(&offline, &live),
        "the reloads play as the live engine's"
    );
    // And both play what the reloads made: each side sounds throughout, and
    // the rebuilt piece is not the piece first loaded.
    let mut unchanged = loaded();
    let first = render(&mut unchanged, 300);
    for right in [false, true] {
        let heard = side(&offline[offline.len() - 200 * BLOCK..], right);
        assert!(heard.iter().any(|sample| sample.abs() > 0.1));
    }
    assert!(!same(
        &offline[200 * BLOCK * 2..],
        &first[200 * BLOCK * 2..]
    ));
    assert_eq!(engine.document(), Some(settled(rebuilt())));
}

/// `change` as another engine reads it, carried as JSON text.
fn carried(change: &ReloadChange) -> ReloadChange {
    serde_json::from_str(&serde_json::to_string(change).unwrap()).unwrap()
}

/// `document` as an engine retains it once loaded.
fn settled(mut document: Invention) -> Invention {
    document.settle_presentation();
    document
}

#[test]
fn a_starting_value_reload_leaves_every_other_module_as_it_was() {
    let mut kept = loaded();
    let mut reloaded = loaded();
    let before = render(&mut kept, 200);
    assert!(same(&render(&mut reloaded, 200), &before));

    let report = reloaded.reload(retuned()).unwrap().report;
    assert_eq!(report.unchanged, 3, "{report:?}");
    assert!(
        report.swapped.is_empty() && report.added.is_empty(),
        "{report:?}"
    );
    let (straight, through) = (render(&mut kept, 200), render(&mut reloaded, 200));
    // The left voice never restarted: sample for sample as if no reload.
    assert!(same(&side(&through, false), &side(&straight, false)));
    // The right voice changed pitch where it was: no larger step across
    // the reload than its new pitch makes anywhere after it.
    let right = side(&through, true);
    let edge = (side(&before, true).last().unwrap() - right[0]).abs();
    let after = largest_step(&right);
    assert!(
        edge <= after * 1.01,
        "a step of {edge} at the reload, at most {after} after"
    );
    assert_ne!(right, side(&straight, true), "the new pitch is heard");
}

#[test]
fn a_render_told_the_change_makes_it_as_the_render_that_checked_it() {
    for document in [retuned(), rebuilt()] {
        let (mut checked, mut playing) = (loaded(), loaded());
        assert!(same(&render(&mut checked, 50), &render(&mut playing, 50)));
        let Reloaded { report, change } = checked.reload(document).unwrap();
        assert_eq!(playing.apply_reload(carried(&change)).unwrap(), report);
        assert!(same(&render(&mut checked, 100), &render(&mut playing, 100)));
        assert_eq!(playing.document(), checked.document());
    }
}

#[test]
fn a_drifted_render_refuses_the_change_and_plays_on() {
    let (mut checked, mut drifted, mut twin) = (loaded(), loaded(), loaded());
    // A module only one of the two holds.
    let extra = r#"[{"op":"add_module","id":"extra","module_type":"oscillator"}]"#;
    for engine in [&drifted, &twin] {
        engine
            .apply_edits(&serde_json::from_str::<Vec<_>>(extra).unwrap())
            .unwrap();
    }
    assert!(same(&render(&mut drifted, 50), &render(&mut twin, 50)));
    let change = checked.reload(rebuilt()).unwrap().change;
    let refused = drifted.apply_reload(change).unwrap_err();
    assert!(
        matches!(
            refused,
            ReloadError::Apply(GraphCommandError::TopologyMoved)
        ),
        "{refused}"
    );
    assert!(same(&render(&mut drifted, 100), &render(&mut twin, 100)));
    assert_eq!(drifted.document(), twin.document());
}

#[test]
fn a_document_that_does_not_build_changes_nothing() {
    let (mut engine, mut twin) = (loaded(), loaded());
    render(&mut engine, 20);
    render(&mut twin, 20);
    let mut document: serde_json::Value = serde_json::from_str(DOC).unwrap();
    let wire = serde_json::json!({ "from": "nowhere", "from_port": "audio", "to": "dac", "to_port": "audio" });
    document["connections"].as_array_mut().unwrap().push(wire);
    let refused = engine
        .reload(serde_json::from_value(document).unwrap())
        .unwrap_err();
    assert!(matches!(refused, ReloadError::Invalid(_)), "{refused}");
    assert!(same(&render(&mut engine, 50), &render(&mut twin, 50)));
    assert_eq!(engine.document(), twin.document());
}

#[test]
fn a_render_told_the_change_restores_what_the_document_leaves_out() {
    // The right voice's frequency is left to its default, and written
    // since: reloading the document restores the default by a write, built
    // alone on the render that did not build the document whole.
    let implicit = DOC.replace(", \"frequency\": 220.0", "");
    let load = || {
        let mut engine = RenderEngine::new(SAMPLE_RATE);
        engine.load_json(&implicit).unwrap();
        let write = ControlValue::Number(300.0);
        (engine.snapshot())
            .set_control_with_intent("right", "frequency", write, ControlWriteIntent::Author)
            .unwrap();
        engine
    };
    let (mut checked, mut playing) = (load(), load());
    render(&mut checked, 10);
    render(&mut playing, 10);
    let Reloaded { report, change } = checked.reload(doc(&implicit)).unwrap();
    assert_eq!(report.controls_updated, ["right.frequency"]);
    assert_eq!(playing.apply_reload(carried(&change)).unwrap(), report);
    for engine in [&checked, &playing] {
        let value = engine.get_control("right", "frequency").unwrap();
        assert_ne!(value, ControlValue::Number(300.0));
    }
    assert!(same(&render(&mut checked, 50), &render(&mut playing, 50)));
}

#[test]
fn a_reload_cancels_a_timed_edit_waiting_as_the_live_engine_does() {
    // A reload that changes no structure, only a starting value, commits
    // all the same: the swap waiting never lands, on either engine.
    let swap = r#"[{"op":"swap_module","id":"left","module_type":"oscillator",
        "config":{"waveform":"square","frequency":440.0}}]"#;
    let swap: Vec<StructuralEdit> = serde_json::from_str(swap).unwrap();
    let when = EditWhen::AfterSamples { samples: 4096 };
    let (runtime, _) = InventionBuilder::new(SAMPLE_RATE).build(doc(DOC)).unwrap();
    let (mut running, pump) = start_manual(runtime);
    let mut live = Vec::new();
    let mut play = |blocks| {
        let (left, right) = pump.render_stereo(blocks);
        live.extend(left.into_iter().zip(right).flat_map(|(l, r)| [l, r]));
    };
    play(10);
    let live_queued = running.apply_edits_at(&swap, &when, None).unwrap();
    running.reload(retuned()).unwrap();
    play(200);
    let live_status = running.request_status(&live_queued.id).unwrap();
    running.stop();

    let mut engine = loaded();
    let mut offline = render(&mut engine, 10);
    let queued = engine.apply_edits_at(&swap, &when, None).unwrap();
    engine.reload(retuned()).unwrap();
    offline.extend(render(&mut engine, 200));
    let status = engine.request_status(&queued.id).unwrap();

    assert_eq!(live_status.state, RequestState::Cancelled);
    assert_eq!(status.state, RequestState::Cancelled);
    assert!(same(&offline, &live), "the swap never plays on either");
    assert_eq!(engine.document(), Some(settled(retuned())));
}

/// A voice made by a development, on the right, beside a plain one.
fn developed(voice_frequency: f64, left_frequency: f64) -> Invention {
    doc(&format!(
        r#"{{
        "version": "1.0.0",
        "developments": [{{ "name": "tone", "definition": {{
            "version": "1.0.0",
            "modules": [{{ "id": "osc", "type": "oscillator", "config": {{ "frequency": {voice_frequency:.1} }} }}],
            "connections": [],
            "outputs": [{{ "name": "audio", "from": "osc", "from_port": "audio" }}]
        }} }}],
        "modules": [
            {{ "id": "voice", "type": "tone" }},
            {{ "id": "left", "type": "oscillator", "config": {{ "frequency": {left_frequency:.1} }} }},
            {{ "id": "dac", "type": "dac" }}
        ],
        "connections": [
            {{ "from": "left", "from_port": "audio", "to": "dac", "to_port": "audio_left" }},
            {{ "from": "voice", "from_port": "audio", "to": "dac", "to_port": "audio_right" }}
        ]
    }}"#
    ))
}

#[test]
fn a_render_told_the_change_keeps_or_loads_the_developments_as_the_document_says() {
    let load = || {
        let mut engine = RenderEngine::new(SAMPLE_RATE);
        engine.load_invention(developed(330.0, 440.0)).unwrap();
        engine
    };
    let (mut checked, mut playing) = (load(), load());
    assert!(same(&render(&mut checked, 20), &render(&mut playing, 20)));
    // The same developments: the registry the render holds is kept.
    let held = playing.registry.clone();
    let retuned = developed(330.0, 550.0);
    let Reloaded { report, change } = checked.reload(retuned).unwrap();
    assert_eq!(playing.apply_reload(carried(&change)).unwrap(), report);
    assert!(Arc::ptr_eq(&held, &playing.registry));
    assert!(same(&render(&mut checked, 50), &render(&mut playing, 50)));
    // Another definition: loaded and registered, its instance rebuilt.
    let redefined = developed(495.0, 550.0);
    let Reloaded { report, change } = checked.reload(redefined).unwrap();
    assert_eq!(report.swapped, ["voice"]);
    assert_eq!(playing.apply_reload(carried(&change)).unwrap(), report);
    assert!(!Arc::ptr_eq(&held, &playing.registry));
    assert!(same(&render(&mut checked, 50), &render(&mut playing, 50)));
    assert_eq!(playing.document(), checked.document());
}

#[test]
fn a_change_carries_only_what_changed_and_patches_the_document_in_place() {
    let (mut checked, mut playing) = (loaded(), loaded());
    render(&mut checked, 10);
    render(&mut playing, 10);
    // Nothing changed: the change names no module and no document field.
    let unchanged = checked.reload(doc(DOC)).unwrap().change;
    let text = serde_json::to_value(&unchanged).unwrap();
    assert_eq!(text["document"], serde_json::json!({}), "{text}");
    assert_eq!(text["added"], serde_json::json!([]), "{text}");
    playing.apply_reload(carried(&unchanged)).unwrap();
    // A title, a module removed, another added before the rest, and the
    // wires that follow: the patched document is the reloaded one.
    let mut document: serde_json::Value = serde_json::from_str(DOC).unwrap();
    document["title"] = "Two voices, one left".into();
    let modules = document["modules"].as_array_mut().unwrap();
    modules.remove(1);
    let tone = r#"{ "id": "low", "type": "oscillator", "config": { "frequency": 110.0 } }"#;
    modules.insert(0, serde_json::from_str(tone).unwrap());
    document["connections"][1]["from"] = "low".into();
    let reloaded = checked
        .reload(serde_json::from_value(document).unwrap())
        .unwrap();
    let text = serde_json::to_value(&reloaded.change).unwrap();
    // The new module's spec is carried once, as the module it builds.
    let document = &text["document"];
    assert_eq!(document["built"], serde_json::json!(["low"]), "{text}");
    assert_eq!(document.get("modules"), None, "{text}");
    assert_eq!(
        playing.apply_reload(carried(&reloaded.change)).unwrap(),
        reloaded.report
    );
    assert_eq!(playing.document(), checked.document());
    assert!(same(&render(&mut checked, 50), &render(&mut playing, 50)));
    // An edit after it sees the reloaded document on both.
    let edit = r#"[{"op":"set_control","module_id":"low","key":"frequency","value":130.0}]"#;
    for engine in [&checked, &playing] {
        let edit: Vec<StructuralEdit> = serde_json::from_str(edit).unwrap();
        engine.apply_edits(&edit).unwrap();
    }
    assert_eq!(playing.document(), checked.document());
    assert!(same(&render(&mut checked, 50), &render(&mut playing, 50)));
}

#[test]
fn a_voice_added_and_wired_carries_its_wire_and_no_order() {
    let (mut checked, mut playing) = (loaded(), loaded());
    let mut document: serde_json::Value = serde_json::from_str(DOC).unwrap();
    let voice = r#"{ "id": "third", "type": "oscillator", "config": { "frequency": 330.0 } }"#;
    document["modules"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::from_str(voice).unwrap());
    let wire = r#"{ "from": "third", "from_port": "audio", "to": "dac", "to_port": "audio_left" }"#;
    (document["connections"].as_array_mut().unwrap()).push(serde_json::from_str(wire).unwrap());
    let mut document: Invention = serde_json::from_value(document).unwrap();
    document.source_path = Some("pieces/two-voices.json".into());
    let Reloaded { report, change } = checked.reload(document).unwrap();
    let text = serde_json::to_value(&change).unwrap();
    let patch = &text["document"];
    let whole = ["order", "connections", "modules"].map(|field| patch.get(field));
    assert_eq!(whole, [None; 3], "{text}");
    assert_eq!(
        patch["wires_added"].as_array().map(Vec::len),
        Some(1),
        "{text}"
    );
    assert_eq!(playing.apply_reload(carried(&change)).unwrap(), report);
    assert_eq!(playing.document(), checked.document());
    assert!(same(&render(&mut checked, 50), &render(&mut playing, 50)));
}

#[test]
fn a_module_rebuilt_from_a_changed_asset_keeps_its_reference_in_the_document() {
    let dir = tempfile::tempdir().unwrap();
    let levels = dir.path().join("levels.json");
    std::fs::write(&levels, "[0.5, 0.5]").unwrap();
    let piece = dir.path().join("piece.json");
    let text = serde_json::json!({
        "version": "1.0.0",
        "assets": { "levels": { "path": "levels.json" } },
        "modules": [
            { "id": "osc", "type": "oscillator" },
            { "id": "mix", "type": "mixer", "config": { "channel_count": 2, "levels": { "$asset": "levels" } } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            { "from": "osc", "from_port": "audio", "to": "mix", "to_port": "audio.0" },
            { "from": "mix", "from_port": "audio_left", "to": "dac", "to_port": "audio" }
        ]
    });
    std::fs::write(&piece, text.to_string()).unwrap();
    let read = || Invention::from_file(piece.to_str().unwrap()).unwrap();
    let load = || {
        let mut engine = RenderEngine::new(SAMPLE_RATE);
        engine.load_invention(read()).unwrap();
        engine
    };
    let (mut checked, mut playing) = (load(), load());
    // A new level: the mixer changes, its authored spec as it was.
    std::fs::write(&levels, "[0.25, 0.5]").unwrap();
    let Reloaded { report, change } = checked.reload(read()).unwrap();
    assert_eq!(report.swapped, ["mix"]);
    assert_eq!(playing.apply_reload(carried(&change)).unwrap(), report);
    assert_eq!(playing.document(), checked.document());
    let mix = &playing.document().unwrap().modules[1];
    assert_eq!(
        mix.config["levels"],
        serde_json::json!({ "$asset": "levels" })
    );
    assert!(same(&render(&mut checked, 20), &render(&mut playing, 20)));
}

/// What a write that fails keeps: the spec the document held for the module
/// it wrote, and every other part of the patched document.
#[test]
fn a_write_that_fails_keeps_the_spec_the_document_held() {
    use crate::invention::reload::change::{before, DocumentPatch};
    let (old, mut new) = (doc(DOC), retuned());
    new.modules[0].config["frequency"] = 550.0.into();
    let patch = DocumentPatch::between(Some(&old), &new, &[]);
    let write = |id: &str| {
        (
            id.to_string(),
            "frequency".to_string(),
            ControlValue::Number(1.0),
        )
    };
    // Only a module both changed and written is held.
    assert!(patch.held(Some(&old), &[write("dac")]).is_empty());
    let held = patch.held(Some(&old), &[write("right")]);
    assert_eq!(held, [old.modules[1].clone()]);
    let mut patched = Some(old.clone());
    patch.apply(&mut patched);
    let kept = before(patched.as_ref().unwrap(), held);
    assert_eq!(kept.modules[0], new.modules[0]);
    assert_eq!(kept.modules[1], old.modules[1]);
}

/// A module the change removes leaves no place behind in a document that
/// alone placed it.
#[test]
fn a_removed_module_takes_its_place_out_of_the_document() {
    use crate::invention::{layout::Position, reload::change::DocumentPatch};
    let (mut placed, mut new) = (doc(DOC), doc(DOC));
    new.modules.remove(1);
    new.connections.remove(1);
    let patch = DocumentPatch::between(Some(&placed), &new, &[]);
    let layout = &mut placed.layout.modules;
    layout.insert("right".into(), Position { x: 1.0, y: 2.0 });
    placed.main_clock = Some("right".into());
    let mut patched = Some(placed);
    patch.apply(&mut patched);
    assert_eq!(patched, Some(new));
}
