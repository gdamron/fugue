//! A development instance rebuilt in place by an edit that leaves some of
//! its inner modules as they were takes those over as it installs, as
//! cleanly as any install (see `catalog`): the take-over allocates, frees
//! and locks nothing, the modules it built in their place leave with the
//! old instance on the retire ring, and the blocks after it stay clean, a
//! write to the kept modules and a new note included. Playing or resting.

use super::catalog_voices::clean_block;
use super::*;
use crate::alloc_counter::allocator_events;
use crate::invention::development::rest::RestingScope;

/// The pad voice, as declared.
const PAD: &str = "pad_voice";

/// The pad voice with one more inner module, an lfo wired to nothing: an
/// edit of the pad's definition that changes nothing heard.
const SPARE: &str = "spare_pad_voice";

/// The pad voice through an inner mixer, at full and at half level: an
/// edit between them changes the mixer, which takes over the one it
/// replaces.
const MIXED: &str = "mixed_pad_voice";
const QUIET: &str = "quiet_pad_voice";

/// The pad voice through an inner mixer at `master`.
fn mixed(pad: &serde_json::Value, master: f64) -> serde_json::Value {
    let mut mixed = pad.clone();
    mixed["modules"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "id": "out", "type": "mixer",
            "config": { "channel_count": 1, "levels": [1.0], "master": master }
        }));
    mixed["connections"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "from": "vca", "from_port": "audio", "to": "out", "to_port": "audio.0"
        }));
    mixed["outputs"] = serde_json::json!([
        { "name": "audio", "from": "out", "from_port": "audio_left" }
    ]);
    mixed
}

/// A rig declaring the pad voice and its edits, beside a dac.
fn rig() -> Rig {
    let pad: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/voices/pad_voice.json"
    ))
    .unwrap();
    let mut spare = pad.clone();
    spare["modules"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "id": "spare", "type": "lfo", "config": { "rate": 2.0 }
        }));
    let rig = serde_json::json!({
        "version": "1.0.0",
        "developments": [
            { "name": PAD, "definition": pad },
            { "name": SPARE, "definition": spare },
            { "name": MIXED, "definition": mixed(&pad, 1.0) },
            { "name": QUIET, "definition": mixed(&pad, 0.5) }
        ],
        "modules": [{ "id": "dac", "type": "dac", "config": { "soft_clip": false } }],
        "connections": []
    });
    Rig::new(&rig.to_string())
}

/// A rig playing `module_type` as `pad` into the dac, one note held.
fn playing(module_type: &str) -> Rig {
    let mut rig = rig();
    rig.render(1);
    let built = rig.build("pad", module_type, serde_json::json!({}));
    rig.live
        .edit(|change| {
            change.upsert("pad", built);
            change.connect(edge("pad", "audio", "dac", "audio"))
        })
        .unwrap();
    rig.render(2);
    rig.live.write_input("pad", "frequency", 220.0).unwrap();
    rig.live.write_input("pad", "gate", 1.0).unwrap();
    rig.render(100);
    rig
}

/// Rebuilds `pad` as `module_type` keeping what the edit left of it, and
/// installs it: clean, kept and not carried. Returns the blocks after it
/// clean.
fn keep(rig: &mut Rig, module_type: &str) -> Result<(), String> {
    let peak = |block: Vec<f32>| block.iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
    let before = peak(rig.render(1));
    let built = rig.build("pad", module_type, serde_json::json!({}));
    let committed = rig
        .live
        .edit(|change| {
            change.upsert_kept("pad", built);
            Ok(())
        })
        .unwrap();
    if !committed.carried.is_empty() {
        return Err(format!("carried: {:?}", committed.carried));
    }
    let ((), allocs, frees) = allocator_events(|| rig.graph.ensure_process_order());
    if (allocs, frees) != (0, 0) {
        return Err(format!("keeping made {allocs} allocations, {frees} frees"));
    }
    // The note plays on: a fresh instance would start it again from silence.
    let after = peak(rig.render(1));
    if after < 0.5 * before {
        return Err(format!("the note fell from {before} to {after}"));
    }
    for block in 0..4 {
        clean_block(rig, &format!("block {block}"))?;
    }
    let surface = rig.live.control_surfaces.lock().unwrap()["pad"].clone();
    surface.set_control("release", 2.0.into())?;
    clean_block(rig, "a write to a kept module")?;
    // The write reached the kept envelope, and reads back from it.
    if surface.get_control("release")? != 2.0.into() {
        return Err("the write does not read back".to_string());
    }
    rig.live.write_input("pad", "gate", 0.0).unwrap();
    clean_block(rig, "note off")?;
    rig.live.write_input("pad", "frequency", 330.0).unwrap();
    rig.live.write_input("pad", "gate", 1.0).unwrap();
    clean_block(rig, "a new note")?;
    // The old instance, with the modules built in place of those kept, is
    // freed here.
    rig.live.reclaim();
    Ok(())
}

#[test]
fn keeping_inner_modules_keeps_the_audio_thread_clean() {
    for resting in [false, true] {
        let _on = RestingScope::enter(resting);
        let mut rig = playing(PAD);
        keep(&mut rig, SPARE).unwrap_or_else(|why| panic!("resting {resting}: {why}"));
        keep(&mut rig, PAD).unwrap_or_else(|why| panic!("resting {resting}, back: {why}"));
    }
}

#[test]
fn a_changed_inner_mixer_takes_over_cleanly() {
    for resting in [false, true] {
        let _on = RestingScope::enter(resting);
        let mut rig = playing(MIXED);
        keep(&mut rig, QUIET).unwrap_or_else(|why| panic!("resting {resting}: {why}"));
        keep(&mut rig, MIXED).unwrap_or_else(|why| panic!("resting {resting}, back: {why}"));
    }
}

#[test]
fn a_resting_instance_catches_up_and_keeps_its_modules_clean() {
    let _on = RestingScope::enter(true);
    let mut rig = playing(PAD);
    rig.live.write_input("pad", "gate", 0.0).unwrap();
    let mut block = 0;
    while rig.graph.modules["pad"].module().resting_instances() == 0 && block < 20_000 {
        rig.render(1);
        block += 1;
    }
    assert!(
        rig.graph.modules["pad"].module().resting_instances() > 0,
        "the pad rests"
    );
    keep(&mut rig, SPARE).unwrap();
}
