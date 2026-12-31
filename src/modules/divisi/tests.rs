//! Divisi allocation tests.

use super::*;

mod chords;

fn strike(divisi: &mut Divisi, frequency: f32, velocity: f32, on: usize, off: usize) {
    divisi.set_input("frequency", frequency).unwrap();
    divisi.set_input("velocity", velocity).unwrap();
    divisi.set_input("gate", 1.0).unwrap();
    for _ in 0..on {
        divisi.process(1);
    }
    divisi.set_input("gate", 0.0).unwrap();
    for _ in 0..off {
        divisi.process(1);
    }
}

#[test]
fn allocates_round_robin_and_latches() {
    let mut divisi = Divisi::new(3);
    strike(&mut divisi, 220.0, 0.5, 4, 2);
    strike(&mut divisi, 330.0, 0.7, 4, 2);

    // Voice 1 keeps its latched pitch/level after its gate ended.
    assert_eq!(divisi.get_output("frequency.0").unwrap(), 220.0);
    assert_eq!(divisi.get_output("velocity.0").unwrap(), 0.5);
    assert_eq!(divisi.get_output("gate.0").unwrap(), 0.0);
    // Voice 2 got the second note.
    assert_eq!(divisi.get_output("frequency.1").unwrap(), 330.0);
    assert_eq!(divisi.get_output("velocity.1").unwrap(), 0.7);
    // Voice 3 untouched.
    assert_eq!(divisi.get_output("frequency.2").unwrap(), 0.0);
}

#[test]
fn gate_routes_to_current_voice() {
    let mut divisi = Divisi::new(2);
    divisi.set_input("frequency", 220.0).unwrap();
    divisi.set_input("gate", 1.0).unwrap();
    divisi.process(1);
    assert_eq!(divisi.get_output("gate.0").unwrap(), 1.0);
    assert_eq!(divisi.get_output("gate.1").unwrap(), 0.0);

    divisi.set_input("gate", 0.0).unwrap();
    divisi.process(1);
    assert_eq!(divisi.get_output("gate.0").unwrap(), 0.0);
}

#[test]
fn steal_oldest_wraps_round_the_pool() {
    let mut divisi = Divisi::new(2);
    // Three notes through a pool of two: the third wraps onto voice 0.
    strike(&mut divisi, 100.0, 1.0, 2, 1);
    strike(&mut divisi, 200.0, 1.0, 2, 1);
    strike(&mut divisi, 300.0, 1.0, 2, 1);
    // The third note wrapped onto the first voice.
    assert_eq!(divisi.get_output("frequency.0").unwrap(), 300.0);
    assert_eq!(divisi.get_output("frequency.1").unwrap(), 200.0);

    // Voice 1 is next. Each strike below ends in its own gate-off, so the
    // voice a later strike claims has always been gated off already.
    divisi.set_input("frequency", 400.0).unwrap();
    divisi.set_input("gate", 1.0).unwrap();
    divisi.process(1); // voice 1, gate high
    assert_eq!(divisi.get_output("gate.1").unwrap(), 1.0);
    divisi.set_input("gate", 0.0).unwrap();
    divisi.process(1);
    divisi.set_input("frequency", 500.0).unwrap();
    divisi.set_input("gate", 1.0).unwrap();
    divisi.process(1); // voice 0 again
    divisi.set_input("gate", 0.0).unwrap();
    divisi.process(1);
    divisi.set_input("gate", 1.0).unwrap();
    divisi.process(1); // voice 1
    divisi.set_input("gate", 0.0).unwrap();
    divisi.process(1);
    divisi.set_input("gate", 1.0).unwrap();
    // This strike lands on voice 0, gated off already: a plain rise.
    divisi.process(1);
    assert_eq!(divisi.get_output("gate.0").unwrap(), 1.0);
}

#[test]
fn restriking_a_voice_retriggers_through_the_gates_own_fall() {
    let mut divisi = Divisi::new(1);
    divisi.set_input("frequency", 220.0).unwrap();
    divisi.set_input("gate", 1.0).unwrap();
    divisi.process(1);
    assert_eq!(divisi.get_output("gate.0").unwrap(), 1.0);

    // Re-strike the single voice: the pool wraps onto it, but its gate was
    // already gated off at the note-off, so nothing is stolen mid-gate and
    // the only low sample is the input gate's own.
    divisi.set_input("gate", 0.0).unwrap();
    divisi.process(1);
    assert_eq!(divisi.get_output("gate.0").unwrap(), 0.0, "the fall");
    assert_eq!(divisi.gate_state[0], 0.0, "nothing is still gated");
    divisi.set_input("gate", 1.0).unwrap();
    divisi.process(1);
    assert_eq!(divisi.get_output("gate.0").unwrap(), 1.0, "the rise");
    assert_eq!(divisi.get_output("frequency.0").unwrap(), 220.0);
}

#[test]
fn outputs_count_from_zero_and_the_old_names_are_gone() {
    let divisi = Divisi::new(2);
    assert_eq!(
        divisi.outputs(),
        [
            "frequency.0",
            "frequency.1",
            "gate.0",
            "gate.1",
            "velocity.0",
            "velocity.1"
        ]
    );
    for old in ["frequency1", "gate2", "velocity1", "gate.2"] {
        assert!(divisi.get_output(old).is_err(), "{old}");
    }
}

#[test]
fn rejects_out_of_range_voices_config() {
    let factory = DivisiFactory;
    assert!(factory
        .build(48_000, &serde_json::json!({ "voice_count": 0 }))
        .is_err());
    assert!(factory
        .build(48_000, &serde_json::json!({ "voice_count": 99 }))
        .is_err());
    assert!(factory
        .build(48_000, &serde_json::json!({ "steal": "newest" }))
        .is_err());
}

/// FNV-1a over the bits of every output sample of a long, repeating-pitch
/// note stream, for every pool size that matters. Built through the factory
/// so the config path is part of what is compared.
fn recorded_hash(config: &serde_json::Value) -> u64 {
    const PITCHES: [f32; 6] = [220.0, 261.625_55, 261.625_55, 329.627_56, 440.0, 261.7];
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut mix = |value: f32| {
        for byte in value.to_bits().to_le_bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as u32
    };
    for voices in [1, 2, 3, 5, 16] {
        let mut config = config.clone();
        config["voice_count"] = serde_json::json!(voices);
        let mut built = DivisiFactory.build(48_000, &config).unwrap();
        let module = built.module.module_mut();
        let outputs = module.outputs().len();
        let (mut frequency, mut velocity, mut gate) = (PITCHES[0], 1.0_f32, false);
        for block in 0..300 {
            let frames = [1, 7, 64, 33, 2, 50][block % 6].min(MAX_BLOCK);
            for i in 0..frames {
                if next() % 5 == 0 {
                    gate = !gate;
                    if gate {
                        frequency = PITCHES[next() as usize % PITCHES.len()];
                        velocity = (next() % 1000) as f32 / 1000.0;
                    }
                }
                if next() % 31 == 0 {
                    // A held note's pitch moves under it; the voice keeps
                    // what it latched.
                    frequency = PITCHES[next() as usize % PITCHES.len()];
                }
                module.input_block_mut(0)[i] = frequency;
                module.input_block_mut(1)[i] = if gate { 1.0 } else { 0.0 };
                module.input_block_mut(2)[i] = velocity;
            }
            module.process(frames);
            for index in 0..outputs {
                for sample in &module.output_block(index)[..frames] {
                    mix(*sample);
                }
            }
        }
    }
    hash
}

#[test]
fn the_default_path_is_sample_identical_to_the_original_allocator() {
    // Recorded from the allocator as it was before `reuse_pitch` existed.
    const ORIGINAL: u64 = 1_659_024_394_392_871_988;
    for config in [
        serde_json::json!({}),
        serde_json::json!({ "reuse_pitch": false }),
        serde_json::json!({ "reuse_pitch": null }),
    ] {
        assert_eq!(recorded_hash(&config), ORIGINAL, "{config}");
    }
}

// ---- reuse_pitch ----

/// `cents` above `frequency`.
fn cents_above(frequency: f32, cents: f32) -> f32 {
    frequency * (cents / 1200.0).exp2()
}

const C4: f32 = 261.625_55;
const E4: f32 = 329.627_56;
const G4: f32 = 391.995_44;
const A4: f32 = 440.0;

fn reusing(voices: usize) -> Divisi {
    Divisi::new(voices).with_pitch_reuse(true)
}

/// Strikes one note (a high sample, then a low one) and returns the voice
/// whose gate rose.
fn struck_voice(divisi: &mut Divisi, frequency: f32, velocity: f32) -> usize {
    divisi.set_input("frequency", frequency).unwrap();
    divisi.set_input("velocity", velocity).unwrap();
    divisi.set_input("gate", 1.0).unwrap();
    divisi.process(1);
    let risen: Vec<usize> = (0..divisi.voices)
        .filter(|v| divisi.get_output(&format!("gate.{v}")).unwrap() > 0.5)
        .collect();
    divisi.set_input("gate", 0.0).unwrap();
    divisi.process(1);
    assert_eq!(risen.len(), 1, "one voice takes each note: {risen:?}");
    risen[0]
}

fn voices_of(divisi: &mut Divisi, notes: &[f32]) -> Vec<usize> {
    notes
        .iter()
        .map(|&frequency| struck_voice(divisi, frequency, 1.0))
        .collect()
}

#[test]
fn a_repeated_pitch_returns_to_its_voice() {
    assert_eq!(voices_of(&mut reusing(4), &[C4, E4, C4]), [0, 1, 0]);
}

#[test]
fn a_new_pitch_takes_the_voice_struck_longest_ago_never_one_just_reused() {
    let notes = [C4, E4, C4, G4, A4];
    assert_eq!(voices_of(&mut reusing(3), &notes), [0, 1, 0, 2, 1]);
}

#[test]
fn a_pitch_more_than_a_cent_away_is_a_new_note() {
    let mut divisi = reusing(4);
    assert_eq!(voices_of(&mut divisi, &[C4, cents_above(C4, 5.0)]), [0, 1]);
    // Below a held pitch counts the same as above it.
    let mut divisi = reusing(4);
    assert_eq!(voices_of(&mut divisi, &[cents_above(C4, 5.0), C4]), [0, 1]);
    // Within a cent of a voice's pitch, above or below, is the same note.
    let mut divisi = reusing(4);
    let near = [C4, cents_above(C4, 0.5), C4, cents_above(C4, -0.5), E4];
    assert_eq!(voices_of(&mut divisi, &near), [0, 0, 0, 0, 1]);
}

#[test]
fn with_two_voices_in_range_the_most_recently_struck_takes_the_note() {
    // Voices 0 and 1 hold pitches 1.5 cents apart; a note between them is
    // within a cent of both.
    let (low, high) = (C4, cents_above(C4, 1.5));
    let between = cents_above(C4, 0.75);
    let mut divisi = reusing(4);
    assert_eq!(voices_of(&mut divisi, &[low, high, between]), [0, 1, 1]);
    // Striking the low pitch again makes voice 0 the most recent.
    let mut divisi = reusing(4);
    assert_eq!(
        voices_of(&mut divisi, &[low, high, low, between]),
        [0, 1, 0, 0]
    );
}

#[test]
fn a_voice_never_struck_holds_no_pitch() {
    // Neither a zero frequency nor an unwired one matches a voice that has
    // held nothing: the notes take voices in order.
    assert_eq!(voices_of(&mut reusing(3), &[0.0, 0.0, 0.0]), [0, 1, 2]);
    assert_eq!(voices_of(&mut reusing(2), &[-5.0, -5.0]), [0, 1]);
}

#[test]
fn a_reused_voice_sees_the_gate_fall_and_rise_with_the_new_velocity() {
    let mut divisi = reusing(2);
    let mut frequency = [C4; 6];
    frequency[4] = cents_above(C4, 0.4);
    frequency[5] = frequency[4];
    let gate = [1.0, 1.0, 0.0, 0.0, 1.0, 1.0];
    let velocity = [0.4, 0.4, 0.4, 0.4, 0.9, 0.9];
    divisi.input_block_mut(0)[..6].copy_from_slice(&frequency);
    divisi.input_block_mut(1)[..6].copy_from_slice(&gate);
    divisi.input_block_mut(2)[..6].copy_from_slice(&velocity);
    divisi.process(6);
    let output = |name: &str| {
        let index = divisi.outputs().iter().position(|n| *n == name).unwrap();
        divisi.output_block(index)[..6].to_vec()
    };
    assert_eq!(output("gate.0"), [1.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
    assert_eq!(output("velocity.0"), [0.4, 0.4, 0.4, 0.4, 0.9, 0.9]);
    // The voice latched the reused note's own pitch.
    assert_eq!(
        output("frequency.0"),
        [C4, C4, C4, C4, frequency[4], frequency[4]]
    );
    // The other voice saw nothing.
    assert_eq!(output("gate.1"), [0.0; 6]);
}

#[test]
fn the_falling_edge_releases_the_voice_just_struck_when_it_was_reused() {
    let mut divisi = reusing(3);
    voices_of(&mut divisi, &[C4, E4]);
    divisi.set_input("frequency", C4).unwrap();
    divisi.set_input("gate", 1.0).unwrap();
    divisi.process(1);
    divisi.set_input("gate", 0.0).unwrap();
    divisi.process(1);
    assert_eq!(divisi.get_output("gate.0").unwrap(), 0.0);
    assert_eq!(divisi.get_output("gate.1").unwrap(), 0.0);
}

#[test]
fn without_reuse_a_repeated_pitch_still_takes_the_next_voice() {
    let mut divisi = Divisi::new(4);
    assert_eq!(
        voices_of(&mut divisi, &[C4, E4, C4, C4, C4]),
        [0, 1, 2, 3, 0]
    );
}

fn build_reading(config: serde_json::Value) -> Result<ModuleBuildResult, String> {
    DivisiFactory
        .build(48_000, &config)
        .map_err(|error| error.to_string())
}

#[test]
fn reuse_pitch_reads_true_false_and_null_and_refuses_anything_else() {
    for config in [
        serde_json::json!({}),
        serde_json::json!({ "reuse_pitch": null }),
        serde_json::json!({ "reuse_pitch": false }),
        serde_json::json!({ "reuse_pitch": true }),
    ] {
        assert!(build_reading(config.clone()).is_ok(), "{config}");
    }
    for value in [
        serde_json::json!("true"),
        serde_json::json!(1),
        serde_json::json!(0),
        serde_json::json!([]),
    ] {
        let error = build_reading(serde_json::json!({ "reuse_pitch": value }))
            .err()
            .expect("refused");
        assert!(
            error.starts_with("divisi config 'reuse_pitch' expects true or false, got "),
            "{error}"
        );
    }
}

#[test]
fn reuse_pitch_changes_what_a_built_module_does() {
    let notes = [C4, E4, C4];
    let play = |config: serde_json::Value| {
        let mut built = DivisiFactory.build(48_000, &config).unwrap();
        let module = built.module.module_mut();
        let mut voices = Vec::new();
        for frequency in notes {
            module.input_block_mut(0)[..2].fill(frequency);
            module.input_block_mut(2)[..2].fill(1.0);
            module.input_block_mut(1)[..2].copy_from_slice(&[1.0, 0.0]);
            module.process(2);
            let gates = 4..8; // gate.0..gate.3 follow frequency.0..3
            let voice = gates
                .clone()
                .position(|index| module.output_block(index)[0] > 0.5);
            voices.push(voice.unwrap());
        }
        voices
    };
    assert_eq!(play(serde_json::json!({ "voice_count": 4 })), [0, 1, 2]);
    let reuse = serde_json::json!({ "voice_count": 4, "reuse_pitch": true });
    assert_eq!(play(reuse), [0, 1, 0]);
}
