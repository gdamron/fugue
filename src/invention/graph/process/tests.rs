//! What each module of a graph hears: every input carries the sum of its
//! cables in their order, from zero, bit for bit, whatever the block size.
//! A `vca` at its default level puts out exactly what it hears, times what
//! is patched into its level, so its output is read as its inputs.

use indexmap::IndexMap;
use serde_json::{json, Value};

use crate::invention::graph::{MasterObservers, RoutingConnection, SignalGraph};
use crate::invention::RenderEngine;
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
    delayed: Vec<(String, String)>,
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

    /// A random piece of 4 to 15 modules: noises, vcas and delays under any
    /// cables at all, loops through every kind of them included. Up to three
    /// cables into an input, at under a third of their level, never build up.
    fn random(rng: &mut impl FnMut(usize) -> usize) -> Self {
        let mut piece = Self::default();
        let count = 4 + rng(12);
        for n in 0..count {
            let id = format!("m{n}");
            piece = match rng(6) {
                _ if n == 0 => piece.noise(&id, 1),
                0 => piece.noise(&id, n),
                1 | 2 => {
                    let min_time = [0.0, 0.0005, 0.004][rng(3)];
                    let config = json!({ "time": 0.005, "min_time": min_time, "feedback": 0.0 });
                    piece.module(&id, "delay", config)
                }
                _ => piece.module(&id, "vca", json!({ "level": 0.3 })),
            };
        }
        for to in 1..count {
            if piece.modules[to].1 == "noise" {
                continue;
            }
            for cable in 0..1 + rng(3) {
                // The first from an earlier module, so sound reaches it.
                let from = rng(if cable == 0 { to } else { count });
                let port = match piece.modules[to].1 {
                    "delay" if cable > 0 && rng(4) == 0 => "time_mod",
                    _ => "audio",
                };
                piece = piece.cable_into(&format!("m{from}"), &format!("m{to}"), port);
            }
        }
        piece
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
    fn late(mut self, from: &str, to: &str) -> Self {
        self.delayed.push((from.to_string(), to.to_string()));
        self
    }

    /// Expects what the graph plans to be late: the back-edges of each loop
    /// it runs a frame at a time.
    fn late_as_planned(mut self) -> Self {
        let topology = self.graph(1).topology;
        for (to, routes) in topology.compiled_routes.iter().enumerate() {
            let in_chunks = topology.process_groups[topology.group_of[to]]
                .chunks
                .is_some();
            for route in routes.iter().filter(|route| route.delayed && !in_chunks) {
                let (from, to) = (&self.modules[route.from_module].0, &self.modules[to].0);
                self.delayed.push((from.clone(), to.clone()));
            }
        }
        self
    }

    /// The name of the audio output of `id`.
    fn output(&self, id: &str) -> &'static str {
        match self.modules.iter().find(|(m, ..)| m == id) {
            Some((_, "noise", _)) => "white",
            _ => "audio",
        }
    }

    fn graph(&self, block: usize) -> SignalGraph {
        let registry = ModuleRegistry::default();
        let modules: IndexMap<_, _> = (self.modules.iter())
            .map(|(id, kind, config)| {
                let built = registry.build(kind, 48_000, config).unwrap();
                (id.clone(), built.module)
            })
            .collect();
        let edges = (self.cables.iter())
            .map(|(from, to, port)| RoutingConnection {
                from_module: from.clone(),
                from_port: self.output(from).to_string(),
                to_module: to.clone(),
                to_port: port.to_string(),
            })
            .collect();
        let mut graph = SignalGraph::new(modules, Vec::new(), edges, MasterObservers::default());
        graph.set_block_size(block);
        graph.ensure_process_order();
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

    /// Plays the piece at every block size: each vca puts out the sum of its
    /// cables, times its level or the sum of the cables into that, and no
    /// block size changes a bit.
    fn check(&self) -> IndexMap<String, Vec<f32>> {
        let first = self.play(BLOCKS[0]);
        for (id, kind, config) in &self.modules {
            if *kind != "vca" {
                continue;
            }
            let own_level = config["level"].as_f64().unwrap_or(1.0) as f32;
            for (frame, &heard) in first[id].iter().enumerate() {
                let level = self.sum_into(id, "level", &first, frame);
                let level = level.map_or(own_level, |level| level.clamp(0.0, 1.0));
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

    /// Every module's output mixed and rendered as a document, the piece
    /// `nested` in a development or not.
    fn render(&self, nested: bool, block: usize) -> Vec<f32> {
        let mut modules: Vec<_> = (self.modules.iter())
            .map(|(id, kind, config)| json!({ "id": id, "type": kind, "config": config }))
            .collect();
        let mut cables: Vec<_> = (self.cables.iter())
            .map(|(from, to, port)| {
                json!({ "from": from, "from_port": self.output(from), "to": to, "to_port": port })
            })
            .collect();
        let mut developments = Vec::new();
        let ids = self.modules.iter().map(|(id, ..)| id);
        let mut into_mix: Vec<_> = ids
            .map(|id| json!({ "from": id, "from_port": self.output(id) }))
            .collect();
        if nested {
            for (output, (id, ..)) in into_mix.iter_mut().zip(&self.modules) {
                output["name"] = json!(id);
            }
            let definition = json!({
                "version": "1.0.0", "modules": modules, "connections": cables, "inputs": [],
                "outputs": into_mix,
            });
            developments.push(json!({ "name": "piece", "definition": definition }));
            modules = vec![json!({ "id": "inside", "type": "piece" })];
            cables = Vec::new();
            into_mix = (self.modules.iter())
                .map(|(id, ..)| json!({ "from": "inside", "from_port": id }))
                .collect();
        }
        for mut cable in into_mix {
            cable["to"] = json!("mix");
            cable["to_port"] = json!("audio");
            cables.push(cable);
        }
        modules.push(json!({ "id": "mix", "type": "vca", "config": { "level": 0.2 } }));
        modules.push(json!({ "id": "dac", "type": "dac", "config": { "soft_clip": false } }));
        cables
            .push(json!({ "from": "mix", "from_port": "audio", "to": "dac", "to_port": "audio" }));
        let document = json!({
            "version": "1.0.0", "developments": developments, "modules": modules,
            "connections": cables,
        });
        let mut engine = RenderEngine::new(48_000);
        engine.load_json(&document.to_string()).unwrap();
        engine.set_block_size(block);
        let mut out = vec![0.0; 2 * FRAMES];
        engine.render_interleaved(&mut out).unwrap();
        out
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
                let late = (self.delayed.iter()).any(|(f, t)| f == from && t == id);
                let late = usize::from(late);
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

/// A stream of numbers under each bound asked, the same for each `seed`.
fn numbers(mut seed: u64) -> impl FnMut(usize) -> usize {
    move |bound| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % bound
    }
}

#[test]
fn random_pieces_hear_every_cable_in_its_place() {
    // Loops run a frame at a time, in chunks of one frame, and in longer.
    let mut loops = [0; 3];
    for seed in 0..60 {
        let piece = Piece::random(&mut numbers(seed)).late_as_planned();
        for group in &piece.graph(1).topology.process_groups {
            if group.feedback {
                let chunk = group.chunks.as_ref().map(|chunks| chunks.frames);
                loops[chunk.map_or(0, |frames| if frames == 1 { 1 } else { 2 })] += 1;
            }
        }
        piece.check();
    }
    assert!(loops.iter().all(|&count| count > 5), "{loops:?}");
}

/// A development runs its modules as the graph around it would, so a random
/// piece sounds the same inside one.
#[test]
fn random_pieces_play_the_same_inside_a_development() {
    for seed in 0..60 {
        let piece = Piece::random(&mut numbers(seed));
        for block in [1, 37, 64, MAX_BLOCK] {
            let [flat, nested] = [false, true].map(|nested| piece.render(nested, block));
            assert!(audible(&flat), "seed {seed}");
            let differs = (flat.iter().zip(&nested)).position(|(a, b)| a.to_bits() != b.to_bits());
            assert_eq!(differs, None, "seed {seed} in blocks of {block}");
        }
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
