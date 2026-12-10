//! An instance playing voices, rebuilt in place by a definition edit or a
//! `reuse_pitch` change, keeps what the edit left of it as cleanly as a
//! plain instance does (see `catalog_inner_keep`): each voice keeps what
//! it can of the voice it replaces, or every voice plays on, and the
//! voices ringing out after a shrink fade or ring on, allocating, freeing
//! and locking nothing on the audio thread. Untimed and timed, resting on
//! and off.

use super::catalog_inner_keep::{keep, playing, PAD};
use super::catalog_voices::clean_block;
use super::*;
use crate::invention::development::rest::RestingScope;
use crate::invention::development::DevelopmentModule;
use serde_json::json;

/// The pad at eight voices, `reuse_pitch` as given.
fn voiced(count: usize, reuse_pitch: Option<bool>) -> serde_json::Value {
    let mut config = json!({ "voice_count": count });
    if let Some(on) = reuse_pitch {
        config["reuse_pitch"] = json!(on);
    }
    config
}

/// How the rig's `pad` leaves its voices: (ringing, held).
fn leaving(rig: &Rig) -> (usize, usize) {
    rig.graph.modules["pad"]
        .module()
        .as_any()
        .and_then(|any| any.downcast_ref::<DevelopmentModule>())
        .map_or((0, 0), DevelopmentModule::leaving_voices)
}

/// The pad at eight voices, every voice struck, then shrunk to two by a
/// count change alone: six voices ring out.
fn shrunk() -> Rig {
    let mut rig = playing(PAD, voiced(8, None));
    for n in 1..8 {
        rig.live.write_input("pad", "gate", 0.0).unwrap();
        clean_block(&mut rig, &format!("note {n} off")).unwrap();
        let frequency = 220.0 + 20.0 * n as f32;
        rig.live.write_input("pad", "frequency", frequency).unwrap();
        rig.live.write_input("pad", "gate", 1.0).unwrap();
        clean_block(&mut rig, &format!("note {n} on")).unwrap();
    }
    let built = rig.build("pad", PAD, voiced(2, None));
    let committed = rig
        .live
        .edit(|change| {
            change.upsert_carried("pad", built);
            Ok(())
        })
        .unwrap();
    assert_eq!(committed.carried, ["pad"]);
    clean_block(&mut rig, "the shrink").unwrap();
    assert_eq!(leaving(&rig).0, 6, "six voices ring out");
    rig
}

#[test]
fn a_definition_edit_keeps_every_voice_cleanly() {
    for resting in [false, true] {
        let _on = RestingScope::enter(resting);
        let mut rig = playing(PAD, voiced(8, None));
        keep(&mut rig, true, (PAD, voiced(8, None)), false)
            .unwrap_or_else(|why| panic!("resting {resting}: {why}"));
        keep(&mut rig, false, (PAD, voiced(8, None)), false)
            .unwrap_or_else(|why| panic!("resting {resting}, back: {why}"));
    }
}

#[test]
fn a_resting_voiced_instance_keeps_its_voices_cleanly() {
    let _on = RestingScope::enter(true);
    let mut rig = playing(PAD, voiced(8, None));
    rig.live.write_input("pad", "gate", 0.0).unwrap();
    let mut block = 0;
    while rig.graph.modules["pad"].module().resting_instances() == 0 && block < 20_000 {
        rig.render(1);
        block += 1;
    }
    assert!(rig.graph.modules["pad"].module().resting_instances() > 0);
    keep(&mut rig, true, (PAD, voiced(8, None)), false).unwrap();
}

#[test]
fn a_reuse_pitch_change_keeps_every_voice_cleanly_untimed_and_timed() {
    for resting in [false, true] {
        for timed in [false, true] {
            let _on = RestingScope::enter(resting);
            let mut rig = playing(PAD, voiced(8, Some(false)));
            keep(&mut rig, false, (PAD, voiced(8, Some(true))), timed)
                .unwrap_or_else(|why| panic!("resting {resting}, timed {timed}: {why}"));
        }
    }
}

#[test]
fn the_voices_ringing_out_fade_at_a_definition_edit_cleanly() {
    for resting in [false, true] {
        let _on = RestingScope::enter(resting);
        let mut rig = shrunk();
        keep(&mut rig, true, (PAD, voiced(2, None)), false)
            .unwrap_or_else(|why| panic!("resting {resting}: {why}"));
        assert_eq!(leaving(&rig), (0, 0), "resting {resting}: they faded");
    }
}

#[test]
fn the_voices_ringing_out_ring_on_through_a_reuse_pitch_change_cleanly() {
    for resting in [false, true] {
        for timed in [false, true] {
            let _on = RestingScope::enter(resting);
            let mut rig = shrunk();
            let ringing = leaving(&rig).0;
            keep(&mut rig, false, (PAD, voiced(2, Some(true))), timed)
                .unwrap_or_else(|why| panic!("resting {resting}, timed {timed}: {why}"));
            let (still, held) = leaving(&rig);
            assert!(
                held == ringing && still > 0,
                "resting {resting}, timed {timed}: {still} ring of {held} held, {ringing} before"
            );
        }
    }
}
