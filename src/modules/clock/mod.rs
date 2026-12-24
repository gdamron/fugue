//! The clock: a gate on every beat and on its multiples and divisions, and
//! the beat position that requests, sequencers and schedules are timed by
//! (see `timeline`, `meter` and `docs/musical-time.md`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::control_request::{
    apply_declared, local_controls, local_get, local_set, ControlCells, ControlIndex, ControlTable,
    Refusal, RtValue, Timeline,
};
use crate::factory::{GraphModule, ModuleBuildResult, ModuleFactory};
use crate::invention::declared::DeclaredSurface;
use crate::module_config::{ConfigKey, ConfigReader};
use crate::traits::ControlMeta;
use crate::{ControlValue, Module};

use super::ports::OutputPorts;

use self::controls::{
    BAR, BEATS_PER_BAR, BEAT_IN_BAR, BPM, ELAPSED, GATE_LENGTH, MAX_BAR, MAX_BEATS_PER_BAR, METER,
    POSITION, RESET, TABLE,
};
use self::meter::Meter;

mod controls;
mod meter;
#[cfg(test)]
mod tests;
mod timeline;

/// The gate outputs, then `bpm`, the tempo as a signal.
const OUTPUTS: [&str; 7] = [
    "beat", "beat_d4", "beat_d2", "beat_x2", "beat_x4", "beat_x8", "bpm",
];

/// How many gates a beat each gate output has, in [`OUTPUTS`] order. `bpm`
/// carries no gates, so it has no entry.
const GATES_PER_BEAT: [f64; OUTPUTS.len() - 1] = [1.0, 0.25, 0.5, 2.0, 4.0, 8.0];

/// Factory for constructing Clock modules from configuration.
pub struct ClockFactory;

const TYPE_ID: &str = "clock";
const BPM_KEY: ConfigKey = ConfigKey::float("bpm");
const GATE_LENGTH_KEY: ConfigKey = ConfigKey::float("gate_length");
const RESET_ON_RELOAD_KEY: ConfigKey = ConfigKey::boolean("reset_on_reload");
const BEATS_PER_BAR_KEY: ConfigKey =
    ConfigKey::integer("beats_per_bar", 0, MAX_BEATS_PER_BAR as i128);

impl ModuleFactory for ClockFactory {
    fn type_id(&self) -> &'static str {
        TYPE_ID
    }

    fn port_descriptions(&self) -> crate::PortDescriptions {
        crate::PortDescriptions {
            inputs: &[],
            outputs: &[
                ("beat", "Gate once a beat, high for gate_length of the beat (a quarter by default)"),
                ("beat_d4", "Gate once every four beats (a bar of 4/4), high for gate_length of that span"),
                ("beat_d2", "Gate once every two beats, high for gate_length of that span"),
                ("beat_x2", "Gate twice a beat (eighth notes), each high for gate_length of its span"),
                ("beat_x4", "Gate four times a beat (sixteenth notes), each high for gate_length of its span; a drum_map's clock"),
                ("beat_x8", "Gate eight times a beat (thirty-second notes), each high for gate_length of its span"),
                ("bpm", "The tempo in beats per minute, as a steady value rather than a gate"),
            ],
        }
    }

    fn config_keys(&self) -> &'static [ConfigKey] {
        const {
            &[
                BPM_KEY,
                GATE_LENGTH_KEY,
                RESET_ON_RELOAD_KEY,
                BEATS_PER_BAR_KEY,
            ]
        }
    }

    fn writes_on_reload(&self, config: &serde_json::Value) -> Vec<(&'static str, ControlValue)> {
        timeline::writes_on_reload(config)
    }

    fn reload_keys(&self) -> &'static [&'static str] {
        const { &[RESET_ON_RELOAD_KEY.key] }
    }

    fn build(
        &self,
        sample_rate: u32,
        config: &serde_json::Value,
    ) -> Result<ModuleBuildResult, Box<dyn std::error::Error>> {
        let reader = ConfigReader::new(TYPE_ID, config);
        let bpm = reader.float(&BPM_KEY)?.map_or(120.0, f64::from);
        let gate_length = reader.float(&GATE_LENGTH_KEY)?.map_or(0.25, f64::from);
        let beats_per_bar = reader.int::<i32>(&BEATS_PER_BAR_KEY)?.unwrap_or(0);
        timeline::reset_on_reload(config)?;

        let mut clock = Clock::with_gate_length(sample_rate, bpm, gate_length);
        apply_declared(&mut clock, BEATS_PER_BAR, RtValue::I32(beats_per_bar))
            .map_err(|refusal| format!("{TYPE_ID} beats_per_bar refused: {refusal:?}"))?;
        let surface = DeclaredSurface::new(TABLE.clone(), clock.cells.clone());

        Ok(ModuleBuildResult {
            module: GraphModule::Module(Box::new(clock)),
            handles: Vec::new(),
            control_surface: Some(Arc::new(surface)),
            sink: None,
        })
    }
}

/// A master clock that generates timing signals for tempo-synchronized modules.
///
/// Outputs a gate on every beat (`beat`), and at subdivisions and multiples
/// of it (`beat_x2`, `beat_x4`, `beat_x8`, `beat_d2`, `beat_d4`), for driving
/// downstream modules.
///
/// # Meter
///
/// With `beats_per_bar` set, the clock counts bars from its latest reset
/// and reports the bar and the beat within it (see `meter`). A new meter
/// takes over at the next bar line, so the bars already played keep their
/// numbers; 0, the default, is no meter and no bars.
///
/// The `bpm` output carries the tempo itself as a signal, so a module that
/// times itself by tempo (a delay set in note values) can be patched to
/// follow the clock rather than reading it from the invention. It changes
/// on the sample the tempo does.
///
/// # Tempo changes are phase-continuous
///
/// The beat count is measured from a *tempo epoch*, the sample and beat at
/// which the tempo last changed, at the current samples per beat. So when
/// `bpm` changes (a [`control_scheduler`](crate::modules::control_scheduler)
/// playing a score's tempo map, say) the count carries on from where it was,
/// and no gate is clipped or doubled.
///
/// # Beat position and reset
///
/// The beat count is the clock's *position*: beat 0 is its first gate, so
/// beat `N` falls on the first sample whose position reaches `N`, the sample
/// the `beat` gate rises on. The `reset` control returns it to beat 0: its
/// next sample is at position 0 exactly, so a reset every `N` beats loops
/// them `N` beats long to the sample. (A new clock's first sample is one
/// sample past 0.) The read-only
/// `position` control reports it. A reload keeps the position of a clock it
/// keeps, unless the clock's config sets `reset_on_reload`.
///
/// The read-only `elapsed` control counts on across resets instead: the
/// beats begun before the latest reset plus the position, so a looping
/// clock's count never folds back: what a view's playhead follows, and
/// what the note feed times notes by (see `crate::invention::notes`).
pub struct Clock {
    sample_rate: u32,
    /// Applied on the thread running the clock, as `gate_length` is.
    bpm: f32,
    /// The samples a beat lasts at `bpm`, worked out as it changes.
    samples_per_beat: f64,
    gate_length: f32,
    cells: Arc<ControlCells>,
    sample_count: u64,
    /// The tempo epoch: the sample the tempo last changed at, and the beat
    /// count there.
    epoch_sample: u64,
    epoch_beats: f64,
    last_bpm: f64,
    /// The beat count at the latest sample.
    beats: f64,
    /// Whether it has output a sample since it was built or reset.
    started: bool,
    /// Beats begun before the latest reset (see `Timeline::beats_before`).
    beats_before: u64,
    /// The next sample's (sample, position, bpm) as predicted when latched
    /// (see `Timeline::latch`): a tempo change before it re-anchors there.
    latch: Option<(u64, f64, f32)>,
    /// Its bars, counted from the latest reset.
    meter: Meter,
    /// Counts tempo changes (see `Timeline::tempo_changes`).
    tempo_changes: u64,
    outputs: OutputPorts<{ OUTPUTS.len() }>,
    /// Tells this clock from every other built in the process (see
    /// `Module::gate_beats`).
    instance: u64,
}

/// How many samples a beat lasts at `bpm`.
fn samples_per_beat(sample_rate: u32, bpm: f32) -> f64 {
    f64::from(sample_rate) * 60.0 / f64::from(bpm)
}

/// The next clock's `instance`: never reused.
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

impl Clock {
    /// Creates a clock at `bpm` with gates a quarter of a pulse long.
    pub fn new(sample_rate: u32, bpm: f64) -> Self {
        Self::with_gate_length(sample_rate, bpm, 0.25)
    }

    /// Creates a clock at `bpm` with gates `gate_length` of a pulse long
    /// (clamped to 0 to 1).
    pub fn with_gate_length(sample_rate: u32, bpm: f64, gate_length: f64) -> Self {
        let mut clock = Self {
            sample_rate,
            bpm: 120.0,
            samples_per_beat: samples_per_beat(sample_rate, 120.0),
            gate_length: 0.25,
            cells: Arc::new(ControlCells::new(TABLE.defaults())),
            sample_count: 0,
            epoch_sample: 0,
            epoch_beats: 0.0,
            last_bpm: 0.0,
            beats: 0.0,
            started: false,
            beats_before: 0,
            latch: None,
            meter: Meter::default(),
            tempo_changes: 0,
            outputs: OutputPorts::new(&OUTPUTS, [0.0; OUTPUTS.len()]),
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
        };
        let _ = apply_declared(&mut clock, BPM, RtValue::F32(bpm as f32));
        let _ = apply_declared(&mut clock, GATE_LENGTH, RtValue::F32(gate_length as f32));
        clock.last_bpm = clock.bpm();
        clock.update_signal();
        clock.update_cached_outputs(0);
        clock
    }

    /// The tempo in beats per minute.
    pub fn bpm(&self) -> f64 {
        f64::from(self.bpm)
    }

    /// The number of samples per beat at the current tempo.
    pub fn samples_per_beat(&self) -> f64 {
        self.samples_per_beat
    }

    fn update_signal(&mut self) {
        if let Some(anchor) = self.reanchor(self.sample_count) {
            (self.epoch_sample, self.epoch_beats) = anchor;
        }
        self.last_bpm = self.bpm();

        let samples_per_beat = self.samples_per_beat();
        let elapsed = self.sample_count.saturating_sub(self.epoch_sample) as f64;
        self.beats = self.epoch_beats + elapsed / samples_per_beat;
    }

    fn update_cached_outputs(&mut self, i: usize) {
        let gate_length = f64::from(self.gate_length);
        let mut frame = [self.bpm; OUTPUTS.len()];
        for (gate, gates_per_beat) in frame.iter_mut().zip(GATES_PER_BEAT) {
            let phase = (self.beats * gates_per_beat).fract();
            *gate = if phase < gate_length { 1.0 } else { 0.0 };
        }
        self.outputs.set(i, frame);
    }

    /// Publishes the bar, the beat within it and the meter in force at the
    /// latest sample output.
    fn publish_bar(&mut self) {
        let position = self.beat_position();
        self.meter.advance(position);
        let (bar, beat, meter) = self.meter.reading(position);
        let whole =
            |count: u32| RtValue::I32(i32::try_from(count).map_or(MAX_BAR, |n| n.min(MAX_BAR)));
        self.cells.publish(BAR, whole(bar));
        self.cells.publish(BEAT_IN_BAR, whole(beat));
        self.cells.publish(METER, whole(meter));
    }

    /// Advances the clock by one sample, storing gate outputs at frame `i`.
    fn advance(&mut self, i: usize) {
        self.sample_count += 1;
        self.update_signal();
        self.started = true;
        self.latch = None;
        self.update_cached_outputs(i);
    }

    /// Advances the clock by one sample (writes gate outputs to frame 0).
    pub fn tick(&mut self) {
        self.advance(0);
    }
}

impl Module for Clock {
    fn name(&self) -> &str {
        "Clock"
    }

    fn process(&mut self, frames: usize) -> bool {
        for i in 0..frames {
            self.advance(i);
        }
        let position = self.beat_position().max(0.0);
        self.cells.publish(POSITION, RtValue::F32(position as f32));
        let elapsed = self.beats_before as f64 + position;
        self.cells.publish(ELAPSED, RtValue::F32(elapsed as f32));
        self.publish_bar();
        true
    }

    fn inputs(&self) -> &[&str] {
        &[]
    }

    fn outputs(&self) -> &[&str] {
        &OUTPUTS
    }

    fn input_block_mut(&mut self, _index: usize) -> &mut [f32] {
        // Clock has no inputs.
        &mut []
    }

    fn output_block(&self, index: usize) -> &[f32] {
        self.outputs.block(index)
    }

    fn set_input(&mut self, port: &str, _value: f32) -> Result<(), String> {
        Err(format!("Clock has no input ports, got: {port}"))
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        self.outputs.get(port)
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&TABLE, &self.cells))
    }

    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        match (control, value) {
            (BPM, RtValue::F32(bpm)) => {
                if bpm != self.bpm {
                    self.tempo_changes = self.tempo_changes.wrapping_add(1);
                }
                self.bpm = bpm;
                self.samples_per_beat = samples_per_beat(self.sample_rate, bpm);
            }
            (GATE_LENGTH, RtValue::F32(length)) => self.gate_length = length.clamp(0.0, 1.0),
            (BEATS_PER_BAR, RtValue::I32(beats)) => {
                let beats = beats.clamp(0, MAX_BEATS_PER_BAR) as u32;
                self.meter.write(beats, self.beat_position());
                self.publish_bar();
                return Ok(RtValue::I32(beats as i32));
            }
            (RESET, RtValue::Bool(fire)) => {
                if fire {
                    self.reset();
                }
                return Ok(RtValue::Bool(false));
            }
            _ => return Err(Refusal::Unsupported),
        }
        Ok(match control {
            BPM => RtValue::F32(self.bpm),
            _ => RtValue::F32(self.gate_length),
        })
    }

    #[allow(private_interfaces)]
    fn timeline(&self) -> Option<&dyn Timeline> {
        Some(self)
    }

    #[allow(private_interfaces)]
    fn timeline_mut(&mut self) -> Option<&mut dyn Timeline> {
        Some(self)
    }

    fn gate_beats(&self, port: &str) -> Option<(u64, f64)> {
        let index = OUTPUTS.iter().position(|output| *output == port)?;
        Some((self.instance, 1.0 / GATES_PER_BEAT.get(index)?))
    }

    fn controls(&self) -> Vec<ControlMeta> {
        local_controls(self)
    }

    fn get_control(&self, key: &str) -> Result<f32, String> {
        local_get(self, key)
    }

    fn set_control(&mut self, key: &str, value: f32) -> Result<(), String> {
        local_set(self, key, value)
    }
}
