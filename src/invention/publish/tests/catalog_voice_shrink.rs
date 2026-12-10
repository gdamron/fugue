//! A development instance whose voice count a change alone shrinks lets
//! the voices it drops ring out, as cleanly as any install (see
//! `catalog`): taking them over, ringing them, carrying them on through a
//! second shrink and a grow, ending a held one's note, dropping the oldest
//! past the budget, and freeing them with the instance as it is removed or
//! rebuilt fresh allocate, free and lock nothing on the audio thread,
//! untimed and timed, resting on and off.

use super::catalog_voices::{clean_block, pad_rig, VOICED};
use super::*;
use crate::alloc_counter::allocator_events;
use crate::control_request::When;
use crate::invention::development::rest::RestingScope;
use crate::invention::development::DevelopmentModule;

/// The pad at `count` voices, its attack short enough that a note a block
/// long sounds for its whole release.
fn pad_at(count: usize) -> serde_json::Value {
    serde_json::json!({ "voice_count": count, "attack": 0.001 })
}

/// How the rig's `pad` leaves its voices: (ringing, held).
fn leaving(rig: &Rig) -> (usize, usize) {
    rig.graph.modules["pad"]
        .module()
        .as_any()
        .and_then(|any| any.downcast_ref::<DevelopmentModule>())
        .map_or((0, 0), DevelopmentModule::leaving_voices)
}

/// A rig playing the pad voice as `pad` at 16 voices into the dac, every
/// voice struck and the last, on voice 15, still held.
fn sounding() -> Rig {
    let mut rig = pad_rig();
    rig.render(1);
    let built = rig.build("pad", VOICED, pad_at(16));
    rig.live
        .edit(|change| {
            change.upsert("pad", built);
            change.connect(edge("pad", "audio", "dac", "audio"))
        })
        .unwrap();
    rig.render(2);
    strike(&mut rig, 15).unwrap();
    rig.live.write_input("pad", "frequency", 880.0).unwrap();
    rig.live.write_input("pad", "gate", 1.0).unwrap();
    rig.render(2);
    rig
}

/// Strikes `notes` notes, each released a block later, cleanly.
fn strike(rig: &mut Rig, notes: usize) -> Result<(), String> {
    for n in 0..notes {
        let frequency = 110.0 + 10.0 * n as f32;
        rig.live.write_input("pad", "frequency", frequency).unwrap();
        rig.live.write_input("pad", "gate", 1.0).unwrap();
        clean_block(rig, &format!("note {n} on"))?;
        rig.live.write_input("pad", "gate", 0.0).unwrap();
        clean_block(rig, &format!("note {n} off"))?;
    }
    Ok(())
}

/// Changes `pad` to `count` voices taking over the running instance, at
/// once or `timed` two blocks on, then renders clean blocks past it.
fn change(rig: &mut Rig, count: usize, timed: bool) -> Result<(), String> {
    let built = rig.build("pad", VOICED, pad_at(count));
    if timed {
        let mut publisher = rig.live.publisher().lock().unwrap();
        let mut change = rig.live.change_on(&publisher);
        change.upsert_carried("pad", built);
        let prepared = change.prepare().map_err(|e| e.to_string())?;
        let at = rig.graph.current_sample + 64 * 2;
        let retain = (
            Box::new(|_: &mut RuntimeState| {}) as _,
            rig.live.port(),
            Default::default(),
        );
        if publisher
            .publish_timed(prepared, When::AtSample(at), None, retain, |_| Ok(()))
            .is_err()
        {
            return Err(format!("{count} voices: the timed change was refused"));
        }
    } else {
        let committed = rig
            .live
            .edit(|change| {
                change.upsert_carried("pad", built);
                Ok(())
            })
            .unwrap();
        if committed.carried != ["pad"] {
            return Err(format!("{count} voices: not carried"));
        }
        let ((), allocs, frees) = allocator_events(|| rig.graph.ensure_process_order());
        if (allocs, frees) != (0, 0) {
            return Err(format!(
                "{count} voices: taking over made {allocs} allocations, {frees} frees"
            ));
        }
    }
    for block in 0..6 {
        clean_block(rig, &format!("{count} voices, block {block}"))?;
    }
    if timed {
        rig.live.adopt_landed();
    }
    Ok(())
}

/// 16 to 8, 8 to 4 while voices still leave, then back to 8, a held note
/// ended on a leaving voice; then the instance goes, freeing what leaves.
fn shrink_and_back(timed: bool, rebuilt: bool) -> Result<(), String> {
    let mut rig = sounding();
    change(&mut rig, 8, timed)?;
    let (ringing, _) = leaving(&rig);
    if ringing != 8 {
        return Err(format!("16 to 8: {ringing} voices ring out, not 8"));
    }
    change(&mut rig, 4, timed)?;
    change(&mut rig, 8, timed)?;
    let (ringing, held) = leaving(&rig);
    if ringing != 12 || held > 16 {
        return Err(format!("4 to 8: {ringing} ring out of {held}, not 12"));
    }
    rig.live.write_input("pad", "gate", 0.0).unwrap();
    for block in 0..4 {
        clean_block(&mut rig, &format!("the held note ends, block {block}"))?;
    }
    rig.live.reclaim();
    // The instance goes with its leaving voices: removed, or rebuilt
    // fresh with another config. Either is freed off the audio thread.
    match rebuilt {
        true => {
            let config =
                serde_json::json!({ "voice_count": 8, "attack": 0.001, "reuse_pitch": true });
            let built = rig.build("pad", VOICED, config);
            rig.live
                .edit(|change| {
                    change.upsert("pad", built);
                    Ok(())
                })
                .unwrap();
        }
        false => {
            rig.live
                .edit(|change| {
                    change.remove("pad");
                    Ok(())
                })
                .unwrap();
        }
    }
    let ((), allocs, frees) = allocator_events(|| rig.graph.ensure_process_order());
    if (allocs, frees) != (0, 0) {
        return Err(format!("going: {allocs} allocations, {frees} frees"));
    }
    for block in 0..4 {
        clean_block(&mut rig, &format!("gone, block {block}"))?;
    }
    rig.live.reclaim();
    Ok(())
}

#[test]
fn leaving_voices_ring_out_and_go_with_a_clean_audio_thread() {
    for resting in [true, false] {
        let _on = RestingScope::enter(resting);
        for timed in [false, true] {
            for rebuilt in [false, true] {
                shrink_and_back(timed, rebuilt).unwrap_or_else(|why| {
                    panic!("resting {resting}, timed {timed}, rebuilt {rebuilt}: {why}")
                });
            }
        }
    }
}

#[test]
fn no_more_than_the_budget_leave_and_the_oldest_fade_clean() {
    let _on = RestingScope::enter(true);
    let mut rig = sounding();
    let mut most = 0;
    for round in 0..4 {
        change(&mut rig, 8, false).unwrap_or_else(|why| panic!("round {round}: {why}"));
        let (ringing, held) = leaving(&rig);
        assert!(held <= 16, "round {round}: {held} voices leave");
        most = most.max(ringing);
        change(&mut rig, 16, false).unwrap_or_else(|why| panic!("round {round}: {why}"));
        // The pool has gone round: these go to the voices just added.
        strike(&mut rig, 8).unwrap_or_else(|why| panic!("round {round}: {why}"));
        rig.live.reclaim();
    }
    assert_eq!(most, 16, "the budget is reached");
}

#[test]
fn leaving_voices_rest_and_then_the_instance_rests() {
    let _on = RestingScope::enter(true);
    let mut rig = sounding();
    change(&mut rig, 8, false).unwrap();
    rig.live.write_input("pad", "gate", 0.0).unwrap();
    // At rest, the instance and its eight voices rest.
    let pad = |rig: &Rig| rig.graph.modules["pad"].module().resting_instances();
    let mut blocks = 0;
    while leaving(&rig).0 > 0 && blocks < 20_000 {
        rig.render(1);
        if leaving(&rig).0 > 0 {
            assert!(pad(&rig) < 9, "at rest while a voice rings out");
        }
        blocks += 1;
    }
    assert_eq!(leaving(&rig), (0, 8), "every leaving voice rests");
    let mut more = 0;
    while pad(&rig) < 9 && more < 2000 {
        rig.render(1);
        more += 1;
    }
    let pad = rig.graph.modules["pad"].module();
    assert!(pad.resting_instances() > 8, "the instance itself rests");
}

#[test]
fn a_write_to_the_whole_pool_reaches_the_voices_ringing_out() {
    let _on = RestingScope::enter(true);
    let (mut shrunk, mut kept) = (sounding(), sounding());
    change(&mut shrunk, 8, false).unwrap();
    kept.render(6);
    for rig in [&mut shrunk, &mut kept] {
        let surface = rig.live.control_surfaces.lock().unwrap()["pad"].clone();
        surface.set_control("warmth", 300.0.into()).unwrap();
    }
    let (heard, unchanged) = (shrunk.render(200), kept.render(200));
    let worst = (heard.iter().zip(&unchanged)).fold(0.0f32, |w, (a, b)| w.max((a - b).abs()));
    assert!(worst < 1e-6, "the pad left at 16 voices differs by {worst}");
}

/// 16 to 1, to 16 and back to 1 with no block between, a write to the
/// whole pool waking the voices the grow added before the last: they have
/// never sounded, so only the 15 that played leave.
fn grown_and_dropped_unplayed() -> Result<(), String> {
    let mut rig = sounding();
    for (step, count) in [1, 16, 1].into_iter().enumerate() {
        let built = rig.build("pad", VOICED, pad_at(count));
        if step == 2 {
            let surface = rig.live.control_surfaces.lock().unwrap()["pad"].clone();
            surface.set_control("warmth", 300.0.into()).unwrap();
        }
        rig.live
            .edit(|change| {
                change.upsert_carried("pad", built);
                Ok(())
            })
            .unwrap();
        if step < 2 {
            let ((), allocs, frees) = allocator_events(|| rig.graph.ensure_process_order());
            if (allocs, frees) != (0, 0) {
                return Err(format!("to {count}: {allocs} allocations, {frees} frees"));
            }
        }
    }
    // The write applies as the block starts, before the last change.
    for block in 0..4 {
        clean_block(&mut rig, &format!("block {block}"))?;
    }
    if leaving(&rig) != (15, 15) {
        return Err(format!("{:?} leave, not the 15 that played", leaving(&rig)));
    }
    Ok(())
}

#[test]
fn voices_grown_and_dropped_before_they_play_do_not_leave() {
    for resting in [true, false] {
        let _on = RestingScope::enter(resting);
        grown_and_dropped_unplayed().unwrap_or_else(|why| panic!("resting {resting}: {why}"));
    }
}

#[test]
fn an_instance_that_never_played_has_no_voices_to_leave() {
    let _on = RestingScope::enter(true);
    let mut rig = pad_rig();
    rig.render(1);
    let built = rig.build("pad", VOICED, pad_at(16));
    rig.live
        .edit(|change| {
            change.upsert("pad", built);
            change.connect(edge("pad", "audio", "dac", "audio"))
        })
        .unwrap();
    rig.graph.ensure_process_order();
    // A write wakes its voices, but none has sounded.
    let surface = rig.live.control_surfaces.lock().unwrap()["pad"].clone();
    surface.set_control("warmth", 300.0.into()).unwrap();
    let built = rig.build("pad", VOICED, pad_at(1));
    rig.live
        .edit(|change| {
            change.upsert_carried("pad", built);
            Ok(())
        })
        .unwrap();
    for block in 0..4 {
        clean_block(&mut rig, &format!("block {block}")).unwrap();
    }
    assert_eq!(leaving(&rig), (0, 0));
}

/// A rig whose `pad` plays the pad voice into a development holding a
/// feedback loop: a voice that can never rest, a development deep.
fn nested_loop_rig() -> Rig {
    let mut voice: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/voices/pad_voice.json"
    ))
    .unwrap();
    voice["modules"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!(
            { "id": "echo", "type": "echo_loop" }
        ));
    voice["connections"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!(
            { "from": "vca", "from_port": "audio", "to": "echo", "to_port": "audio" }
        ));
    voice["outputs"] =
        serde_json::json!([{ "name": "audio", "from": "echo", "from_port": "audio" }]);
    let echo = serde_json::json!({
        "version": "1.0.0",
        "modules": [
            { "id": "delay", "type": "delay", "config": { "time": 0.01, "feedback": 0.0 } },
            { "id": "back", "type": "vca", "config": { "level": 0.3 } }
        ],
        "connections": [
            { "from": "delay", "from_port": "audio", "to": "back", "to_port": "audio" },
            { "from": "back", "from_port": "audio", "to": "delay", "to_port": "audio" }
        ],
        "inputs": [{ "name": "audio", "to": "delay", "to_port": "audio" }],
        "outputs": [{ "name": "audio", "from": "delay", "from_port": "audio" }]
    });
    let rig = serde_json::json!({
        "version": "1.0.0",
        "developments": [
            { "name": "echo_loop", "definition": echo },
            { "name": VOICED, "definition": voice }
        ],
        "modules": [{ "id": "dac", "type": "dac", "config": { "soft_clip": false } }],
        "connections": []
    });
    Rig::new(&rig.to_string())
}

#[test]
fn a_voice_holding_a_development_that_never_rests_fades_at_the_shrink() {
    let _on = RestingScope::enter(true);
    let mut rig = nested_loop_rig();
    rig.render(1);
    let built = rig.build("pad", VOICED, pad_at(16));
    rig.live
        .edit(|change| {
            change.upsert("pad", built);
            change.connect(edge("pad", "audio", "dac", "audio"))
        })
        .unwrap();
    rig.render(2);
    strike(&mut rig, 16).unwrap();
    change(&mut rig, 8, false).unwrap();
    assert_eq!(
        leaving(&rig),
        (0, 0),
        "the dropped voices fade at the change"
    );
}
