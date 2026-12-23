//! A development that declares no range.

use super::*;

#[test]
fn a_development_without_ranges_describes_and_clamps_as_before() {
    let doc = document(kit(None, None), json!({}));
    for (mode, mut rig) in Rig::both(&doc) {
        let controls = rig.controls();
        assert_bounds(&controls, "rate", (0.001, 100.0), mode);
        assert_bounds(&controls, "level", (0.0, 2.0), mode);
        rig.set("v", "rate", 1000.0);
        assert_reads(&mut rig, "rate", 100.0, mode);
        rig.set("v", "level", 2.0);
        assert_reads(&mut rig, "level", 2.0, mode);
    }
}

#[test]
fn a_development_without_ranges_renders_as_the_same_wiring_flat() {
    let flat = json!({
        "version": "1.0.0",
        "modules": [
            constant("src"),
            { "id": "mix", "type": "mixer",
              "config": { "channel_count": 1, "levels": [1.5] } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } },
        ],
        "connections": [
            wire("src", "audio", "mix", "audio.0"),
            wire("mix", "audio_left", "dac", "audio"),
        ],
    });
    let want = first_blocks(&flat);
    let got = first_blocks(&document(kit(None, None), json!({ "level": 1.5 })));
    for i in 0..2 {
        assert!(peak(&want[i].1) > 0.01, "{}: audible", want[i].0);
        let off = max_diff(&got[i].1, &want[i].1);
        assert!(off <= 1e-6, "{}: {off} from the flat render", got[i].0);
    }
}

#[test]
fn serializing_leaves_a_range_out_unless_one_is_declared() {
    let plain = serde_json::to_value(invention(&document(kit(None, None), json!({})))).unwrap();
    for control in plain["developments"][0]["definition"]["controls"]
        .as_array()
        .unwrap()
    {
        assert!(
            control.get("range").is_none(),
            "a control without a range gained one: {control}"
        );
    }

    let saved = serde_json::to_value(invention(&document(ranged(), json!({})))).unwrap();
    let controls = saved["developments"][0]["definition"]["controls"]
        .as_array()
        .unwrap();
    let by_name = |name: &str| controls.iter().find(|c| c["name"] == name).unwrap();
    assert_eq!(by_name("rate")["range"]["min"].as_f64(), Some(0.05));
    assert_eq!(by_name("rate")["range"]["max"].as_f64(), Some(10.0));
    assert!(by_name("gain").get("range").is_none());
}
