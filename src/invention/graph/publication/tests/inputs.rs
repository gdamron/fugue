//! What each module's inputs hold once an install has reset them: a module
//! playing on keeps its own, one built for the edit starts from none, and
//! nothing is kept that the remap does not vouch for.

use std::any::Any;

use super::*;
use crate::{Module, MAX_BLOCK};

/// Plays its one input on, and takes over the input of the instance it
/// replaces.
struct Heir {
    level: [f32; MAX_BLOCK],
}

impl Heir {
    fn boxed() -> ModuleInstance {
        let level = [0.0; MAX_BLOCK];
        GraphModule::Module(Box::new(Self { level }))
    }
}

impl Module for Heir {
    fn name(&self) -> &str {
        "heir"
    }

    fn process(&mut self, _frames: usize) -> bool {
        true
    }

    fn inputs(&self) -> &[&str] {
        &["level"]
    }

    fn outputs(&self) -> &[&str] {
        &["audio"]
    }

    fn input_block_mut(&mut self, _index: usize) -> &mut [f32] {
        &mut self.level
    }

    fn output_block(&self, _index: usize) -> &[f32] {
        &self.level
    }

    fn set_input(&mut self, _port: &str, value: f32) -> Result<(), String> {
        self.level.fill(value);
        Ok(())
    }

    fn get_output(&self, _port: &str) -> Result<f32, String> {
        Ok(self.level[0])
    }

    fn as_any(&self) -> Option<&dyn Any> {
        Some(self)
    }

    fn inherit(&mut self, previous: &dyn Module) -> bool {
        let previous = previous.as_any().and_then(|any| any.downcast_ref::<Self>());
        previous.map(|heir| self.level = heir.level).is_some()
    }
}

/// `instance` with every input holding `value`.
fn holding(mut instance: ModuleInstance, value: f32) -> ModuleInstance {
    let module = instance.module_mut();
    for port in 0..module.inputs().len() {
        module.input_block_mut(port).fill(value);
    }
    instance
}

/// What input `port` of module `id` holds, the same throughout its block.
fn held(graph: &mut SignalGraph, id: &str, port: usize) -> f32 {
    let block = graph.modules[id].module_mut().input_block_mut(port);
    assert!(block.iter().all(|value| *value == block[0]), "{id}");
    block[0]
}

#[test]
fn an_install_keeps_the_inputs_of_what_plays_on_and_clears_the_rest() {
    // Two heirs, one rebuilt to play on in the running one's place and one
    // rebuilt afresh, which takes over all the same (its outputs' carry).
    let running = ["osc1", "osc2", "kept", "fresh", "dac"];
    for mapped in [true, false] {
        let mut modules = IndexMap::new();
        for id in running {
            let instance = match id {
                "dac" => build("dac", serde_json::json!({})),
                "kept" | "fresh" => holding(Heir::boxed(), 0.25),
                _ => holding(osc(440.0), 0.25),
            };
            modules.insert(id.to_string(), instance);
        }
        let sinks = sinks_of(&modules);
        let mut graph = SignalGraph::new(modules, sinks, vec![], MasterObservers::default());
        graph.recompile();
        for id in &running[..4] {
            graph.modules[*id]
                .module_mut()
                .input_block_mut(0)
                .fill(0.25);
        }
        let ends = link(&mut graph, 4);

        let mut next = publication(
            vec![
                ("fresh", Next::Prepared(holding(Heir::boxed(), 0.5))),
                ("dac", Next::Survivor("dac")),
                ("kept", Next::Prepared(holding(Heir::boxed(), 0.5))),
                ("osc2", Next::Prepared(holding(osc(330.0), 0.5))),
                ("osc1", Next::Survivor("oscillator")),
            ],
            vec![],
        );
        next.arrivals[2] = Arrival::new(Origin::Kept);
        if mapped {
            next.map_survivors(running);
        }
        ends.publish(next);
        let ((), allocs, frees) = allocator_events(|| graph.ensure_process_order());
        assert_eq!((allocs, frees), (0, 0), "mapped: {mapped}");

        let plays_on = if mapped { 0.25 } else { 0.0 };
        let expected = [
            ("osc1", plays_on),
            ("kept", plays_on),
            ("osc2", 0.0),
            ("fresh", 0.0),
        ];
        for (id, value) in expected {
            assert_eq!(held(&mut graph, id, 0), value, "{id}, mapped: {mapped}");
        }
    }
}

#[test]
fn a_cable_unpatched_from_a_module_rebuilt_to_play_on_glides_to_rest() {
    let mut modules = IndexMap::new();
    modules.insert("osc1".to_string(), osc(440.0));
    modules.insert("kept".to_string(), Heir::boxed());
    modules.insert("dac".to_string(), build("dac", serde_json::json!({})));
    let sinks = sinks_of(&modules);
    let onward = edge("kept", "dac", "audio");
    let edges = vec![edge("osc1", "kept", "level"), onward.clone()];
    let mut graph = SignalGraph::new(modules, sinks, edges, MasterObservers::default());
    graph.recompile();
    let ends = link(&mut graph, 4);
    let sounds = |out: &[f32]| out.iter().any(|sample| *sample != 0.0);
    assert!(sounds(&render(&mut graph, 2)));

    let mut next = publication(
        vec![
            ("osc1", Next::Survivor("oscillator")),
            ("kept", Next::Prepared(Heir::boxed())),
            ("dac", Next::Survivor("dac")),
        ],
        vec![onward],
    );
    next.arrivals[1] = Arrival::new(Origin::Kept);
    next.map_survivors(["osc1", "kept", "dac"]);
    ends.publish(next);
    let out = render(&mut graph, 20);
    assert!(sounds(&out[..FRAMES]), "it glides rather than stops");
    assert!(!sounds(&out[19 * FRAMES..]), "it comes to rest");
}

#[test]
fn a_glide_carries_on_through_an_install_only_when_its_remap_vouches_for_it() {
    let survivors = |order: [&'static str; 3], edges| {
        let kind = |id| if id == "dac" { "dac" } else { "oscillator" };
        let next = order.map(|id| (id, Next::Survivor(kind(id))));
        publication(next.into(), edges)
    };
    let alone = || vec![edge("osc1", "dac", "audio")];
    // osc2 is unpatched, so its cable glides out; then, given `again`, an
    // edit moves modules before the glide ends. Unmapped, the dac stays at
    // its index, so a glide left there would be heard.
    let play = |again: Option<bool>| {
        let mut graph = base_graph();
        let ends = link(&mut graph, 4);
        render(&mut graph, 2);
        let mut unpatched = survivors(BASE_IDS, alone());
        unpatched.map_survivors(BASE_IDS);
        ends.publish(unpatched);
        render(&mut graph, 1);
        if let Some(mapped) = again {
            let order = if mapped {
                ["dac", "osc2", "osc1"]
            } else {
                ["osc2", "osc1", "dac"]
            };
            let mut moved = survivors(order, alone());
            if mapped {
                moved.map_survivors(BASE_IDS);
            }
            ends.publish(moved);
        }
        render(&mut graph, 2)
    };
    // osc1 with nothing gliding beside it: osc2 never patched.
    let mut graph = base_graph();
    graph.edges = alone();
    graph.recompile();
    let without = render(&mut graph, 5).split_off(3 * FRAMES);

    let gliding = play(None);
    assert_ne!(gliding, without);
    assert_eq!(play(Some(true)), gliding);
    assert_eq!(play(Some(false)), without);
}
