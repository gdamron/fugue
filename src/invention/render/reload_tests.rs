//! A reload on an offline render: it plays as the live engine's reload of
//! the same document plays, sample for sample; modules it leaves keep their
//! state; and a document it cannot make changes nothing.

use crate::invention::manual_backend::{start_manual, SAMPLE_RATE};
use crate::rpc::{EditWhen, RequestState, StructuralEdit};
use crate::{Invention, InventionBuilder, ReloadError, RenderEngine};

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
    assert_eq!(engine.reload(retuned()).unwrap(), live_retuned);
    offline.extend(render(&mut engine, 100));
    assert_eq!(engine.reload(rebuilt()).unwrap(), live_rebuilt);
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

    let report = reloaded.reload(retuned()).unwrap();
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
