//! Preparing changes and installing what they compile, with a hand-linked
//! graph standing in for the publisher.

use std::sync::atomic::AtomicU64;

use super::*;
use crate::alloc_counter::allocator_events;
use crate::control_request::{Request, RequestSender};
use crate::invention::graph::{link_requests, AudioLink, InputWrite, MasterObservers, SignalGraph};
use crate::payload::Payload;
use crate::spsc::{Consumer, Producer, Ring};
use crate::{Invention, InventionBuilder};

const SAMPLE_RATE: u32 = 48_000;

const BASE: &str = r#"{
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

fn edge(from: &str, from_port: &str, to: &str, to_port: &str) -> RoutingConnection {
    RoutingConnection {
        from_module: from.to_string(),
        from_port: from_port.to_string(),
        to_module: to.to_string(),
        to_port: to_port.to_string(),
    }
}

/// A graph linked to bare channel ends, with the mirror and surface
/// directory a publisher would keep. The test thread plays both sides.
struct Harness {
    graph: SignalGraph,
    mirror: TopologyMirror,
    directory: SurfaceDirectory,
    registry: ModuleRegistry,
    requests: RequestSender,
    _inputs: Producer<InputWrite>,
    retired: Arc<Ring<Box<Publication>>>,
}

impl Harness {
    fn new() -> Self {
        Self::of(BASE)
    }

    fn of(document: &str) -> Self {
        let document = Invention::from_json(document).unwrap();
        let (runtime, _) = InventionBuilder::new(SAMPLE_RATE).build(document).unwrap();
        let mut graph = SignalGraph::new(
            runtime.modules,
            runtime.sinks,
            runtime.routing,
            MasterObservers::default(),
        );
        graph.recompile();
        let inputs = Ring::with_capacity(4);
        let retired = Ring::with_capacity(4);
        graph.link = Some(AudioLink::new(
            Consumer::claim(Arc::clone(&inputs)),
            4,
            Producer::claim(Arc::clone(&retired)),
            Arc::new(AtomicU64::new(0)),
        ));
        let requests = link_requests(&mut graph, 4);
        Self {
            mirror: TopologyMirror::of(&graph.modules, &graph.edges),
            graph,
            directory: runtime.control_surfaces,
            registry: runtime.registry,
            requests,
            _inputs: Producer::claim(inputs),
            retired,
        }
    }

    fn build(&self, id: &str, module_type: &str, config: serde_json::Value) -> BuiltModule {
        GraphChange::build(&self.registry, SAMPLE_RATE, id, module_type, &config).unwrap()
    }

    fn begin(&self) -> GraphChange {
        GraphChange::new(
            0,
            self.mirror.clone(),
            self.directory.clone(),
            self.graph.block_size,
        )
    }

    /// Prepares `change` and hands its publication to the graph, keeping
    /// the mirror and directory as a publisher would.
    fn publish(&mut self, change: GraphChange) {
        self.retired.drain();
        let prepared = change.prepare().unwrap();
        {
            let mut directory = self.directory.lock().unwrap();
            for id in self.mirror.modules.keys() {
                if !prepared.mirror.modules.contains_key(id) {
                    directory.shift_remove(id);
                }
            }
            for (id, module) in &prepared.built {
                match &module.surface {
                    Some(surface) => {
                        directory.insert(id.clone(), surface.clone());
                    }
                    None => {
                        directory.shift_remove(id);
                    }
                }
            }
        }
        self.mirror = prepared.mirror;
        if let Some(publication) = prepared.publication {
            let edit = Request::edit(publication.generation, Payload::owned(publication));
            self.requests.submit(edit).unwrap();
        }
    }

    /// Counts the install of the pending publication and the two blocks
    /// after it, which must neither allocate nor free nor recompile.
    fn assert_clean_install(&mut self, label: &str) {
        let ((), allocs, frees) = allocator_events(|| self.graph.ensure_process_order());
        assert_eq!((allocs, frees), (0, 0), "{label}: install");
        assert!(!self.graph.topo_dirty, "{label}: fell back to recompiling");
        let mut left = [0.0f32; 64];
        let mut right = [0.0f32; 64];
        for block in 0..2 {
            let ((), allocs, frees) =
                allocator_events(|| self.graph.process_block(&mut left, &mut right));
            assert_eq!((allocs, frees), (0, 0), "{label}: block {block}");
        }
    }

    fn ids(&self) -> Vec<&str> {
        self.graph.modules.keys().map(String::as_str).collect()
    }

    fn routes_into(&self, id: &str) -> usize {
        let idx = self.graph.modules.get_index_of(id).unwrap();
        self.graph.topology.compiled_routes[idx].len()
    }
}

#[test]
fn a_mixed_change_installs_in_one_block_without_allocating() {
    let mut harness = Harness::new();
    harness.assert_clean_install("first blocks");
    let mut change = harness.begin();
    change.upsert(
        "osc3",
        harness.build(
            "osc3",
            "oscillator",
            serde_json::json!({ "frequency": 330.0 }),
        ),
    );
    change.remove("osc2");
    change.upsert(
        "osc1",
        harness.build(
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
    harness.publish(change);

    harness.assert_clean_install("mixed change");
    assert_eq!(harness.ids(), ["osc1", "dac", "osc3"]);
    assert_eq!(harness.routes_into("dac"), 1);
    assert_eq!(harness.routes_into("osc1"), 1);
}

#[test]
fn sinks_are_replaced_added_and_removed_cleanly() {
    let mut harness = Harness::new();
    let mut change = harness.begin();
    change.upsert("dac", harness.build("dac", "dac", serde_json::json!({})));
    harness.publish(change);
    harness.assert_clean_install("replace the dac");

    let mut change = harness.begin();
    change.upsert("dac2", harness.build("dac2", "dac", serde_json::json!({})));
    change
        .connect(edge("osc2", "audio", "dac2", "audio"))
        .unwrap();
    harness.publish(change);
    harness.assert_clean_install("add a second sink");
    assert_eq!(harness.graph.topology.sink_indices.len(), 2);

    let mut change = harness.begin();
    change.remove("dac2");
    harness.publish(change);
    harness.assert_clean_install("remove a sink");
    assert_eq!(harness.graph.topology.sink_indices.len(), 1);
}

#[test]
fn feedback_loops_are_made_and_broken_cleanly() {
    let mut harness = Harness::new();
    let cycle = [
        edge("osc1", "audio", "osc2", "frequency_mod"),
        edge("osc2", "audio", "osc1", "frequency_mod"),
        edge("osc1", "audio", "osc1", "amplitude_mod"),
    ];
    let mut change = harness.begin();
    for e in &cycle {
        change.connect(e.clone()).unwrap();
    }
    harness.publish(change);
    harness.assert_clean_install("make a 2-cycle and a self-loop");
    assert!(harness
        .graph
        .topology
        .process_groups
        .iter()
        .any(|g| g.feedback));

    let mut change = harness.begin();
    for e in &cycle {
        change.disconnect(e.clone());
    }
    harness.publish(change);
    harness.assert_clean_install("break both loops");
    assert!(harness
        .graph
        .topology
        .process_groups
        .iter()
        .all(|g| !g.feedback));
}

#[test]
fn a_scheduler_publishes_cleanly_with_a_target_added_alongside() {
    let mut harness = Harness::new();
    let mut change = harness.begin();
    change.upsert(
        "sched",
        harness.build(
            "sched",
            "control_scheduler",
            serde_json::json!({
                "schedule": [
                    { "at_step": 0, "module": "osc3", "control": "frequency", "value": 330.0 },
                    { "at_step": 1, "module": "osc3", "control": "frequency", "value": 660.0, "ramp_steps": 4 }
                ]
            }),
        ),
    );
    change.upsert(
        "osc3",
        harness.build("osc3", "oscillator", serde_json::json!({})),
    );
    change.upsert(
        "clock",
        harness.build("clock", "clock", serde_json::json!({ "bpm": 120.0 })),
    );
    change
        .connect(edge("clock", "beat", "sched", "clock"))
        .unwrap();
    change
        .connect(edge("osc3", "audio", "dac", "audio"))
        .unwrap();
    harness.publish(change);
    harness.assert_clean_install("add a scheduler with its target");

    // The scheduler's target is an ordering dependency: it runs first.
    let at = |id: &str| {
        let idx = harness.graph.modules.get_index_of(id).unwrap();
        harness
            .graph
            .topology
            .process_groups
            .iter()
            .position(|group| group.members.contains(&idx))
            .unwrap()
    };
    assert!(at("sched") < at("osc3"));

    // The scheduler survives while its target is replaced.
    let mut change = harness.begin();
    change.upsert(
        "osc3",
        harness.build(
            "osc3",
            "oscillator",
            serde_json::json!({ "waveform": "sawtooth" }),
        ),
    );
    harness.publish(change);
    harness.assert_clean_install("replace a surviving scheduler's target");
}

/// BASE plus a registered development whose scheduler targets a module
/// inside it.
const WITH_PATTERN: &str = r#"{
    "version": "1.0.0",
    "developments": [{ "name": "pattern", "definition": {
        "version": "1.0.0",
        "modules": [
            { "id": "sched", "type": "control_scheduler", "config": { "schedule": [
                { "at_step": 0, "module": "o", "control": "frequency", "value": 330.0 },
                { "at_step": 1, "module": "o", "control": "frequency", "value": 660.0, "ramp_steps": 4 }
            ] } },
            { "id": "o", "type": "oscillator" }
        ],
        "connections": [],
        "outputs": [{ "name": "audio", "from": "o", "from_port": "audio" }]
    } }],
    "modules": [{ "id": "dac", "type": "dac" }],
    "connections": []
}"#;

#[test]
fn a_development_with_a_scheduler_inside_publishes_cleanly() {
    let mut harness = Harness::of(WITH_PATTERN);
    let mut change = harness.begin();
    change.upsert(
        "pattern",
        harness.build("pattern", "pattern", serde_json::json!({})),
    );
    change
        .connect(edge("pattern", "audio", "dac", "audio"))
        .unwrap();
    harness.publish(change);
    harness.assert_clean_install("add a development holding a scheduler");
}

#[test]
fn code_and_agent_modules_come_and_go_cleanly() {
    let mut harness = Harness::new();
    let mut change = harness.begin();
    change.upsert("code", harness.build("code", "code", serde_json::json!({})));
    change.upsert(
        "agent",
        harness.build("agent", "agent", serde_json::json!({})),
    );
    harness.publish(change);
    harness.assert_clean_install("add code and agent modules");

    let mut change = harness.begin();
    change.remove("code");
    change.remove("agent");
    harness.publish(change);
    harness.assert_clean_install("remove code and agent modules");
    assert_eq!(harness.ids(), ["osc1", "osc2", "dac"]);
}

#[test]
fn disconnecting_a_module_drops_every_edge_touching_it() {
    let mut harness = Harness::new();
    let mut change = harness.begin();
    change
        .connect(edge("osc2", "audio", "osc1", "frequency_mod"))
        .unwrap();
    change.disconnect_module("osc1");
    harness.publish(change);
    harness.assert_clean_install("disconnect a module");
    assert_eq!(harness.routes_into("dac"), 1);
    assert_eq!(harness.routes_into("osc1"), 0);
}
