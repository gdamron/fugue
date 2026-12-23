use super::*;
use crate::invention::builder::InventionBuilder;
use crate::invention::format::Invention;
use crate::invention::orchestration::OrchestrationRuntime;
use crate::modules::AudioDiagnostics;
use crate::test_support::wait_until;
use crate::ControlValue;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

mod acks;
mod announced;
mod batch_parity;
mod build_warnings;
mod cell_edit;
mod editing;
mod exact_integers;
mod front_doors;
mod metering;
mod non_finite;
mod pattern_edit;
mod pause;
mod pending;
mod reclaimer;
mod script_timing;
mod scripts;
#[cfg(feature = "spectrogram")]
mod spectrum;
mod swap_edit;
mod taps;
mod timed;
mod timed_batch;
mod timed_writes;
mod without_hosts;

/// A device that asks for a 64 frame block now and then, on a thread of its
/// own, for tests whose other end runs on one too (a script's hooks).
struct TickBackend {
    sample_rate: u32,
    stop: Arc<AtomicBool>,
    diagnostics: Arc<AudioDiagnostics>,
    /// The time between blocks, which it reports as its buffer's.
    period: Duration,
    worker: Option<JoinHandle<()>>,
}

impl TickBackend {
    fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            stop: Arc::new(AtomicBool::new(false)),
            diagnostics: Arc::new(AudioDiagnostics::new()),
            period: Duration::from_millis(2),
            worker: None,
        }
    }

    /// The same, a block every `period`.
    fn every(self, period: Duration) -> Self {
        Self { period, ..self }
    }
}

impl AudioBackend for TickBackend {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn start(
        &mut self,
        mut render: Box<dyn FnMut(&mut [f32], &mut [f32]) + Send>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let stop = self.stop.clone();
        let (diagnostics, period) = (self.diagnostics.clone(), self.period);
        self.worker = Some(thread::spawn(move || {
            let mut left = [0.0f32; 64];
            let mut right = [0.0f32; 64];
            while !stop.load(Ordering::Relaxed) {
                let started = std::time::Instant::now();
                diagnostics.record_callback_at(started);
                render(&mut left, &mut right);
                let callback_ns = started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
                diagnostics.record_callback(callback_ns, period.as_nanos() as u64);
                thread::sleep(period);
            }
        }));
        Ok(())
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    fn diagnostics(&self) -> Option<Arc<AudioDiagnostics>> {
        Some(self.diagnostics.clone())
    }
}

/// Waits for the running graph to list `module_id`. Code module hooks run on
/// a script thread, which a loaded machine can leave waiting well past any
/// fixed sleep.
fn wait_for_module(running: &RunningInvention, module_id: &str) -> bool {
    wait_until(|| {
        running
            .list_modules()
            .into_iter()
            .any(|module| module.id == module_id)
    })
}

/// Collects every event a runtime announces, for asserting emission.
#[derive(Default)]
struct RecordingSink {
    events: Mutex<Vec<crate::RpcEventPayload>>,
}

impl crate::RpcEventSink for RecordingSink {
    fn emit(&self, event: crate::RpcEvent) {
        self.events.lock().unwrap().push(event.payload);
    }
}

impl RecordingSink {
    fn control_changes(&self) -> Vec<(String, String, ControlValue)> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                crate::RpcEventPayload::ControlChanged {
                    module_id,
                    key,
                    value,
                    ..
                } => Some((module_id.clone(), key.clone(), value.clone())),
                _ => None,
            })
            .collect()
    }

    fn agent_activities(&self) -> Vec<(String, String)> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                crate::RpcEventPayload::AgentActivity {
                    module_id,
                    activity,
                } => Some((module_id.clone(), activity.clone())),
                _ => None,
            })
            .collect()
    }
}

/// The runtime `document` builds, not started.
fn build(document: &str) -> InventionRuntime {
    let invention = Invention::from_json(document).unwrap();
    InventionBuilder::new(48_000).build(invention).unwrap().0
}

/// A sine at 440 Hz into the DAC.
const SINE: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
        { "id": "dac", "type": "dac" }
    ],
    "connections": [
        { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;
