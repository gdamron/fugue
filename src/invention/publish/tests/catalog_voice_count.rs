//! A development instance playing voices whose count a change alone grows
//! or shrinks takes over the voices sounding as it installs, as cleanly as
//! any install (see `catalog`): the take-over allocates, frees and locks
//! nothing, the fresh voices it does not use leave with the old instance on
//! the retire ring, and the blocks after it, a note on a voice it added
//! included, stay clean. Resting on, a resting instance catches up first,
//! and the voices it adds join resting, both clean too.

use super::catalog_voices::{clean_block, pad_rig, VOICED};
use super::*;
use crate::alloc_counter::allocator_events;
use crate::invention::development::rest::RestingScope;

/// A rig playing the pad voice as `pad` at `count` voices into the dac,
/// with notes struck on several voices and the last still held.
pub(super) fn playing(count: usize) -> Rig {
    let mut rig = pad_rig();
    rig.render(1);
    let built = rig.build("pad", VOICED, serde_json::json!({ "voice_count": count }));
    rig.live
        .edit(|change| {
            change.upsert("pad", built);
            change.connect(edge("pad", "audio", "dac", "audio"))
        })
        .unwrap();
    rig.render(2);
    for (frequency, gate) in [(220.0, 1.0), (220.0, 0.0), (330.0, 1.0), (330.0, 0.0)]
        .into_iter()
        .chain([(440.0, 1.0)])
    {
        rig.live.write_input("pad", "frequency", frequency).unwrap();
        rig.live.write_input("pad", "gate", gate).unwrap();
        rig.render(2);
    }
    rig
}

/// Changes `pad` to `count` voices taking over the running instance, and
/// installs it: clean, and carried. Returns the blocks after it clean.
fn take_over(rig: &mut Rig, count: usize) -> Result<(), String> {
    let built = rig.build("pad", VOICED, serde_json::json!({ "voice_count": count }));
    let committed = rig
        .live
        .edit(|change| {
            change.upsert_carried("pad", built);
            Ok(())
        })
        .unwrap();
    if committed.carried != ["pad"] {
        return Err(format!(
            "{count} voices: not carried: {:?}",
            committed.carried
        ));
    }
    let ((), allocs, frees) = allocator_events(|| rig.graph.ensure_process_order());
    if (allocs, frees) != (0, 0) {
        return Err(format!(
            "{count} voices: taking over made {allocs} allocations, {frees} frees"
        ));
    }
    for block in 0..4 {
        clean_block(rig, &format!("{count} voices, block {block}"))?;
    }
    // Notes reach every voice, the added ones included.
    for (n, frequency) in (0..count).map(|n| (n, 110.0 + 10.0 * n as f32)) {
        rig.live.write_input("pad", "frequency", frequency).unwrap();
        rig.live.write_input("pad", "gate", 1.0).unwrap();
        clean_block(rig, &format!("{count} voices, note {n} on"))?;
        rig.live.write_input("pad", "gate", 0.0).unwrap();
        clean_block(rig, &format!("{count} voices, note {n} off"))?;
    }
    // The old instance, with the fresh voices it took, is freed here.
    rig.live.reclaim();
    Ok(())
}

#[test]
fn taking_over_voices_keeps_the_audio_thread_clean() {
    for resting in [false, true] {
        let _on = RestingScope::enter(resting);
        let mut rig = playing(8);
        take_over(&mut rig, 16).unwrap_or_else(|why| panic!("resting {resting}: {why}"));
        take_over(&mut rig, 4).unwrap_or_else(|why| panic!("resting {resting}: {why}"));
    }
}

#[test]
fn a_resting_instance_catches_up_and_takes_over_clean() {
    let _on = RestingScope::enter(true);
    let mut rig = playing(8);
    rig.live.write_input("pad", "gate", 0.0).unwrap();
    // Long enough for the released voices, and the instance, to rest.
    let mut block = 0;
    while rig.graph.modules["pad"].module().resting_instances() < 8 && block < 2000 {
        rig.render(1);
        block += 1;
    }
    assert!(
        rig.graph.modules["pad"].module().resting_instances() > 0,
        "the pad's voices rest"
    );
    take_over(&mut rig, 16).unwrap();
}
