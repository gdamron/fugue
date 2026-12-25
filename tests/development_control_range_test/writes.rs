//! Live writes and reloads clamped to the range.

use super::*;

const WRITES: [(&str, f32, f32); 7] = [
    ("rate", 100.0, 10.0),
    ("rate", 0.001, 0.05),
    ("rate", 3.0, 3.0),
    ("level", 2.0, 1.0),
    ("level", 0.5, 0.5),
    // No range: only the aliased control's own range clamps.
    ("gain", 2.0, 2.0),
    ("rate", 1000.0, 10.0),
];

#[test]
fn set_control_outside_the_range_reads_back_clamped() {
    for (mode, mut rig) in Rig::both(&document(ranged(), json!({}))) {
        for (key, written, want) in WRITES {
            rig.set("v", key, written);
            assert_reads(&mut rig, key, want, &format!("{mode} wrote {written}"));
        }
    }
}

#[test]
fn set_controls_outside_the_range_reads_back_clamped() {
    let mut rig = Rig::live();
    // Authoring (the default over the wire) and performed writes alike.
    for performed in [false, true] {
        let write = |key: &str, value: f32| {
            let value = ControlValue::Number(value);
            if performed {
                ControlWrite::performed("v", key, value)
            } else {
                ControlWrite::new("v", key, value)
            }
        };
        let label = format!("performed={performed}");
        let acks = rig
            .running()
            .write_controls(&[write("rate", 100.0), write("level", 2.0)]);
        assert!(acks.error.is_none(), "writes accepted: {:?}", acks.error);
        assert_reads(&mut rig, "rate", 10.0, &label);
        assert_reads(&mut rig, "level", 1.0, &label);
        let acks = rig.running().write_controls(&[write("rate", 0.001)]);
        assert!(acks.error.is_none(), "writes accepted: {:?}", acks.error);
        assert_reads(&mut rig, "rate", 0.05, &label);
    }
}

/// Writes `key` of the instance through the front door, returning whether
/// the reply says it was clamped, and the value it says was written.
fn acknowledged(rig: &Rig, key: &str, value: f32) -> (bool, Option<ControlValue>) {
    let write = [ControlWrite::new("v", key, ControlValue::Number(value))];
    let written = match rig {
        Rig::Offline(engine) => engine.write_controls(&write).expect("the write applies"),
        Rig::Live(running, _) => running.write_controls(&write).controls,
    };
    (written[0].clamped, written[0].requested.clone())
}

/// `kit` taking the notes a voice is played by, through an unheard vca.
fn played(mut kit: Value) -> Value {
    let modules = kit["modules"].as_array_mut().unwrap();
    modules.push(json!({ "id": "amp", "type": "vca" }));
    kit["inputs"] = json!([
        { "name": "frequency", "to": "src", "to_port": "frequency" },
        { "name": "gate", "to": "amp", "to_port": "level" },
        { "name": "velocity", "to": "amp", "to_port": "audio" }
    ]);
    kit
}

#[test]
fn a_write_past_a_declared_range_says_it_was_clamped_and_records_the_edge() {
    let kits = [
        ("one alias", ranged(), json!({})),
        ("a fan-out", pair(None, Some(LEVEL)), json!({})),
        // Each voice declares the range, and the instance reaches them all.
        ("two voices", played(ranged()), json!({ "voice_count": 2 })),
    ];
    for (label, kit, config) in kits {
        for (mode, mut rig) in Rig::both(&document(kit, config)) {
            let label = format!("{label}, {mode}");
            let number = |value| Some(ControlValue::Number(value));
            assert_eq!(
                acknowledged(&rig, "level", 0.5),
                (false, number(0.5)),
                "{label}"
            );
            // Within the inner control's own range, 0 to 2, but past the key's.
            assert_eq!(
                acknowledged(&rig, "level", 1.5),
                (true, number(1.0)),
                "{label}"
            );
            assert_reads(&mut rig, "level", 1.0, &label);
            let document = match &rig {
                Rig::Offline(engine) => engine.document(),
                Rig::Live(running, _) => running.document(),
            };
            let recorded = &document.expect("a document").modules[0].config["level"];
            assert_eq!(recorded.as_f64(), Some(1.0), "{label}");
        }
    }
}

#[test]
fn apply_edits_set_control_outside_the_range_reads_back_clamped() {
    let mut rig = Rig::live();
    for (key, written, want) in [
        ("rate", 100.0, 10.0),
        ("rate", 0.001, 0.05),
        // Within the inner control's own range, 0 to 2.
        ("level", 1.5, 1.0),
        ("level", 0.5, 0.5),
    ] {
        let report = (rig.running())
            .apply_edits(&[StructuralEdit::SetControl {
                module_id: "v".into(),
                key: key.into(),
                value: ControlValue::Number(written),
            }])
            .expect("the edit batch applies");
        let clamped = report.controls_written[0].clamped;
        assert_eq!(clamped, written != want, "apply_edits {written}");
        assert_reads(&mut rig, key, want, &format!("apply_edits {written}"));
    }
}

#[test]
fn a_reload_with_a_changed_config_value_outside_the_range_reads_back_clamped() {
    let start = document(ranged(), json!({ "rate": 3.0, "level": 0.5 }));
    let mut rig = Rig::start(Mode::Live, &start);
    let reloads = [
        (json!({ "rate": 100.0, "level": 0.5 }), "rate", 10.0),
        (json!({ "rate": 0.001, "level": 0.5 }), "rate", 0.05),
        (json!({ "rate": 0.001, "level": 2.0 }), "level", 1.0),
        (json!({ "rate": 7.0, "level": 0.25 }), "rate", 7.0),
    ];
    for (config, key, want) in reloads {
        rig.running()
            .reload(invention(&document(ranged(), config.clone())))
            .unwrap_or_else(|e| panic!("reloads {config}: {e}"));
        assert_reads(&mut rig, key, want, &format!("reload {config}"));
    }
}
