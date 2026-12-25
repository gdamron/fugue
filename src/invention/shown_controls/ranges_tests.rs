//! A module built within the range an entry gives its control.

use serde_json::json;

use super::*;
use crate::invention::format::ControlRange;

/// A module built as a piece holding `control` within `min` to `max` builds
/// it: its surface, and the warnings.
fn built(
    (module_type, config): (&str, Value),
    control: &str,
    (min, max): (f64, f64),
) -> Result<(ControlSurfaceInstance, Vec<String>), String> {
    let entry = ShownControl {
        module: "it".into(),
        control: control.into(),
        label: None,
        range: Some(ControlRange { min, max }),
    };
    let (built, warnings) = load_warnings::collected(|| {
        let registry = ModuleRegistry::default();
        let spec = (module_type, &config);
        build_within(&registry, spec, 48_000, &[entry], ModuleRegistry::build)
    });
    let built = built.map_err(|error| error.to_string())?;
    let warnings = warnings.iter().map(ToString::to_string).collect();
    Ok((built.control_surface.unwrap(), warnings))
}

#[test]
fn a_module_is_built_at_the_nearest_end_of_its_range() {
    let levels = ("mixer", json!({ "levels": [0.875] }));
    let (mixer, warnings) = built(levels.clone(), "level.0", (0.25, 0.5)).unwrap();
    assert_eq!(
        mixer.get_control("level.0").unwrap(),
        ControlValue::Number(0.5)
    );
    assert_eq!(mixer.held_range("level.0"), Some((0.25, 0.5)));
    let said = "control 'level.0' loads at 0.5, not 0.875: the piece holds it within 0.25 to 0.5";
    assert_eq!(warnings, [said]);

    let (mixer, warnings) = built(levels.clone(), "level.0", (0.5, 1.0)).unwrap();
    assert_eq!(
        mixer.get_control("level.0").unwrap(),
        ControlValue::Number(0.875)
    );
    assert_eq!(warnings, Vec::<String>::new());

    let refused = built(levels, "level.0", (0.0, 3.0)).err().unwrap();
    assert!(refused.contains("lies outside the range"), "{refused}");
    let whole = built(("melody", json!({})), "degree.0", (0.0, 4.0));
    let refused = whole.err().unwrap();
    assert!(refused.contains("which 'degrees' sets"), "{refused}");
}
