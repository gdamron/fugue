//! What each module of a graph hears: every input carries the sum of its
//! cables in their order, from zero, bit for bit, whatever the block size.
//! A `vca` at its default level puts out exactly what it hears, times what
//! is patched into its level, so its output is read as its inputs.

use indexmap::IndexMap;
use serde_json::{json, Value};

use crate::invention::graph::{MasterObservers, RoutingConnection, SignalGraph};
use crate::{ModuleRegistry, MAX_BLOCK};

const BLOCKS: [usize; 4] = [1, 7, 64, MAX_BLOCK];
const FRAMES: usize = 2 * MAX_BLOCK + 100;

/// A piece of audio modules, each with one audio output.
#[derive(Default)]
struct Piece {
    modules: Vec<(String, &'static str, Value)>,
    /// Each cable's source, destination and destination's input.
    cables: Vec<(String, String, &'static str)>,
    /// The cables whose destination reads the frame before.
    delayed: Vec<(&'static str, &'static str)>,
}

impl Piece {
    fn module(mut self, id: &str, kind: &'static str, config: Value) -> Self {
        self.modules.push((id.to_string(), kind, config));
        self
    }

    /// White noise at -14 dB, its own for each `seed`.
    fn noise(self, id: &str, seed: usize) -> Self {
        self.module(id, "noise", json!({ "seed": seed, "level": 0.2 }))
    }

    fn vca(self, id: &str) -> Self {
        self.module(id, "vca", Value::Null)
    }

    /// Patches `from` into the audio input of `to`.
    fn cable(self, from: &str, to: &str) -> Self {
        self.cable_into(from, to, "audio")
    }

    fn cable_into(mut self, from: &str, to: &str, port: &'static str) -> Self {
        self.cables.push((from.to_string(), to.to_string(), port));
        self
    }

    /// Expects the cable from `from` to `to` to be heard a frame late.
    fn late(mut self, from: &'static str, to: &'static str) -> Self {
        self.delayed.push((from, to));
        self
    }

    fn graph(&self, block: usize) -> SignalGraph {
        let registry = ModuleRegistry::default();
        let modules: IndexMap<_, _> = (self.modules.iter())
            .map(|(id, kind, config)| {
                let built = registry.build(kind, 48_000, config).unwrap();
                (id.clone(), built.module)
            })
            .collect();
        let output = |id: &str| match self.modules.iter().find(|(m, ..)| m == id) {
            Some((_, "noise", _)) => "white",
            _ => "audio",
        };
        let edges = (self.cables.iter())
            .map(|(from, to, port)| RoutingConnection {
                from_module: from.clone(),
                from_port: output(from).to_string(),
                to_module: to.clone(),
                to_port: port.to_string(),
            })
            .collect();
        let mut graph = SignalGraph::new(modules, Vec::new(), edges, MasterObservers::default());
        graph.set_block_size(block);
        graph
    }

    /// What each module puts out, by id, in blocks of `block` frames.
    fn play(&self, block: usize) -> IndexMap<String, Vec<f32>> {
        let mut graph = self.graph(block);
        let mut out: IndexMap<String, Vec<f32>> = IndexMap::new();
        let (mut left, mut right) = ([0.0; MAX_BLOCK], [0.0; MAX_BLOCK]);
        let mut played = 0;
        while played < FRAMES {
            let n = block.min(FRAMES - played);
            graph.process_block(&mut left[..n], &mut right[..n]);
            for ((id, _), blocks) in graph.modules.iter().zip(&graph.topology.out_bufs) {
                let heard = out.entry(id.clone()).or_default();
                heard.extend_from_slice(&blocks[..n]);
            }
            played += n;
        }
        out
    }

    /// Plays the piece at every block size: each vca at its default level
    /// puts out the sum of its cables, times the sum of those into its level,
    /// and no block size changes a bit.
    fn check(&self) -> IndexMap<String, Vec<f32>> {
        let first = self.play(BLOCKS[0]);
        for (id, kind, config) in &self.modules {
            if *kind != "vca" || !config.is_null() {
                continue;
            }
            for (frame, &heard) in first[id].iter().enumerate() {
                let level = self.sum_into(id, "level", &first, frame);
                let level = level.map_or(1.0, |level| level.clamp(0.0, 1.0));
                let audio = self.sum_into(id, "audio", &first, frame).unwrap();
                let want = audio * level;
                assert_eq!(heard.to_bits(), want.to_bits(), "'{id}' at {frame}");
            }
        }
        for block in &BLOCKS[1..] {
            for (id, played) in &self.play(*block) {
                let same = (played.iter().zip(&first[id])).all(|(a, b)| a.to_bits() == b.to_bits());
                assert!(same, "'{id}' in blocks of {block}");
            }
        }
        first
    }

    /// The cables into input `port` of `id` at `frame`, summed in their
    /// order; none when it has none.
    fn sum_into(
        &self,
        id: &str,
        port: &str,
        out: &IndexMap<String, Vec<f32>>,
        frame: usize,
    ) -> Option<f32> {
        let mut into = (self.cables.iter())
            .filter(|(_, to, input)| to == id && *input == port)
            .map(|(from, ..)| {
                let late = usize::from(self.delayed.contains(&(from, id)));
                frame.checked_sub(late).map_or(0.0, |at| out[from][at])
            })
            .peekable();
        into.peek()?;
        Some(into.fold(0.0, |sum, value| sum + value))
    }
}

fn audible(played: &[f32]) -> bool {
    played.iter().any(|x| x.abs() > 0.05)
}

#[test]
fn many_cables_into_one_input_sum_in_their_order() {
    let mut piece = Piece::default().vca("mix");
    for n in 0..24 {
        let id = format!("n{n}");
        piece = piece.noise(&id, n).cable(&id, "mix");
    }
    assert!(audible(&piece.check()["mix"]));
}

#[test]
fn cables_into_two_inputs_of_one_module_sum_apart() {
    let out = Piece::default()
        .vca("heard")
        .noise("a", 1)
        .noise("b", 2)
        .noise("c", 3)
        .noise("d", 4)
        .cable("a", "heard")
        .cable_into("b", "heard", "level")
        .cable("c", "heard")
        .cable_into("d", "heard", "level")
        .check();
    assert!(audible(&out["heard"]));
}

/// Silence can be a negative zero; an input's sum starts from zero, so it
/// hears a positive one.
#[test]
fn a_lone_negative_zero_is_heard_as_zero() {
    let out = Piece::default()
        .noise("n", 1)
        .module("mute", "vca", json!({ "level": 0.0 }))
        .vca("heard")
        .cable("n", "mute")
        .cable("mute", "heard")
        .check();
    let negative = |x: &f32| x.to_bits() == (-0.0f32).to_bits();
    assert!(out["mute"].iter().any(negative));
    assert!(!out["heard"].iter().any(negative));
}

#[test]
fn a_deep_chain_is_heard_at_its_end_in_the_same_frame() {
    let mut piece = Piece::default().noise("v0", 1);
    for n in 1..=24 {
        let (from, to) = (format!("v{}", n - 1), format!("v{n}"));
        piece = piece.vca(&to).cable(&from, &to);
    }
    let out = piece.check();
    assert!(audible(&out["v24"]));
    assert_eq!(out["v24"], out["v0"]);
}

/// Played a frame at a time: `back` hears only the frame before, and `both`
/// that beside a cable heard at once, the late one first.
#[test]
fn an_input_fed_by_a_back_edge_starts_from_zero_each_frame() {
    let out = Piece::default()
        .vca("back")
        .vca("both")
        .module("sum", "vca", json!({ "level": 0.5 }))
        .module("echo", "vca", json!({ "level": 0.25 }))
        .noise("n", 1)
        .cable("sum", "back")
        .cable("echo", "both")
        .cable("back", "both")
        .cable("both", "sum")
        .cable("n", "sum")
        .cable("sum", "echo")
        .late("sum", "back")
        .late("echo", "both")
        .check();
    assert!(audible(&out["back"]) && audible(&out["both"]));
}

/// A loop through a delay runs in chunks of what the delay declares, one
/// frame or many, and every cable in it is heard at once.
#[test]
fn a_loop_through_a_delay_hears_every_cable_at_once() {
    for min_time in [0.0, 0.0005, 0.01] {
        let out = Piece::default()
            .noise("n", 1)
            .vca("in")
            .module(
                "delay",
                "delay",
                json!({ "time": 0.01, "min_time": min_time }),
            )
            .module("less", "vca", json!({ "level": 0.5 }))
            .vca("after")
            .cable("n", "in")
            .cable("less", "in")
            .cable("in", "delay")
            .cable("n", "delay")
            .cable("delay", "less")
            .cable("less", "after")
            .check();
        assert!(audible(&out["after"]), "min_time {min_time}");
    }
}

/// The graph writes an input's first cable over it and adds the rest, so two
/// inputs sharing a block would lose a cable.
#[test]
fn every_module_type_has_a_block_for_each_of_its_inputs() {
    let registry = ModuleRegistry::default();
    let mut checked = 0;
    for type_id in registry.types() {
        let Ok(mut built) = registry.build(type_id, 48_000, &json!({})) else {
            continue;
        };
        let module = built.module.module_mut();
        let blocks: Vec<_> = (0..module.inputs().len())
            .map(|port| module.input_block_mut(port).as_ptr_range())
            .collect();
        for (port, block) in blocks.iter().enumerate() {
            let shares = |other: &std::ops::Range<*const f32>| {
                other.start < block.end && block.start < other.end
            };
            assert!(
                !blocks[..port].iter().any(shares),
                "'{type_id}' input {port} shares its block"
            );
            checked += 1;
        }
    }
    assert!(checked > 50, "only {checked} inputs checked");
}
