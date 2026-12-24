//! The synthesis engines the `model` control chooses between.

mod additive;
mod chord_bank;
mod chord_waves;
mod chords;
mod drums;
mod dust;
mod filters;
mod fm;
mod grain_formant;
mod limiter;
mod modal;
mod noise;
mod six_op;
mod speech;
mod string;
mod tables;
#[cfg(test)]
pub(super) mod testing;
mod virtual_analog;
mod wave_shapes;
mod waveshaping;
mod wavetable;
mod wavetables;

pub(crate) use self::tables::TABLES as SHAPER_TABLES;
pub(crate) use self::wavetables::TABLES as WAVETABLES;

use self::additive::AdditiveEngine;
use self::chords::ChordsEngine;
use self::drums::{BassDrumEngine, HiHatEngine, SnareDrumEngine};
use self::fm::FmEngine;
use self::grain_formant::GrainFormantEngine;
use self::limiter::Limiter;
use self::modal::ModalEngine;
use self::noise::{FilteredNoiseEngine, ParticleNoiseEngine};
use self::six_op::SixOpEngine;
use self::speech::SpeechEngine;
use self::string::StringEngine;
use self::virtual_analog::VirtualAnalogEngine;
use self::waveshaping::WaveshapingEngine;
use self::wavetable::WavetableEngine;
use super::engine::{EngineBlock, EngineParameters};

/// An engine, one for each model.
#[derive(Clone, Copy)]
enum Engine {
    VirtualAnalog,
    Waveshaping,
    Fm,
    GrainFormant,
    Additive,
    Chords,
    Speech,
    Wavetable,
    SixOpFm,
    String,
    Modal,
    BassDrum,
    SnareDrum,
    HiHat,
    FilteredNoise,
    ParticleNoise,
}

/// What brings one output of an engine to about the other models' loudness.
#[derive(Clone, Copy)]
enum Level {
    /// A gain.
    Gain(f32),
    /// A gain into a limiter, for an engine whose loudness swings widely
    /// with its settings.
    Limited(f32),
}

/// One position of the `model` control.
struct Model {
    name: &'static str,
    engine: Engine,
    audio: Level,
    aux: Level,
    /// Whether the engine shapes its own sound over time when struck by a
    /// trigger (a string, a body, a drum), so the low-pass gate leaves it be.
    enveloped: bool,
}

impl Model {
    /// A model the low-pass gate shapes.
    const fn gated(name: &'static str, engine: Engine, audio: Level, aux: Level) -> Self {
        Self {
            name,
            engine,
            audio,
            aux,
            enveloped: false,
        }
    }

    /// A model that shapes its own sound when struck.
    const fn enveloped(name: &'static str, engine: Engine, audio: Level, aux: Level) -> Self {
        Self {
            enveloped: true,
            ..Self::gated(name, engine, audio, aux)
        }
    }
}

/// How many models there are.
pub(super) const MODEL_COUNT: usize = 16;

/// The models, in `model` position order. New ones are only ever appended,
/// so a saved position keeps meaning the same engine. The wavetables are
/// normalized, and peak below 1, when they are built.
#[rustfmt::skip]
const TABLE: &[Model; MODEL_COUNT] = {
    use Level::{Gain, Limited};
    &[
        Model::gated("virtual_analog", Engine::VirtualAnalog, Gain(0.8), Gain(0.8)),
        Model::gated("waveshaping", Engine::Waveshaping, Gain(0.7), Gain(0.6)),
        Model::gated("fm", Engine::Fm, Gain(0.6), Gain(0.6)),
        Model::gated("grain_formant", Engine::GrainFormant, Gain(0.7), Gain(0.6)),
        Model::gated("additive", Engine::Additive, Gain(0.8), Gain(0.8)),
        Model::gated("chords", Engine::Chords, Gain(0.8), Gain(0.8)),
        Model::gated("speech", Engine::Speech, Limited(2.8), Gain(0.8)),
        Model::gated("wavetable", Engine::Wavetable, Gain(1.0), Gain(1.0)),
        Model::enveloped("six_op_fm", Engine::SixOpFm, Gain(1.0), Gain(1.0)),
        Model::enveloped("string", Engine::String, Limited(1.0), Gain(0.8)),
        Model::enveloped("modal", Engine::Modal, Limited(1.0), Gain(0.8)),
        Model::enveloped("bass_drum", Engine::BassDrum, Gain(0.8), Gain(0.8)),
        Model::enveloped("snare_drum", Engine::SnareDrum, Gain(0.8), Gain(0.8)),
        Model::enveloped("hi_hat", Engine::HiHat, Gain(0.8), Gain(0.8)),
        Model::gated("filtered_noise", Engine::FilteredNoise, Limited(1.0), Limited(1.0)),
        Model::gated("particle_noise", Engine::ParticleNoise, Limited(2.0), Gain(1.0)),
    ]
};

/// The models' names, in `model` position order.
pub(super) const MODELS: &[&str] = &{
    let mut names = [""; MODEL_COUNT];
    let mut i = 0;
    while i < MODEL_COUNT {
        names[i] = TABLE[i].name;
        i += 1;
    }
    names
};

/// Whether `model` (below [`MODEL_COUNT`]) shapes its own sound over time
/// when struck, so the low-pass gate leaves it be.
pub(super) fn is_enveloped(model: usize) -> bool {
    TABLE[model].enveloped
}

/// Every engine, built up front so switching allocates nothing.
pub(super) struct Engines {
    virtual_analog: VirtualAnalogEngine,
    waveshaping: WaveshapingEngine,
    fm: FmEngine,
    grain_formant: GrainFormantEngine,
    additive: AdditiveEngine,
    chords: ChordsEngine,
    speech: SpeechEngine,
    wavetable: WavetableEngine,
    six_op: SixOpEngine,
    string: StringEngine,
    modal: ModalEngine,
    bass_drum: BassDrumEngine,
    snare_drum: SnareDrumEngine,
    hi_hat: HiHatEngine,
    filtered_noise: FilteredNoiseEngine,
    particle_noise: ParticleNoiseEngine,
    /// The `audio` and `aux` limiters of each model with a limited level.
    limiters: [[Limiter; 2]; MODEL_COUNT],
}

impl Engines {
    /// Builds every engine for `sample_rate`, and the tables they share.
    pub fn new(sample_rate: u32) -> Self {
        tables::force();
        wavetables::force();
        Self {
            virtual_analog: VirtualAnalogEngine::new(),
            waveshaping: WaveshapingEngine::new(),
            fm: FmEngine::new(sample_rate),
            grain_formant: GrainFormantEngine::new(sample_rate),
            additive: AdditiveEngine::new(),
            chords: ChordsEngine::new(),
            speech: SpeechEngine::new(sample_rate),
            wavetable: WavetableEngine::new(),
            six_op: SixOpEngine::new(),
            string: StringEngine::new(sample_rate),
            modal: ModalEngine::new(sample_rate),
            bass_drum: BassDrumEngine::new(sample_rate),
            snare_drum: SnareDrumEngine::new(sample_rate),
            hi_hat: HiHatEngine::new(sample_rate),
            filtered_noise: FilteredNoiseEngine::new(sample_rate),
            particle_noise: ParticleNoiseEngine::new(sample_rate),
            limiters: std::array::from_fn(|_| {
                [Limiter::new(sample_rate), Limiter::new(sample_rate)]
            }),
        }
    }

    /// Renders one block of engine `model` (below [`MODEL_COUNT`]) into
    /// `out` and `aux`, at its output levels. Never inlined, nor are the
    /// engines and the drums, chord voices and harmonic banks in them: each
    /// is one call a block, and compiles the same whatever is around it.
    #[inline(never)]
    pub fn render(
        &mut self,
        model: usize,
        p: &EngineParameters,
        out: &mut EngineBlock,
        aux: &mut EngineBlock,
    ) {
        let Model {
            engine,
            audio: out_level,
            aux: aux_level,
            ..
        } = TABLE[model];
        match engine {
            Engine::VirtualAnalog => self.virtual_analog.render(p, out, aux),
            Engine::Waveshaping => self.waveshaping.render(p, out, aux),
            Engine::Fm => self.fm.render(p, out, aux),
            Engine::GrainFormant => self.grain_formant.render(p, out, aux),
            Engine::Additive => self.additive.render(p, out, aux),
            Engine::Chords => self.chords.render(p, out, aux),
            Engine::Speech => self.speech.render(p, out, aux),
            Engine::Wavetable => self.wavetable.render(p, out, aux),
            Engine::SixOpFm => self.six_op.render(p, out, aux),
            Engine::String => self.string.render(p, out, aux),
            Engine::Modal => self.modal.render(p, out, aux),
            Engine::BassDrum => self.bass_drum.render(p, out, aux),
            Engine::SnareDrum => self.snare_drum.render(p, out, aux),
            Engine::HiHat => self.hi_hat.render(p, out, aux),
            Engine::FilteredNoise => self.filtered_noise.render(p, out, aux),
            Engine::ParticleNoise => self.particle_noise.render(p, out, aux),
        }
        let [out_limiter, aux_limiter] = &mut self.limiters[model];
        for (block, level, limiter) in
            [(out, out_level, out_limiter), (aux, aux_level, aux_limiter)]
        {
            match level {
                Level::Gain(gain) => block.iter_mut().for_each(|s| *s *= gain),
                Level::Limited(drive) => limiter.process(drive, block),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A struck model rings out to silence, never to subnormal numbers:
    /// a decay in `f32` sticks in them unless it is flushed.
    #[test]
    fn every_struck_model_rings_out_to_zero_not_subnormals() {
        use crate::modules::macro_oscillator::engine::ENGINE_BLOCK;
        for model in (0..MODEL_COUNT).filter(|model| is_enveloped(*model)) {
            let name = MODELS[model];
            for (note, shape) in [
                (36.0, 0.2),
                (60.0, 0.5),
                (84.0, 0.9),
                (48.0, 0.0),
                (48.0, 1.0),
            ] {
                let mut engines = Engines::new(48_000);
                let mut p = EngineParameters {
                    harmonics: 1.0 - shape,
                    harmonics_target: 1.0 - shape,
                    morph: shape,
                    ..testing::params(note, true, false)
                };
                let (mut out, mut aux) = ([0.0; ENGINE_BLOCK], [0.0; ENGINE_BLOCK]);
                // Twenty seconds: long enough for all but the most open
                // decays, which ring out through the same flushes.
                for block in 0..20 * 48_000 / ENGINE_BLOCK {
                    engines.render(model, &p, &mut out, &mut aux);
                    p.trigger = false;
                    let bad = out
                        .iter()
                        .chain(&aux)
                        .find(|v| **v != 0.0 && !v.is_normal());
                    assert!(
                        bad.is_none(),
                        "{name} at {note}/{shape}, block {block}: {bad:?}"
                    );
                }
            }
        }
    }
}
