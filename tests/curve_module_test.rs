//! The `curve` module through the public surface: its description, a
//! document that uses it rendered, and a reload that changes its points.

use fugue::rpc::{DescribeModuleQuery, ModuleDescription, ModuleTypeList, ModuleTypeQuery};
use fugue::rpc::{RegistryScope, TypeDetail};
use fugue::{Invention, ModuleRegistry, RenderEngine};
use serde_json::{json, Value};

const RATE: u32 = 48_000;
const FRAMES: usize = 4800;
/// The frames a rebuilt module's audio takes to come in: 10 ms.
const RAMP: usize = 480;

fn describe(config: Option<Value>) -> Result<Value, String> {
    let query = DescribeModuleQuery {
        module_type: Some("curve".into()),
        config,
        ..Default::default()
    };
    let registry = ModuleRegistry::default();
    ModuleDescription::from_registry(&registry, RATE, RegistryScope::Running, &query)
        .map(|description| serde_json::to_value(description).unwrap())
        .map_err(|error| error.message)
}

#[test]
fn the_type_is_listed_with_a_value_in_and_a_value_out() {
    let query = ModuleTypeQuery {
        detail: TypeDetail::Index,
        ..Default::default()
    };
    let list = ModuleTypeList::from_registry(
        &ModuleRegistry::default(),
        RATE,
        RegistryScope::Running,
        &query,
    )
    .unwrap();
    let listed = serde_json::to_string(&list).unwrap();
    assert!(listed.contains("\"curve\""), "{listed}");

    for config in [
        None,
        Some(json!({})),
        Some(json!({ "axis": "pitch", "points": [[36, 1], [84, 0]] })),
    ] {
        let description = describe(config).unwrap();
        let ports = |side: &str| -> Vec<String> {
            let ports = description[side]
                .as_array()
                .unwrap_or_else(|| panic!("{description}"));
            ports
                .iter()
                .map(|port| port.as_str().unwrap_or(&port["name"].to_string()).into())
                .collect()
        };
        assert_eq!(ports("inputs"), ["value"], "{description}");
        assert_eq!(ports("outputs"), ["value"], "{description}");
    }
}

#[test]
fn a_config_it_cannot_run_is_refused_by_the_description_too() {
    let error = describe(Some(json!({ "points": [[1, 0], [0, 1]] }))).unwrap_err();
    assert!(
        error.contains("curve") && error.contains("points[1][0]"),
        "{error}"
    );
    let error = describe(Some(json!({ "slope": 2 }))).unwrap_err();
    assert!(
        error.contains("curve") && error.contains("slope"),
        "{error}"
    );
}

/// A 440 Hz sine, through a curve of `points`, into a dac.
fn piece(points: Value) -> Invention {
    let document = json!({
        "version": "1.0.0",
        "modules": [
            { "id": "tone", "type": "oscillator",
              "config": { "waveform": "sine", "frequency": 440.0 } },
            { "id": "map", "type": "curve", "config": { "points": points } },
            { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
        ],
        "connections": [
            { "from": "tone", "from_port": "audio", "to": "map", "to_port": "value" },
            { "from": "map", "from_port": "value", "to": "dac", "to_port": "audio" }
        ]
    });
    Invention::from_json(&document.to_string()).unwrap()
}

/// The tone at half level, and the same tone upside down.
fn half() -> Value {
    json!([[-1, -0.5], [1, 0.5]])
}

fn upside_down() -> Value {
    json!([[-1, 0.5], [1, -0.5]])
}

fn render(engine: &mut RenderEngine) -> Vec<f32> {
    let mut output = vec![0.0; FRAMES * 2];
    engine.render_interleaved(&mut output).unwrap();
    output
}

fn engine_playing(invention: Invention) -> RenderEngine {
    let mut engine = RenderEngine::new(RATE);
    engine.load_invention(invention).unwrap();
    engine
}

#[test]
fn a_document_that_inverts_a_tone_renders_its_negative() {
    let upright = render(&mut engine_playing(piece(half())));
    let inverted = render(&mut engine_playing(piece(upside_down())));
    assert!(upright.iter().any(|sample| sample.abs() > 0.4), "silent");
    for (a, b) in upright.iter().zip(&inverted) {
        assert!((a + b).abs() < 1e-6, "{a} and {b}");
    }
}

#[test]
fn a_reload_changes_the_points_and_the_tone_goes_on() {
    let mut engine = engine_playing(piece(upside_down()));
    let before = render(&mut engine);
    engine.reload(piece(half())).unwrap();
    let after = render(&mut engine);

    // A render that never inverted, a block further on: the reload changed
    // only the points, so the tone kept its phase. The rebuilt curve comes
    // in over its first 10 ms (480 frames), crossfading from the inverted
    // tone, and is the upright one's from there.
    let mut upright = engine_playing(piece(half()));
    render(&mut upright);
    let expected = render(&mut upright);
    for (a, b) in after.iter().zip(&expected).skip(2 * RAMP) {
        assert!((a - b).abs() < 1e-5, "{a} and {b}");
    }
    assert!(before.iter().zip(&after).any(|(a, b)| a * b < -0.1));
}
