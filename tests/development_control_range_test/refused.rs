//! The ranges refused, and those that need no refusal.

use super::*;

/// Every way a range can be wrong, with the numbers the error must name.
fn bad_ranges() -> Vec<(&'static str, Value, &'static str, Vec<&'static str>)> {
    vec![
        // Above the aliased lfo rate's 0.001-100.
        (
            "max above",
            kit(Some((0.5, 250.0)), None),
            "rate",
            vec!["0.5", "250", "0.001", "100"],
        ),
        // Below the aliased mixer level's 0-2.
        (
            "min below",
            kit(None, Some((-3.5, 1.5))),
            "level",
            vec!["-3.5", "1.5"],
        ),
        // Inverted.
        (
            "min above max",
            kit(Some((7.5, 2.5)), None),
            "rate",
            vec!["7.5", "2.5", "0.001", "100"],
        ),
    ]
}

#[test]
fn a_range_outside_the_aliased_range_or_inverted_is_refused_naming_everything() {
    for (label, definition, control, numbers) in bad_ranges() {
        let doc = document(definition, json!({}));
        let error = match InventionBuilder::new(RATE).build(invention(&doc)) {
            Ok(_) => panic!("{label}: a bad range was accepted"),
            Err(error) => error.to_string(),
        };
        for needle in ["kit", control].into_iter().chain(numbers) {
            assert!(
                error.contains(needle),
                "{label}: error lacks {needle:?}: {error}"
            );
        }
        // The offline engine refuses it the same way.
        let mut engine = RenderEngine::new(RATE);
        assert!(
            engine.load_json(&doc.to_string()).is_err(),
            "{label}: offline load"
        );
    }
}

#[test]
fn a_range_that_is_not_two_numbers_or_not_on_a_number_is_refused() {
    let loads = |control: &str, range: Value| {
        let mut definition = kit(None, None);
        definition["controls"][0]["control"] = json!(control);
        definition["controls"][0]["range"] = range;
        let doc = document(definition, json!({}));
        let built = serde_json::from_value(doc.clone())
            .is_ok_and(|doc| InventionBuilder::new(RATE).build(doc).is_ok());
        let offline = RenderEngine::new(RATE).load_json(&doc.to_string()).is_ok();
        assert_eq!(built, offline, "{control}: {doc}");
        built
    };
    let good = json!({ "min": 0.5, "max": 1.0 });
    assert!(loads("rate", good.clone()));
    assert!(!loads("waveform", good), "a choice has no range to narrow");
    for malformed in [
        json!({ "min": 0.5 }),
        json!({ "max": 1.0 }),
        json!({}),
        json!({ "min": "low", "max": 1.0 }),
        json!({ "min": 0.5, "max": null }),
        json!(1.0),
    ] {
        assert!(!loads("rate", malformed.clone()), "{malformed}");
    }
}

#[test]
fn a_reload_to_a_bad_range_is_refused_and_leaves_the_instance_untouched() {
    let mut rig = Rig::start(Mode::Live, &document(ranged(), json!({ "rate": 3.0 })));
    for (label, definition, _, _) in bad_ranges() {
        let refused = rig
            .running()
            .reload(invention(&document(definition, json!({}))));
        assert!(refused.is_err(), "{label}: the reload was accepted");
        assert_reads(&mut rig, "rate", 3.0, label);
        assert_bounds(&rig.controls(), "rate", (0.05, 10.0), label);
    }
}

#[test]
fn a_range_equal_to_the_aliased_range_is_accepted() {
    let doc = document(kit(Some((0.001, 100.0)), Some((0.0, 2.0))), json!({}));
    for (mode, rig) in Rig::both(&doc) {
        assert_bounds(&rig.controls(), "rate", (0.001, 100.0), mode);
        assert_bounds(&rig.controls(), "level", (0.0, 2.0), mode);
    }
}

#[test]
fn disagreeing_ranges_on_one_name_are_refused() {
    let doc = document(pair(Some((0.0, 1.0)), Some((0.0, 1.5))), json!({}));
    assert!(InventionBuilder::new(RATE).build(invention(&doc)).is_err());
}
