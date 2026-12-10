//! What a count change taking over a playing instance keeps of how it was
//! played: a note held through the instance's own inputs sounds on, a gate
//! unpatched as it changes still lets its note go, and changes made back
//! to back, a shrink then a grow before a block plays, still take over and
//! sound on.

use super::catalog_voice_count::playing;
use super::catalog_voices::VOICED;
use super::*;

/// Blocks rendered after the change: half a second at 48 kHz.
const AFTER: usize = 375;

/// The level of the last tenth of `out`.
fn tail_level(out: &[f32]) -> f32 {
    let tail = &out[out.len() - out.len() / 10..];
    (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt()
}

/// Changes `pad` to `count` voices taking over the running instance, and
/// returns which modules were carried.
fn resize(rig: &mut Rig, count: usize) -> Vec<String> {
    let built = rig.build("pad", VOICED, serde_json::json!({ "voice_count": count }));
    let committed = rig
        .live
        .edit(|change| {
            change.upsert_carried("pad", built);
            Ok(())
        })
        .unwrap();
    committed.carried
}

#[test]
fn a_note_held_through_an_input_sounds_on_through_a_grow() {
    // The last note `playing` strikes is still held, its gate high.
    let mut reference = playing(8);
    let heard = tail_level(&reference.render(AFTER));
    assert!(heard > 1e-3, "the held note sounds: {heard}");

    let mut grown = playing(8);
    assert_eq!(resize(&mut grown, 16), ["pad"]);
    let level = tail_level(&grown.render(AFTER));
    assert!(
        (level - heard).abs() <= heard * 0.05,
        "held on through the grow: {level} against {heard} ungrown"
    );
}

#[test]
fn a_shrink_then_a_grow_before_a_block_take_over_and_sound_on() {
    let mut reference = playing(8);
    let ungrown = reference.render(AFTER);
    let heard = tail_level(&ungrown);

    let mut rig = playing(8);
    assert_eq!(resize(&mut rig, 4), ["pad"]);
    assert_eq!(resize(&mut rig, 8), ["pad"]);
    let out = rig.render(AFTER);
    let level = tail_level(&out);
    assert!(
        (level - heard).abs() <= heard * 0.05,
        "the held note sounds on: {level} against {heard}"
    );
    // No click: no step larger than the music itself takes, give or take.
    let largest = |out: &[f32]| {
        out.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max)
    };
    let (step, ungrown_step) = (largest(&out), largest(&ungrown));
    assert!(
        step <= ungrown_step * 1.5 + 1e-3,
        "no click: largest step {step} against {ungrown_step} unchanged"
    );
}

/// A pad at 8 voices whose gate a slow square holds high, unpatched a
/// block before it changes to `count` voices (if any): the half second
/// after.
fn unpatched(count: Option<usize>) -> Vec<f32> {
    let mut rig = playing(8);
    rig.live.write_input("pad", "gate", 0.0).unwrap();
    rig.render(400);
    let square = rig.build(
        "held",
        "oscillator",
        serde_json::json!({ "waveform": "square", "frequency": 0.01 }),
    );
    let gate = edge("held", "audio", "pad", "gate");
    rig.live
        .edit(|change| {
            change.upsert("held", square);
            change.connect(gate.clone())
        })
        .unwrap();
    rig.render(20);
    rig.live
        .edit(|change| {
            change.disconnect(gate);
            Ok(())
        })
        .unwrap();
    // Part of the way through the input's glide to rest.
    rig.render(1);
    if let Some(count) = count {
        assert_eq!(resize(&mut rig, count), ["pad"]);
    }
    rig.render(AFTER)
}

#[test]
fn a_gate_unpatched_as_the_count_changes_still_lets_its_note_go() {
    let released = tail_level(&unpatched(None));
    let grown = tail_level(&unpatched(Some(16)));
    assert!(
        (grown - released).abs() <= released.max(1e-4) * 0.1,
        "the note lets go: {grown} grown against {released} ungrown"
    );
}
