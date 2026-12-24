//! The harness these tests share: a live-linked graph with no backend and
//! no reclaimer thread. The test thread renders its blocks, standing in for
//! the audio thread, and makes the edits and writes between them as control
//! threads would, so what each block takes up is exact.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;

use crate::alloc_counter::allocator_events;
use crate::audio_thread::AudioThreadScope;
use crate::invention::graph::{MasterObservers, SignalGraph};
use crate::invention::publish::*;
use crate::invention::runtime::module_ports;
use crate::test_support::wav;
use crate::{ControlValue, Invention, InventionBuilder, ModuleRegistry};

pub(super) const SAMPLE_RATE: u32 = 48_000;

pub(super) const BASE: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "osc1", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
        { "id": "osc2", "type": "oscillator", "config": { "waveform": "sine", "frequency": 550.0 } },
        { "id": "dac", "type": "dac" }
    ],
    "connections": [
        { "from": "osc1", "from_port": "audio", "to": "dac", "to_port": "audio" },
        { "from": "osc2", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

/// A live-linked graph driven by the test thread, standing in for the audio
/// thread.
pub(super) struct Rig {
    pub(super) graph: SignalGraph,
    pub(super) live: LiveGraph,
    pub(super) registry: ModuleRegistry,
}

impl Rig {
    pub(super) fn new(json: &str) -> Self {
        let document = Invention::from_json(json).unwrap();
        let (runtime, _) = InventionBuilder::new(SAMPLE_RATE).build(document).unwrap();
        let ports = Arc::new(Mutex::new(module_ports(&runtime.modules)));
        let mut graph = SignalGraph::new(
            runtime.modules,
            runtime.sinks,
            runtime.routing,
            MasterObservers::default(),
        );
        graph.recompile();
        let live = LiveGraph::link(
            &mut graph,
            runtime.state,
            runtime.control_surfaces,
            ports,
            Arc::new(runtime.registry.clone()),
            None,
        );
        Self {
            graph,
            live,
            registry: runtime.registry,
        }
    }

    /// Makes the live graph's edits build against the rig's registry as it
    /// is now, through an empty commit.
    pub(super) fn adopt_registry(&self) {
        let empty = self.live.begin().prepare().unwrap();
        let registry = Arc::new(self.registry.clone());
        self.live
            .commit_adopting(empty, Some(registry), |_| {})
            .unwrap();
    }

    pub(super) fn build(
        &self,
        id: &str,
        module_type: &str,
        config: serde_json::Value,
    ) -> change::BuiltModule {
        GraphChange::build(&self.registry, SAMPLE_RATE, id, module_type, &config).unwrap()
    }

    pub(super) fn render(&mut self, blocks: usize) -> Vec<f32> {
        let mut out = Vec::new();
        let mut left = [0.0f32; 64];
        let mut right = [0.0f32; 64];
        for _ in 0..blocks {
            self.graph.process_block(&mut left, &mut right);
            out.extend_from_slice(&left);
        }
        out
    }

    pub(super) fn module_ids(&self) -> Vec<String> {
        self.graph.modules.keys().cloned().collect()
    }

    /// Publishes a change without `begin` or `edit`, which would reclaim
    /// and so empty the retire channel.
    pub(super) fn publish_unreclaimed(&self, edit: impl FnOnce(&mut GraphChange)) {
        let mut publisher = self.live.publisher().lock().unwrap();
        let mut change = self.live.change_on(&publisher);
        edit(&mut change);
        publisher.publish(change.prepare().unwrap()).unwrap();
    }

    /// Empties the retire channel, then installs one more publication than
    /// it holds, never reclaiming: the audio side then holds a retirement
    /// and takes no publication until [`LiveGraph::reclaim`] makes room.
    /// Every publication made so far is installed. Needs `osc1` and `osc2`.
    pub(super) fn hold_a_retirement(&mut self) {
        self.live.reclaim();
        let fm = edge("osc1", "audio", "osc2", "frequency_mod");
        for n in 0..=publisher::RETIRE_CAPACITY {
            self.publish_unreclaimed(|change| {
                if n.is_multiple_of(2) {
                    change.connect(fm.clone()).unwrap();
                } else {
                    change.disconnect(fm.clone());
                }
            });
            self.render(1);
        }
    }

    pub(super) fn generation_and_applied(&self) -> (u64, u64) {
        let publisher = self.live.publisher().lock().unwrap();
        (publisher.generation(), publisher.applied())
    }

    /// A change that adds, removes, replaces, and rewires modules at once.
    pub(super) fn mixed_change(&self) -> PreparedChange {
        let mut change = self.live.begin();
        change.upsert(
            "osc3",
            self.build(
                "osc3",
                "oscillator",
                serde_json::json!({ "frequency": 330.0 }),
            ),
        );
        change.remove("osc2");
        change.upsert(
            "osc1",
            self.build(
                "osc1",
                "oscillator",
                serde_json::json!({ "waveform": "square" }),
            ),
        );
        change.disconnect(edge("osc1", "audio", "dac", "audio"));
        change
            .connect(edge("osc3", "audio", "dac", "audio"))
            .unwrap();
        change
            .connect(edge("osc3", "audio", "osc1", "frequency_mod"))
            .unwrap();
        change.prepare().unwrap()
    }
}

/// Renders one block on a thread standing in for the audio thread, inside
/// its scope (where a payload dropping panics in debug builds), counting
/// its allocations and frees.
pub(super) fn audio_block(rig: &mut Rig) -> (usize, usize) {
    let graph = &mut rig.graph;
    thread::scope(|scope| {
        scope
            .spawn(|| {
                let (mut left, mut right) = ([0.0f32; 64], [0.0f32; 64]);
                let ((), allocs, frees) = allocator_events(|| {
                    let _audio = AudioThreadScope::enter();
                    graph.process_block(&mut left, &mut right);
                });
                (allocs, frees)
            })
            .join()
            .unwrap()
    })
}

/// Writes a mono WAV at the engine rate, a second of `level`, into `dir` as
/// `name`, and returns its path. An instrument plays any pitch of it at
/// `level`.
pub(super) fn level_wav(dir: &Path, name: &str, level: f32) -> String {
    let path = dir.join(name);
    let samples = std::iter::repeat_n(wav::as_i16(level), SAMPLE_RATE as usize);
    wav::write(&path, wav::int16(1, SAMPLE_RATE), samples);
    path.to_string_lossy().into_owned()
}

/// `id.key` as its surface reads now.
pub(super) fn read(rig: &Rig, id: &str, key: &str) -> ControlValue {
    let surfaces = rig.live.control_surfaces.lock().unwrap();
    surfaces[id].get_control(key).unwrap()
}

/// Writes `value` to `id.key` through its surface, as a front door does.
pub(super) fn write(rig: &Rig, id: &str, key: &str, value: ControlValue) {
    let surface = rig.live.control_surfaces.lock().unwrap()[id].clone();
    surface.set_control(key, value).unwrap();
}

/// Adds a control scheduler `sched` running `schedule` to the rig.
pub(super) fn schedule(rig: &mut Rig, schedule: serde_json::Value) {
    let scheduler = rig.build("sched", "control_scheduler", schedule);
    rig.live
        .edit(|change| {
            change.upsert("sched", scheduler);
            Ok(())
        })
        .unwrap();
    rig.render(1);
}

/// `id.key` as the retained document holds it, once caught up with what
/// the audio thread applied.
pub(super) fn recorded_document(live: &LiveGraph, id: &str, key: &str) -> f64 {
    live.adopt_landed();
    let state = live.state.lock().unwrap();
    let document = state.document.as_ref().unwrap();
    let spec = document.modules.iter().find(|spec| spec.id == id).unwrap();
    spec.config[key].as_f64().unwrap()
}
