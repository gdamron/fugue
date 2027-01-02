//! The built-in modules: sound sources, processors, sequencers and outputs.
//!
//! Each module type has a factory that builds it from its config; the
//! registry holds one of each. A module's own docs list its ports, controls
//! and config.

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
pub mod memory;
pub mod mixer;
pub mod noise;
pub(crate) mod note_division;
pub(crate) mod note_off;
pub mod note_player;
pub mod oscillator;
pub mod phaser;
#[cfg(test)]
mod port_tests;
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

#[cfg(not(target_arch = "wasm32"))]
pub use dac::OUTPUT_DEVICE_ENV;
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
pub use memory::{Memory, MemoryFactory};
pub use note_player::{NotePlayer, NotePlayerFactory};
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
