use serde_json::json;

use super::controls::{RESET, STORE, STORED, TABLE, VALUE};
use super::*;
use crate::control_request::apply_declared;

fn memory(config: serde_json::Value) -> Box<dyn Module + Send> {
    let built = MemoryFactory.build(48_000, &config).unwrap();
    match built.module {
        crate::GraphModule::Module(module) => module,
        crate::GraphModule::Sink(_) => unreachable!("a memory is no sink"),
    }
}

/// Plays one frame a column of `value`, `store` and `reset` (each connected
/// if given), and returns `stored`.
fn play(memory: &mut dyn Module, inputs: [&[f32]; 3]) -> Vec<f32> {
    let frames = inputs.iter().map(|frames| frames.len()).max().unwrap();
    for (index, carried) in inputs.iter().enumerate() {
        memory.set_input_connected(index, !carried.is_empty());
        let block = memory.input_block_mut(index);
        block.fill(0.0);
        block[..carried.len()].copy_from_slice(carried);
    }
    memory.process(frames);
    memory.output_block(0)[..frames].to_vec()
}

fn fire(memory: &mut dyn Module, control: ControlIndex) {
    apply_declared(memory, control, RtValue::Bool(true)).unwrap();
}

fn write(memory: &mut dyn Module, value: f32) {
    apply_declared(memory, VALUE, RtValue::F32(value)).unwrap();
}

fn reading(memory: &dyn Module) -> RtValue {
    memory.declared().unwrap().1.load(STORED).unwrap()
}

#[test]
fn it_takes_the_value_on_the_sample_store_rises_and_no_other() {
    let mut memory = memory(json!({ "start_value": 9 }));
    let value = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
    let store = [0.0, 1.0, 1.0, 0.5, 0.51, 0.0, 0.0];
    let stored = play(&mut *memory, [&value, &store, &[]]);
    assert_eq!(stored, [9.0, 2.0, 2.0, 2.0, 5.0, 5.0, 5.0]);
}

#[test]
fn a_store_high_from_the_first_sample_rises_there_and_not_again_in_the_next_block() {
    let mut memory = memory(json!({}));
    assert_eq!(play(&mut *memory, [&[4.0], &[1.0], &[]]), [4.0]);
    assert_eq!(play(&mut *memory, [&[5.0], &[1.0], &[]]), [4.0]);
}

#[test]
fn a_reset_goes_back_to_the_start_and_wins_over_a_store_on_its_sample() {
    let mut memory = memory(json!({ "start_value": -2 }));
    let store = [1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
    let reset = [0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    let stored = play(&mut *memory, [&[], &store, &reset]);
    assert_eq!(stored, [1.0, 1.0, -2.0, -2.0, -2.0, 1.0]);
}

#[test]
fn a_value_that_is_not_finite_is_not_taken() {
    let mut memory = memory(json!({}));
    let value = [3.0, 0.0, f32::NAN, 0.0, f32::INFINITY];
    let store = [1.0, 0.0, 1.0, 0.0, 1.0];
    assert_eq!(play(&mut *memory, [&value, &store, &[]]), [3.0; 5]);
}

#[test]
fn fired_by_name_it_takes_the_wire_on_the_next_sample_or_else_the_control() {
    let mut memory = memory(json!({ "value": 7 }));
    fire(&mut *memory, STORE);
    assert_eq!(play(&mut *memory, [&[], &[0.0; 2], &[]]), [7.0; 2]);
    fire(&mut *memory, STORE);
    assert_eq!(play(&mut *memory, [&[3.0, 4.0], &[], &[]]), [3.0; 2]);
    assert_eq!(reading(&*memory), RtValue::F32(3.0));
}

#[test]
fn fired_by_name_a_reset_wins_over_a_store_however_either_comes() {
    for (events, store) in [
        (&[STORE, RESET][..], 0.0),
        (&[RESET, STORE], 0.0),
        (&[RESET], 1.0),
    ] {
        let mut memory = memory(json!({ "start_value": 5 }));
        for &event in events {
            fire(&mut *memory, event);
        }
        let stored = play(&mut *memory, [&[2.0], &[store], &[]]);
        assert_eq!(stored, [5.0], "{events:?}");
    }
}

/// Writes due at several samples and applied late finish one sample's events
/// before the next one's writes, with nothing played between.
#[test]
fn a_store_keeps_the_value_written_for_it_though_a_later_write_lands_with_it() {
    let mut memory = memory(json!({}));
    write(&mut *memory, 2.0);
    fire(&mut *memory, STORE);
    memory.finish_events();
    assert_eq!(reading(&*memory), RtValue::F32(2.0), "read before it plays");
    write(&mut *memory, 8.0);
    assert_eq!(play(&mut *memory, [&[], &[0.0], &[]]), [2.0]);

    // A store after a reset, each finished: the store came last.
    fire(&mut *memory, RESET);
    memory.finish_events();
    fire(&mut *memory, STORE);
    memory.finish_events();
    assert_eq!(play(&mut *memory, [&[], &[0.0], &[]]), [8.0]);
}

#[test]
fn it_rests_while_store_and_reset_hold_and_is_silent_only_at_zero() {
    let quiet = |memory: &dyn Module| (memory.skip(&crate::Unbounded), memory.silent_while(0));
    let (store, both) = (1 << STORE_IN, 1 << STORE_IN | 1 << RESET_IN);
    let mut zero = memory(json!({}));
    assert_eq!(quiet(&*zero), (Skip::Still(both), Some(store)));
    fire(&mut *zero, STORE);
    assert_eq!(quiet(&*zero), (Skip::Never, None));
    play(&mut *zero, [&[], &[0.0], &[]]);
    assert_eq!(quiet(&*zero), (Skip::Still(both), None));

    // Holding 0 but starting elsewhere, a reset would sound.
    let mut lifted = memory(json!({ "start_value": 1, "value": 0 }));
    play(&mut *lifted, [&[], &[1.0], &[]]);
    assert_eq!(quiet(&*lifted), (Skip::Still(both), Some(both)));
}

#[test]
fn a_written_value_stays_where_whole_numbers_are_exact() {
    let mut memory = memory(json!({ "value": 1e9 }));
    let value = |memory: &dyn Module| memory.declared().unwrap().1.load(VALUE);
    assert_eq!(value(&*memory), Some(RtValue::F32(LIMIT)));
    write(&mut *memory, -1e9);
    assert_eq!(value(&*memory), Some(RtValue::F32(-LIMIT)));
    let stored = TABLE.resolve("stored").unwrap();
    let refused = memory.apply(stored, RtValue::F32(1.0));
    assert_eq!(refused, Err(Refusal::Unsupported));
}
