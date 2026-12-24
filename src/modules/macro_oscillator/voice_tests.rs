use super::*;

fn block(model: usize, gate: Gate) -> Block {
    Block {
        model,
        note: 57.0,
        harmonics: 0.5,
        harmonics_target: 0.5,
        timbre: 0.5,
        morph: 0.5,
        gate,
        decay: 0.5,
        trigger: false,
        untriggered: true,
        trigger_held: false,
        key: 0,
        scale: 0,
    }
}

/// A self-enveloped engine leaves a ping's gate open but is still
/// gated by a patched level; every other engine meets the gate as is.
#[test]
fn a_self_enveloped_engine_is_gated_only_by_a_level() {
    for rising in [false, true] {
        let ping = Gate::Ping { rising };
        assert_eq!(engine_gate(ping, true), Gate::Open);
        assert_eq!(engine_gate(ping, false), ping);
    }
    for enveloped in [false, true] {
        assert_eq!(engine_gate(Gate::Open, enveloped), Gate::Open);
        assert_eq!(
            engine_gate(Gate::Level(0.5), enveloped),
            Gate::Level(compress_level(0.5))
        );
    }
}

#[test]
fn a_level_of_zero_is_silent() {
    let mut voice = Voice::new(48_000, 0);
    let (mut audio, mut aux) = ([0.0; 12], [0.0; 12]);
    for _ in 0..200 {
        voice.render(&block(0, Gate::Level(0.0)), &mut audio, &mut aux);
        assert!(audio.iter().chain(aux.iter()).all(|s| *s == 0.0));
    }
}

#[test]
fn a_ping_sounds_then_fades() {
    let mut voice = Voice::new(48_000, 0);
    let (mut audio, mut aux) = ([0.0; 12], [0.0; 12]);
    voice.render(&block(0, Gate::Ping { rising: true }), &mut audio, &mut aux);
    let mut early = 0.0f32;
    for _ in 0..100 {
        voice.render(
            &block(0, Gate::Ping { rising: false }),
            &mut audio,
            &mut aux,
        );
        early = audio.iter().fold(early, |m, s| m.max(s.abs()));
    }
    for _ in 0..8_000 {
        voice.render(
            &block(0, Gate::Ping { rising: false }),
            &mut audio,
            &mut aux,
        );
    }
    let late = audio.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(early > 0.1, "sounds at {early}");
    assert!(late < 1e-3, "fades to {late}");
}

fn peak(voice: &mut Voice, gate: Gate) -> f32 {
    let (mut audio, mut aux) = ([0.0; 12], [0.0; 12]);
    voice.render(&block(0, gate), &mut audio, &mut aux);
    audio.iter().fold(0.0f32, |m, s| m.max(s.abs()))
}

/// The RMS of `blocks` blocks of 12 (eight is 2 ms).
fn rms(voice: &mut Voice, gate: Gate, blocks: usize) -> f32 {
    let (mut audio, mut aux) = ([0.0; 12], [0.0; 12]);
    let mut sum = 0.0;
    for _ in 0..blocks {
        voice.render(&block(0, gate), &mut audio, &mut aux);
        sum += audio.iter().map(|s| s * s).sum::<f32>();
    }
    (sum / (12 * blocks) as f32).sqrt()
}

/// A struck string shapes its own decay, so the low-pass gate leaves it
/// be: pinged, it plays exactly as with the gate open. An oscillator is
/// gated.
#[test]
fn the_gate_leaves_an_enveloped_model_be() {
    let string = super::super::engines::MODELS
        .iter()
        .position(|m| *m == "string")
        .unwrap();
    let play = |model: usize, ping: bool| {
        let mut voice = Voice::new(48_000, 0);
        let (mut audio, mut aux) = ([0.0f32; 12], [0.0f32; 12]);
        let mut out = Vec::new();
        for i in 0..4_000 {
            let gate = if ping {
                Gate::Ping { rising: i == 0 }
            } else {
                Gate::Open
            };
            let mut b = block(model, gate);
            b.trigger = i == 0;
            b.untriggered = false;
            voice.render(&b, &mut audio, &mut aux);
            out.extend_from_slice(&audio);
        }
        out
    };
    let struck = play(string, true);
    assert!(struck.iter().any(|s| s.abs() > 0.01), "the string sounds");
    assert!(struck == play(string, false));
    assert!(play(0, true) != play(0, false));
}

#[test]
fn patching_a_trigger_fades_rather_than_cuts() {
    let mut voice = Voice::new(48_000, 0);
    rms(&mut voice, Gate::Open, 400);
    let open = rms(&mut voice, Gate::Open, 8);
    // Patched: the sound decays from where it was, not from silence.
    let ping = Gate::Ping { rising: false };
    let first = rms(&mut voice, ping, 8);
    assert!(first > 0.5 * open, "{first} after {open}");
    rms(&mut voice, ping, 2_000);
    // Unpatched: the ungated sound fades in over a few milliseconds.
    let first = rms(&mut voice, Gate::Open, 8);
    assert!(first < 0.6 * open, "{first} straight after unpatching");
    rms(&mut voice, Gate::Open, 40);
    let back = rms(&mut voice, Gate::Open, 8);
    assert!(back > 0.8 * open, "{back}, open {open}");
}

#[test]
fn an_unpatched_voice_is_the_engine_untouched() {
    // With the gate bypassed, the voice passes the engine's output
    // through exactly, block after block: none of the gate leaks in.
    let mut voice = Voice::new(48_000, 0);
    let mut engines = Engines::new(48_000);
    let (mut audio, mut aux) = ([0.0; 12], [0.0; 12]);
    let (mut out, mut side) = ([0.0; 12], [0.0; 12]);
    let b = block(0, Gate::Open);
    for _ in 0..200 {
        voice.render(&b, &mut audio, &mut aux);
        let p = EngineParameters {
            note: b.note,
            sample_period: 1.0 / 48_000.0,
            harmonics: b.harmonics,
            harmonics_target: b.harmonics_target,
            timbre: b.timbre,
            morph: b.morph,
            accent: 0.8,
            trigger: false,
            untriggered: true,
            trigger_held: false,
            key: 0,
            scale: 0,
        };
        engines.render(0, &p, &mut out, &mut side);
        assert_eq!(audio, out);
        assert_eq!(aux, side);
    }
}

#[test]
fn a_level_that_is_not_a_number_does_not_stick() {
    let mut voice = Voice::new(48_000, 0);
    peak(&mut voice, Gate::Level(f32::NAN));
    peak(&mut voice, Gate::Level(f32::INFINITY));
    let mut loud = 0.0f32;
    for _ in 0..400 {
        let p = peak(&mut voice, Gate::Level(1.0));
        assert!(p.is_finite());
        loud = loud.max(p);
    }
    assert!(loud > 0.1, "recovers to {loud}");
}

#[test]
fn trigger_edges_need_the_signal_to_fall_back() {
    let mut voice = Voice::new(48_000, 0);
    let edges: Vec<bool> = [0.0, 1.0, 1.0, 0.2, 1.0, 0.0, 1.0]
        .iter()
        .map(|v| voice.trigger_edge(*v))
        .collect();
    assert_eq!(edges, [false, true, false, false, false, false, true]);
}
