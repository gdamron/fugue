//! The range reported, and the starting values it clamps.

use super::*;

#[test]
fn a_loaded_instance_reports_the_declared_range_and_the_aliased_one_otherwise() {
    for (mode, rig) in Rig::both(&document(ranged(), json!({}))) {
        let controls = rig.controls();
        assert_bounds(&controls, "rate", (0.05, 10.0), mode);
        assert_bounds(&controls, "level", (0.0, 1.0), mode);
        // No range declared: the aliased control's own.
        assert_bounds(&controls, "gain", (0.0, 2.0), mode);
    }
}

#[test]
fn describe_module_reports_the_declared_range_for_an_instance_and_for_a_type_by_config() {
    let mut rig = Rig::live();
    let instance = rig
        .running()
        .describe_module(&DescribeModuleQuery {
            module_id: Some("v".into()),
            ..Default::default()
        })
        .expect("describes the instance");
    let by_config = rig
        .running()
        .describe_module(&DescribeModuleQuery {
            module_type: Some("kit".into()),
            config: Some(json!({ "rate": 3.0 })),
            ..Default::default()
        })
        .expect("describes the type with a config");
    for (label, description) in [("instance", instance), ("type by config", by_config)] {
        let controls = &description.info.controls;
        assert_bounds(controls, "rate", (0.05, 10.0), label);
        assert_bounds(controls, "level", (0.0, 1.0), label);
        assert_bounds(controls, "gain", (0.0, 2.0), label);
    }
}

#[test]
fn a_range_declared_on_one_entry_of_a_fan_out_reports_for_the_name() {
    for (first, second) in [
        (Some(LEVEL), None),
        (None, Some(LEVEL)),
        (Some(LEVEL), Some(LEVEL)),
    ] {
        let doc = document(pair(first, second), json!({}));
        for (mode, rig) in Rig::both(&doc) {
            let label = format!("{mode} {first:?}/{second:?}");
            assert_bounds(&rig.controls(), "level", (0.0, 1.0), &label);
        }
    }
}

#[test]
fn a_configured_value_outside_the_range_is_clamped_when_built() {
    let cases = [
        (json!({ "rate": 100.0 }), "rate", 10.0),
        (json!({ "rate": 0.001 }), "rate", 0.05),
        (json!({ "rate": 3.0 }), "rate", 3.0),
        (json!({ "level": 1.5 }), "level", 1.0),
        (json!({ "level": 0.4 }), "level", 0.4),
        // No range: the value stands.
        (json!({ "gain": 1.5 }), "gain", 1.5),
    ];
    for (config, key, want) in cases {
        for (mode, mut rig) in Rig::both(&document(ranged(), config.clone())) {
            assert_reads(&mut rig, key, want, &format!("{mode} config {config}"));
        }
    }
}

#[test]
fn a_default_outside_the_range_starts_at_its_nearest_end() {
    // The kit's lfo runs at 2 Hz and its mixer at 1 unless told otherwise.
    for (rate, level, want) in [
        ((5.0, 10.0), (0.0, 0.5), (5.0, 0.5)),
        ((0.1, 1.0), (1.5, 2.0), (1.0, 1.5)),
    ] {
        let doc = document(kit(Some(rate), Some(level)), json!({}));
        for (mode, mut rig) in Rig::both(&doc) {
            assert_reads(&mut rig, "rate", want.0, mode);
            assert_reads(&mut rig, "level", want.1, mode);
        }
    }
}

#[test]
fn the_first_audio_block_plays_the_clamped_starting_value() {
    let clamped = first_blocks(&document(ranged(), json!({ "level": 1.0 })));
    let over = first_blocks(&document(ranged(), json!({ "level": 1.5 })));
    let unranged = first_blocks(&document(kit(None, None), json!({ "level": 1.5 })));
    for i in 0..2 {
        let mode = clamped[i].0;
        assert!(peak(&clamped[i].1) > 0.01, "{mode}: the render is audible");
        let off = max_diff(&over[i].1, &clamped[i].1);
        assert!(
            off <= 1e-5,
            "{mode}: 1.5 plays {off} away from the clamped 1.0"
        );
        let unclamped = max_diff(&unranged[i].1, &clamped[i].1);
        assert!(
            unclamped > 0.05,
            "{mode}: without a range 1.5 plays louder than 1.0"
        );
    }
}

#[test]
fn a_fan_out_clamps_every_target_to_the_range_declared_on_one_entry() {
    let reference = first_blocks(&document(pair(Some(LEVEL), None), json!({ "level": 1.0 })));
    for (first, second) in [(Some(LEVEL), None), (None, Some(LEVEL))] {
        let over = first_blocks(&document(pair(first, second), json!({ "level": 1.5 })));
        for i in 0..2 {
            let off = max_diff(&over[i].1, &reference[i].1);
            assert!(
                off <= 1e-5,
                "{} {first:?}/{second:?}: 1.5 plays {off} away from 1.0",
                over[i].0
            );
        }
    }
}

#[test]
fn describing_a_type_by_config_reports_the_clamped_starting_value() {
    let mut rig = Rig::live();
    let described = rig
        .running()
        .describe_module(&DescribeModuleQuery {
            module_type: Some("kit".into()),
            config: Some(json!({ "rate": 100.0, "level": 1.5 })),
            ..Default::default()
        })
        .expect("describes the type with a config");
    for (key, want) in [("rate", 10.0), ("level", 1.0)] {
        let got = described.control_values[key].as_number().unwrap();
        assert!(near(got, want), "{key} described as {got}, wanted {want}");
    }
}
