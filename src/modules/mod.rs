//! Modular synthesis components.
//!
//! This module contains all the building blocks for creating modular synthesis setups:
//! - [`Clock`] - Timing and tempo control
//! - [`Oscillator`] / [`OscillatorType`] - Waveform generation
//! - [`Lfo`] - Low frequency oscillator for modulation
//! - [`Filter`] / [`FilterType`] - Resonant filter for subtractive synthesis
//! - [`Mixer`] - Multi-channel audio mixer
//! - [`MelodyGenerator`] - Algorithmic melody generation
//! - [`StepSequencer`] / [`Step`] - Deterministic step sequencer
//! - [`Chance`] - Random rhythms and melodies in key, with a repetition loop
//! - [`Adsr`] - Envelope generator
//! - [`Contour`] - One shaped ramp: envelope, LFO or oscillator, with four related outputs
//! - [`Vca`] - Voltage controlled amplifier
//! - [`MacroOscillator`] - One voice with a choice of synthesis models
//! - [`Resonator`] - Tuned bodies and strings that ring when struck
//! - [`StruckString`] - A felt hammer and the strings of one note it strikes
//! - [`Noise`] - White and pink noise source
//! - [`Drive`] - Saturation, distortion and bit/rate reduction
//! - [`DacModule`] - Audio output sink module
//! - [`AudioFileSink`] - Audio file recording sink module
//! - [`AudioDriver`] / [`AudioBackend`] - Audio output backends
//! - [`NullBackend`] - Device-free backend for headless hosts
//! - [`SampleSlicer`] - Indexed slice playback for loops and breakbeats
//!
//! Each module also provides a factory for self-contained construction:
//! - [`ClockFactory`], [`OscillatorFactory`], [`LfoFactory`], [`FilterFactory`], [`MixerFactory`], [`AdsrFactory`], [`VcaFactory`], [`MelodyFactory`], [`StepSequencerFactory`], [`DacFactory`]

pub mod adsr;
pub mod agent;
pub mod audio_file_sink;
pub mod cell_sequencer;
pub mod chance;
pub mod clock;
pub mod code;
pub mod contour;
pub mod control_scheduler;
pub mod curve;
pub mod dac;
pub mod delay;
pub mod divisi;
pub mod drive;
pub mod drum_map;
pub mod filter;
pub mod follower;
pub mod gain;
pub mod gain_curve;
pub mod granular;
pub(crate) mod indexed_names;
pub mod lfo;
pub mod limiter;
#[cfg(test)]
mod lock_scan_tests;
pub mod macro_oscillator;
pub mod melody;
pub mod mixer;
pub mod noise;
pub(crate) mod note_division;
pub mod oscillator;
pub mod phaser;
pub(crate) mod ports;
pub mod resonator;
pub mod reverb;
#[cfg(not(target_arch = "wasm32"))]
pub mod rtmp_sink;
pub mod sample_instrument;
pub mod sample_kit;
pub(crate) mod sample_loading;
pub mod sample_player;
pub mod sample_slicer;
pub(crate) mod seeded_stream;
pub mod step_sequencer;
pub(crate) mod stereo_tap;
pub mod struck_string;
pub mod sustain;
pub mod vca;
#[cfg(not(target_arch = "wasm32"))]
pub mod youtube_sink;

// Re-export module types
pub use adsr::Adsr;
pub use agent::AgentControls;
pub use audio_file_sink::{
    AudioFileSink, AudioFileSinkFactory, AudioFileSinkHandle, AudioFileSinkStats,
};
pub use cell_sequencer::CellSequencer;
pub use chance::Chance;
pub use clock::Clock;
pub use code::CodeControls;
pub use contour::{Contour, ContourFactory};
pub use control_scheduler::{
    ControlScheduler, ControlSchedulerControls, ScheduleEntry, ScheduleValue,
};

pub use curve::{Curve, CurveFactory};

// Deprecated type alias for backward compatibility
#[cfg(not(target_arch = "wasm32"))]
pub use dac::OUTPUT_DEVICE_ENV;
#[allow(deprecated)]
pub use dac::{
    default_sample_rate, AudioBackend, AudioDiagnostics, AudioDiagnosticsSnapshot, AudioDriver,
    DacModule, ForcedSlow, NullBackend, StreamErrorKind, FORCED_SLOW_ENV,
};
pub use delay::{Delay, DelayFactory};
pub use filter::{Filter, FilterType};
pub use follower::{Follower, FollowerFactory};
pub use gain::{Gain, GainFactory};
pub use gain_curve::{GainCurve, GainCurveFactory};
pub use granular::{Granular, GranularFactory};
pub use lfo::Lfo;
pub use limiter::{Limiter, LimiterFactory};
pub use macro_oscillator::{MacroOscillator, MacroOscillatorFactory};
pub use melody::MelodyGenerator;
pub use phaser::{Phaser, PhaserFactory};

pub use drive::{Drive, DriveFactory};
pub use mixer::Mixer;
pub use noise::{Noise, NoiseFactory};
pub use oscillator::{Oscillator, OscillatorType};
pub use resonator::{Resonator, ResonatorFactory};
pub use reverb::Reverb;
#[cfg(not(target_arch = "wasm32"))]
pub use rtmp_sink::{RtmpSink, RtmpSinkConfig, RtmpSinkHandle, RtmpSinkStats};
pub use sample_instrument::SampleInstrument;
pub use sample_kit::SampleKit;
pub use sample_player::SamplePlayer;
pub use sample_slicer::SampleSlicer;
pub use step_sequencer::{GraceChain, Step, StepSequencer, MAX_GRACE_NOTES, STEP_KEYS};
pub use struck_string::{StruckString, StruckStringFactory};
pub use sustain::{Sustain, SustainFactory};
pub use vca::Vca;
#[cfg(not(target_arch = "wasm32"))]
pub use youtube_sink::{YoutubeSink, YoutubeSinkHandle, YoutubeSinkStats};

// Re-export factory types
pub use adsr::AdsrFactory;
pub use agent::AgentFactory;
pub use cell_sequencer::CellSequencerFactory;
pub use chance::ChanceFactory;
pub use clock::ClockFactory;
pub use code::CodeFactory;
pub use control_scheduler::ControlSchedulerFactory;
pub use dac::DacFactory;
pub use divisi::{Divisi, DivisiFactory};
pub use drum_map::{DrumMap, DrumMapFactory};
pub use filter::FilterFactory;
pub use lfo::LfoFactory;
pub use melody::MelodyFactory;
pub use mixer::MixerFactory;
pub use oscillator::OscillatorFactory;
pub use reverb::ReverbFactory;
#[cfg(not(target_arch = "wasm32"))]
pub use rtmp_sink::RtmpSinkFactory;
pub use sample_instrument::SampleInstrumentFactory;
pub use sample_kit::SampleKitFactory;
pub use sample_player::SamplePlayerFactory;
pub use sample_slicer::SampleSlicerFactory;
pub use step_sequencer::StepSequencerFactory;
pub use vca::VcaFactory;
#[cfg(not(target_arch = "wasm32"))]
pub use youtube_sink::YoutubeSinkFactory;
