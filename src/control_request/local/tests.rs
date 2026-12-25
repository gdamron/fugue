//! What a module's own number API sets and reads, control by control.

use super::{local_get, local_set};
use crate::factory::{GraphModule, ModuleFactory};
use crate::test_support::dial::DialFactory;

/// Each kind of control takes the numbers it can hold, clamping where it
/// declares a clamp, and refuses the rest unchanged.
#[test]
fn each_kind_takes_only_the_numbers_it_can_hold() {
    let built = DialFactory.build(48_000, &serde_json::json!({})).unwrap();
    let GraphModule::Module(mut dial) = built.module else {
        panic!("a dial is no sink");
    };
    for (key, value, held) in [
        ("level", 0.5, Some(0.5)),
        ("level", 7.0, Some(1.0)),
        ("level", f32::INFINITY, None),
        ("steps", 3.0, Some(3.0)),
        ("steps", 90.0, Some(8.0)),
        ("steps", 2.5, None),
        ("index", 7.0, Some(7.0)),
        ("shape", 1.0, Some(1.0)),
        ("shape", 2.0, None),
        ("shape", -1.0, None),
        ("held", 1.0, Some(1.0)),
        ("held", 0.0, Some(0.0)),
        ("missing", 0.0, None),
    ] {
        let before = local_get(&*dial, key).ok();
        let set = local_set(&mut *dial, key, value);
        assert_eq!(set.is_ok(), held.is_some(), "{key} = {value}: {set:?}");
        assert_eq!(
            local_get(&*dial, key).ok(),
            held.or(before),
            "{key} = {value}"
        );
    }
}

/// A number that cannot be set is refused in words: a choice past its
/// options, whatever its module would say of it, a note past the last, and a
/// control only the module writes.
#[test]
fn a_number_that_cannot_be_set_is_refused_saying_why() {
    for (type_id, key, value, why) in [
        ("oscillator", "waveform", 99.0, "cannot hold 99"),
        ("delay", "glide", 2.0, "cannot hold 2"),
        (
            "sample_instrument",
            "note_on",
            128.0,
            "cannot hold that value",
        ),
        (
            "clock",
            "bar",
            1.0,
            "was not applied: its module does not take that write for this control",
        ),
    ] {
        let registry = crate::ModuleRegistry::default();
        let mut built = registry
            .build(type_id, 48_000, &serde_json::json!({}))
            .unwrap();
        let refused = built.module.module_mut().set_control(key, value);
        assert_eq!(refused.unwrap_err(), format!("Control '{key}' {why}"));
    }
}
