//! A timed reload on an offline render, planned on another render holding
//! the same graph, lands where the live engine's lands: sample for sample
//! alike, with the same statuses and document, what changed while it
//! waited carried over. It is refused, cancelled and expires as the live
//! engine's is, and the render lands it without allocating.

use crate::alloc_counter::allocator_events;
use crate::invention::manual_backend::SAMPLE_RATE;
use crate::invention::render::test_support::{
    beat_sample, daemon, daemon_render, engine, next_bar, render, unnumbered, AFTER, BLOCK,
    CLOCKED_SINE, LEAD_IN,
};
use crate::invention::runtime::GraphCommandError;
use crate::rpc::{EditWhen, RequestState, StructuralEdit};
use crate::test_support::sampler::wav;
use crate::{ControlValue, ControlWrite, ControlWriteIntent, Invention, ReloadError, RenderEngine};

/// The piece with `edit` made to its JSON.
fn edited(edit: impl FnOnce(&mut serde_json::Value)) -> Invention {
    let mut document: serde_json::Value = serde_json::from_str(CLOCKED_SINE).unwrap();
    edit(&mut document);
    serde_json::from_value(document).unwrap()
}

/// The sine retuned (a write as it lands) and a voice an octave down added.
fn retuned_and_added() -> Invention {
    edited(|document| {
        document["modules"][1]["config"]["frequency"] = 330.0.into();
        let low = serde_json::json!({ "id": "low", "type": "oscillator", "config": { "frequency": 110.0 } });
        document["modules"].as_array_mut().unwrap().insert(2, low);
        let wire = serde_json::json!({ "from": "low", "from_port": "audio", "to": "dac", "to_port": "audio" });
        document["connections"].as_array_mut().unwrap().push(wire);
    })
}

/// The sine rebuilt as another type of voice.
fn rebuilt() -> Invention {
    edited(|document| {
        document["modules"][1]["type"] = "macro_oscillator".into();
        document["modules"][1]["config"] = serde_json::json!({});
    })
}

/// The sine retuned alone: no structure changes.
fn retuned() -> Invention {
    edited(|document| document["modules"][1]["config"]["frequency"] = 330.0.into())
}

fn author(module_id: &str, key: &str, value: f32) -> ControlWrite {
    ControlWrite {
        intent: ControlWriteIntent::Author,
        ..ControlWrite::new(module_id, key, ControlValue::Number(value))
    }
}

fn moved() -> Vec<StructuralEdit> {
    let edits = r#"[{"op":"move_modules","positions":{"dac":{"x":300,"y":40}}},
        {"op":"name_modules","names":{"dac":"Out"}}]"#;
    serde_json::from_str(edits).unwrap()
}

/// The control error `error` carries, as the daemon words it.
fn refusal(error: ReloadError) -> String {
    match error {
        ReloadError::Apply(GraphCommandError::ControlError(message)) => message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn it_lands_on_the_bar_as_the_live_engines_does() {
    for document in [retuned_and_added(), rebuilt()] {
        let (mut running, pump) = daemon();
        let (mut engine, planner) = (engine(), engine());
        assert_eq!(render(&mut engine, LEAD_IN), daemon_render(&pump, LEAD_IN));

        let daemon_queued = running
            .reload_at(document.clone(), &next_bar(), None)
            .unwrap();
        let change = planner.plan_reload(document.clone()).unwrap();
        let queued = engine.apply_reload_at(change, &next_bar(), None).unwrap();
        assert_eq!(queued.state, RequestState::Queued);
        assert_eq!(
            unnumbered(queued.clone()),
            unnumbered(daemon_queued.clone())
        );
        let before = engine.document();
        assert_eq!(
            before.as_ref(),
            Some(&Invention::from_json(CLOCKED_SINE).unwrap())
        );

        assert_eq!(render(&mut engine, AFTER), daemon_render(&pump, AFTER));
        let adopted = engine.request_status(&queued.id).unwrap();
        assert_eq!(adopted.state, RequestState::Adopted);
        let daemon_adopted = running.request_status(&daemon_queued.id).unwrap();
        assert_eq!(unnumbered(adopted.clone()), unnumbered(daemon_adopted));
        assert_eq!(adopted.landing.sample, Some(beat_sample(4.0)));
        assert_eq!(engine.document(), running.document());
    }
}

#[test]
fn what_changed_while_it_waited_is_carried_over_as_the_live_engine_carries_it() {
    let (mut running, pump) = daemon();
    let (mut engine, planner) = (engine(), engine());
    render(&mut engine, LEAD_IN);
    daemon_render(&pump, LEAD_IN);
    running
        .reload_at(retuned_and_added(), &next_bar(), None)
        .unwrap();
    let change = planner.plan_reload(retuned_and_added()).unwrap();
    let queued = engine.apply_reload_at(change, &next_bar(), None).unwrap();

    // A move and a name (which only a planned batch makes to a render's
    // document), a write to a control of a module it keeps that it does
    // not update, and one to a control it updates, which is kept over it:
    // none cancels it.
    for write in [
        author("osc", "frequency_mod_depth", 5.0),
        author("osc", "frequency", 500.0),
    ] {
        assert!(running
            .write_controls(std::slice::from_ref(&write))
            .error
            .is_none());
        engine.write_controls(&[write]).unwrap();
    }
    running.apply_edits(&moved()).unwrap();
    engine.apply_edits_planned(&moved()).unwrap();
    assert_eq!(
        engine.request_status(&queued.id).unwrap().state,
        RequestState::Queued
    );

    assert_eq!(render(&mut engine, AFTER), daemon_render(&pump, AFTER));
    assert_eq!(
        engine.request_status(&queued.id).unwrap().state,
        RequestState::Adopted
    );
    let document = engine.document().unwrap();
    let osc = &document.modules[1].config;
    assert_eq!(
        (
            osc["frequency"].as_f64(),
            osc["frequency_mod_depth"].as_f64()
        ),
        (Some(500.0), Some(5.0))
    );
    assert_eq!(Some(document.clone()), running.document());
    assert!(
        document.layout.modules.contains_key("dac"),
        "{:?}",
        document.layout
    );
    assert_eq!(document.modules[3].name.as_deref(), Some("Out"));
}

/// A relative asset path written while a reload from another directory waits
/// names the same file from the document that lands.
#[test]
fn a_relative_write_while_it_waited_names_the_same_file_where_it_lands() {
    let dir = tempfile::tempdir().unwrap();
    let playing = dir.path().join("a");
    std::fs::create_dir(&playing).unwrap();
    let held = wav(dir.path(), "held.wav", 480);
    let written = wav(&playing, "new.wav", 480);
    let piece = |directory: &std::path::Path, output: &str| {
        let mut document = edited(|document| {
            document["modules"][2]["id"] = output.into();
            document["modules"][1] = serde_json::json!({ "id": "kit", "type": "sample_kit",
                "config": { "samples": [{ "key": 36, "asset": held }] } });
            document["connections"] = serde_json::json!([]);
        });
        document.source_path = Some(directory.join("piece.json"));
        document
    };
    let beside = dir.path().join("b");
    for (landing, recorded) in [
        (beside.as_path(), written.as_str()),
        (dir.path(), "a/new.wav"),
    ] {
        let load = || {
            let mut engine = RenderEngine::new(SAMPLE_RATE);
            engine.load_invention(piece(&playing, "dac")).unwrap();
            engine
        };
        let (mut engine, planner) = (load(), load());
        let change = planner.plan_reload(piece(landing, "out")).unwrap();
        let queued = engine.apply_reload_at(change, &next_bar(), None).unwrap();
        let write = ControlWrite {
            intent: ControlWriteIntent::Author,
            ..ControlWrite::new("kit", "asset.0", ControlValue::String("new.wav".into()))
        };
        engine.write_controls(&[write]).unwrap();
        render(&mut engine, LEAD_IN + AFTER);
        let status = engine.request_status(&queued.id).unwrap();
        assert_eq!(status.state, RequestState::Adopted);
        let document = engine.document().unwrap();
        assert_eq!(document.source_path, Some(landing.join("piece.json")));
        let asset = &document.modules[1].config["samples"][0]["asset"];
        assert_eq!(asset, recorded);
    }
}

/// A kept write plays on over a timed write made after it, as on the live
/// engine, and the document holds what plays.
#[test]
fn a_kept_write_is_recorded_as_its_copy_plays_on() {
    let (mut running, pump) = daemon();
    let (mut engine, planner) = (engine(), engine());
    render(&mut engine, LEAD_IN);
    daemon_render(&pump, LEAD_IN);
    running
        .reload_at(retuned_and_added(), &next_bar(), None)
        .unwrap();
    let change = planner.plan_reload(retuned_and_added()).unwrap();
    engine.apply_reload_at(change, &next_bar(), None).unwrap();
    let soon = ControlWrite {
        timing: crate::rpc::ControlTiming {
            when: Some(crate::rpc::ControlWhen::AfterSamples { samples: 64 }),
            ttl_ms: None,
        },
        ..author("osc", "frequency", 600.0)
    };
    for write in [author("osc", "frequency", 500.0), soon] {
        assert!(running
            .write_controls(std::slice::from_ref(&write))
            .error
            .is_none());
        engine.write_controls(&[write]).unwrap();
    }
    assert_eq!(render(&mut engine, AFTER), daemon_render(&pump, AFTER));
    assert_eq!(
        engine.get_control("osc", "frequency").unwrap(),
        500.0.into()
    );
    let document = engine.document().unwrap();
    assert_eq!(
        document.modules[1].config["frequency"].as_f64(),
        Some(500.0)
    );
    assert_eq!(Some(document), running.document());
}

#[test]
fn it_is_refused_with_nothing_queued_as_the_live_engine_refuses_it() {
    let (mut running, _pump) = daemon();
    let (engine, planner) = (engine(), engine());
    // Writes alone change no structure.
    let daemon = refusal(running.reload_at(retuned(), &next_bar(), None).unwrap_err());
    let change = planner.plan_reload(retuned()).unwrap();
    assert_eq!(
        refusal(
            engine
                .apply_reload_at(change, &next_bar(), None)
                .unwrap_err()
        ),
        daemon
    );
    // A second waits for the first.
    running.reload_at(rebuilt(), &next_bar(), None).unwrap();
    engine
        .apply_reload_at(planner.plan_reload(rebuilt()).unwrap(), &next_bar(), None)
        .unwrap();
    let daemon = refusal(
        running
            .reload_at(retuned_and_added(), &next_bar(), None)
            .unwrap_err(),
    );
    let change = planner.plan_reload(retuned_and_added()).unwrap();
    let error = refusal(
        engine
            .apply_reload_at(change, &next_bar(), None)
            .unwrap_err(),
    );
    assert_eq!(error, daemon);
    assert!(error.contains("already waits"), "{error}");
}

#[test]
fn a_change_of_a_developments_definition_is_refused_timed() {
    let redefined = || {
        edited(|document| {
            document["developments"] = serde_json::json!([{ "name": "tone", "definition": {
                "version": "1.0.0",
                "modules": [{ "id": "osc", "type": "oscillator" }],
                "connections": [],
                "outputs": [{ "name": "audio", "from": "osc", "from_port": "audio" }]
            } }]);
            let tone = serde_json::json!({ "id": "tone", "type": "tone" });
            document["modules"].as_array_mut().unwrap().push(tone);
        })
    };
    let (engine, mut other) = (engine(), engine());
    let planned = engine.plan_reload(redefined()).unwrap_err();
    // Made untimed on another render, its change is refused timed here.
    let change = other.reload(redefined()).unwrap().change;
    let queued = engine.apply_reload_at(change, &next_bar(), None);
    for error in [planned, queued.unwrap_err()] {
        assert!(matches!(error, ReloadError::Invalid(_)), "{error:?}");
        assert!(error.to_string().contains("development"), "{error}");
    }
    assert!(engine.take_request_changes().is_empty());
}

#[test]
fn a_change_planned_against_another_graph_is_refused_with_nothing_queued() {
    let (mut engine, planner) = (engine(), engine());
    render(&mut engine, LEAD_IN);
    let change = planner.plan_reload(rebuilt()).unwrap();
    engine.reload(retuned_and_added()).unwrap();
    engine.take_request_changes();
    let error = engine
        .apply_reload_at(change, &next_bar(), None)
        .unwrap_err();
    assert!(
        matches!(error, ReloadError::Apply(GraphCommandError::TopologyMoved)),
        "{error:?}"
    );
    assert!(engine.take_request_changes().is_empty());
}

#[test]
fn an_edit_or_a_write_to_a_module_it_rebuilds_cancels_it_and_its_time_can_run_out() {
    let mut engine = engine();
    let planner = self::engine();
    render(&mut engine, LEAD_IN);
    let cancellers: [&dyn Fn(&mut crate::RenderEngine); 3] = [
        &|engine| {
            engine
                .write_controls(&[author("osc", "frequency", 330.0)])
                .map(drop)
                .unwrap()
        },
        &|engine| engine.reload(retuned()).map(drop).unwrap(),
        // A batch of writes alone, as a live batch's commit cancels it.
        &|engine| {
            let writes = r#"[{"op":"set_control","module_id":"clock","key":"bpm","value":480.0}]"#;
            let writes: Vec<StructuralEdit> = serde_json::from_str(writes).unwrap();
            engine.apply_edits(&writes).map(drop).unwrap()
        },
    ];
    for cancel in cancellers {
        let change = planner.plan_reload(rebuilt()).unwrap();
        let queued = engine.apply_reload_at(change, &next_bar(), None).unwrap();
        cancel(&mut engine);
        let cancelled = engine.request_status(&queued.id).unwrap();
        assert_eq!(cancelled.state, RequestState::Cancelled);
        assert!(cancelled.reason.is_some());
        render(&mut engine, AFTER);
        assert_eq!(
            engine.document().unwrap().modules[1].module_type,
            "oscillator"
        );
    }
    let far = EditWhen::AfterBeats {
        beats: 64.0,
        clock: None,
    };
    let change = planner.plan_reload(retuned_and_added()).unwrap();
    let queued = engine.apply_reload_at(change, &far, Some(1)).unwrap();
    render(&mut engine, 2);
    assert_eq!(
        engine.request_status(&queued.id).unwrap().state,
        RequestState::Expired
    );
}

#[test]
fn the_render_lands_it_without_allocating() {
    for document in [retuned_and_added(), rebuilt()] {
        let (mut engine, planner) = (engine(), engine());
        render(&mut engine, 1);
        let change = planner.plan_reload(document).unwrap();
        let queued = engine.apply_reload_at(change, &next_bar(), None).unwrap();
        let mut out = vec![0.0f32; 2 * BLOCK * AFTER];
        let (_, allocs, frees) = allocator_events(|| engine.render_interleaved(&mut out).unwrap());
        assert_eq!((allocs, frees), (0, 0));
        assert_eq!(
            engine.request_status(&queued.id).unwrap().state,
            RequestState::Adopted
        );
    }
}
