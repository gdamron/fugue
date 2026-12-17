//! Which `"as_needed"` instruments have notes that can be known ahead, read
//! from the document alone.
//!
//! An instrument's notes are known when every signal into its `gate`,
//! `frequency` and `velocity` comes from written lanes (`step_sequencer`
//! and `cell_sequencer`), directly or through `curve` and `sustain`
//! modules and the inputs and outputs of development instances, and the
//! lanes are all stepped by outputs of one clock, whose own inputs and
//! theirs (but for the clock) are unpatched. Its `gate` must be patched:
//! an instrument played only by its `note_on` control is played live. No
//! module anywhere in the piece may write controls on its own (code, an
//! agent, a control scheduler) or choose notes at random (chance, melody,
//! a drum map). And the lanes must all be back at their first step
//! together within the preview's limit: what they play over that turn is
//! all they will ever play.

use std::collections::{HashMap, HashSet};

use crate::invention::format::{Connection, Invention, ModuleSpec};
use crate::invention::preview::MAX_SECONDS;
use crate::registry::ModuleRegistry;

/// Types that make every note of the piece unknowable ahead.
const UNKNOWABLE: &[&str] = &[
    "code",
    "agent",
    "control_scheduler",
    "chance",
    "melody",
    "drum_map",
];

/// Types a note signal passes through unchanged in kind: what goes in is
/// known, so what comes out is.
const PASSING: &[&str] = &["curve", "sustain"];

/// What a planned instrument needs: how long the piece runs before every
/// note its lanes play has come once, and which of the piece's modules play
/// it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plan {
    pub(super) seconds: f64,
    pub(super) sources: Vec<String>,
    /// The piece's module holding its clock.
    pub(super) clock: String,
}

/// A clock output's gates, in eighths of a beat apart.
fn output_eighths(port: &str) -> Option<u64> {
    Some(match port {
        "beat_x8" => 1,
        "beat_x4" => 2,
        "beat_x2" => 4,
        "beat" => 8,
        "beat_d2" => 16,
        "beat_d4" => 32,
        _ => return None,
    })
}

/// One document the instrument's signals pass through: the piece, or a
/// development's definition with the id of its instance in the document
/// above.
#[derive(Clone, Copy)]
struct Level<'a> {
    document: &'a Invention,
    registry: &'a ModuleRegistry,
    id: &'a str,
}

type Chain<'a> = Vec<Level<'a>>;

/// The plan of each instrument at one of `paths` whose notes are known
/// ahead; the others are missing.
pub(super) fn plan(
    registry: &ModuleRegistry,
    document: &Invention,
    paths: &[String],
) -> HashMap<String, Plan> {
    let top = Level {
        document,
        registry,
        id: "",
    };
    if !knowable(&top, &mut HashSet::new()) {
        return HashMap::new();
    }
    (paths.iter())
        .filter_map(|path| Some((path.clone(), plan_one(&top, path)?)))
        .collect()
}

/// Where each `sample_instrument` of `document` sits, as `instance/inner`
/// inside development instances, and whether any module's config, there
/// or in a development it plays, says `"as_needed"` (without which no
/// instrument loads as needed).
pub(super) fn instruments(registry: &ModuleRegistry, document: &Invention) -> (Vec<String>, bool) {
    let mut found = (Vec::new(), false);
    walk(registry, document, "", &mut Vec::new(), &mut found);
    found
}

fn walk<'a>(
    registry: &'a ModuleRegistry,
    document: &'a Invention,
    prefix: &str,
    within: &mut Vec<&'a str>,
    found: &mut (Vec<String>, bool),
) {
    for spec in &document.modules {
        found.1 |= says_as_needed(&spec.config);
        let path = format!("{prefix}{}", spec.id);
        if spec.module_type == "sample_instrument" {
            found.0.push(path);
            continue;
        }
        let kind = spec.module_type.as_str();
        match registry.development(kind) {
            Some(factory) if !within.contains(&kind) => {
                within.push(kind);
                let prefix = format!("{path}/");
                walk(
                    &factory.registry,
                    &factory.definition,
                    &prefix,
                    within,
                    found,
                );
                within.pop();
            }
            _ => {}
        }
    }
}

fn says_as_needed(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(text) => text == "as_needed",
        serde_json::Value::Array(items) => items.iter().any(says_as_needed),
        serde_json::Value::Object(map) => map.values().any(says_as_needed),
        _ => false,
    }
}

/// Whether no module of `level`, nor of a development it plays, makes
/// notes unknowable; `seen` holds the developments already looked at.
fn knowable<'a>(level: &Level<'a>, seen: &mut HashSet<&'a str>) -> bool {
    level.document.modules.iter().all(|spec| {
        let kind = spec.module_type.as_str();
        if UNKNOWABLE.contains(&kind) {
            return false;
        }
        // The planning copy keeps a development whole: one that records or
        // streams would do so twice.
        if !level.id.is_empty() && kind != "dac" && level.registry.is_sink(kind) {
            return false;
        }
        match level.registry.development(kind) {
            Some(factory) if seen.insert(kind) => knowable(
                &Level {
                    document: &factory.definition,
                    registry: &factory.registry,
                    id: kind,
                },
                seen,
            ),
            _ => true,
        }
    })
}

fn plan_one(top: &Level<'_>, path: &str) -> Option<Plan> {
    let mut chain = vec![*top];
    let mut parts = path.split('/').peekable();
    let mut instrument = None;
    while let Some(id) = parts.next() {
        let level = *chain.last()?;
        let spec = find(level.document, id)?;
        if parts.peek().is_none() {
            instrument = Some(spec.id.as_str());
            break;
        }
        let factory = level.registry.development(&spec.module_type)?;
        chain.push(Level {
            document: &factory.definition,
            registry: &factory.registry,
            id: spec.id.as_str(),
        });
    }
    let instrument = instrument?;
    let mut tracer = Tracer::default();
    if !tracer.feeds(&chain, instrument, Some("gate"))? {
        return None;
    }
    tracer.feeds(&chain, instrument, Some("frequency"))?;
    tracer.feeds(&chain, instrument, Some("velocity"))?;
    tracer.plan()
}

fn find<'a>(document: &'a Invention, id: &str) -> Option<&'a ModuleSpec> {
    document.modules.iter().find(|spec| spec.id == id)
}

fn port_is(port: Option<&str>, wanted: Option<&str>) -> bool {
    match (port, wanted) {
        (Some(port), Some(wanted)) => port == wanted,
        _ => true,
    }
}

fn into<'a>(document: &'a Invention, id: &'a str) -> impl Iterator<Item = &'a Connection> {
    (document.connections.iter()).filter(move |connection| connection.to == id)
}

/// One lane: the turn it takes before it plays its first step again, after
/// what it plays once only, both in eighths of a beat.
struct Lane {
    once: u64,
    turn: u64,
}

/// The lanes and clock found tracing an instrument's signals.
#[derive(Default)]
struct Tracer {
    lanes: Vec<Lane>,
    /// The clock: where it is, and its tempo.
    clock: Option<(String, f64)>,
    sources: HashSet<String>,
    /// What is being traced now, by path and port: met again, the signal
    /// feeds back into itself.
    tracing: HashSet<(String, Option<String>)>,
}

impl Tracer {
    /// Traces what feeds `port` (any port when `None`) of module `id` in
    /// the innermost document of `chain`: `Some(true)` when something does
    /// and all of it is known, `Some(false)` when nothing does, `None` when
    /// any of it is unknowable.
    fn feeds(&mut self, chain: &Chain<'_>, id: &str, port: Option<&str>) -> Option<bool> {
        let key = (
            format!("into {}", path_of(chain, id)),
            port.map(str::to_string),
        );
        if !self.tracing.insert(key.clone()) {
            return None;
        }
        let fed = self.feeds_once(chain, id, port);
        self.tracing.remove(&key);
        fed
    }

    fn feeds_once(&mut self, chain: &Chain<'_>, id: &str, port: Option<&str>) -> Option<bool> {
        let level = *chain.last()?;
        let mut fed = false;
        for connection in into(level.document, id) {
            if port_is(connection.to_port.as_deref(), port) {
                fed = true;
                self.source(chain, &connection.from, connection.from_port.as_deref())?;
            }
        }
        if chain.len() > 1 {
            let outer: Chain<'_> = chain[..chain.len() - 1].to_vec();
            for input in level.document.inputs.iter().filter(|input| input.to == id) {
                if port_is(Some(&input.to_port), port) {
                    fed = true;
                    self.feeds(&outer, level.id, Some(&input.name))?;
                }
            }
        }
        Some(fed)
    }

    /// Traces output `port` of module `id` of the innermost document.
    fn source(&mut self, chain: &Chain<'_>, id: &str, port: Option<&str>) -> Option<()> {
        let key = (
            format!("from {}", path_of(chain, id)),
            port.map(str::to_string),
        );
        if !self.tracing.insert(key.clone()) {
            return None;
        }
        let traced = self.source_once(chain, id, port);
        self.tracing.remove(&key);
        traced
    }

    fn source_once(&mut self, chain: &Chain<'_>, id: &str, port: Option<&str>) -> Option<()> {
        let level = *chain.last()?;
        let spec = find(level.document, id)?;
        self.sources.insert(top_id(chain, id));
        let kind = spec.module_type.as_str();
        if kind == "step_sequencer" || kind == "cell_sequencer" {
            return self.lane(chain, spec);
        }
        if PASSING.contains(&kind) {
            return self.feeds(chain, id, None).map(drop);
        }
        let (factory, port) = (level.registry.development(kind)?, port?);
        let output = (factory.definition.outputs.iter()).find(|output| output.name == port)?;
        let mut inner = chain.clone();
        inner.push(Level {
            document: &factory.definition,
            registry: &factory.registry,
            id: spec.id.as_str(),
        });
        self.source(&inner, &output.from, Some(&output.from_port))
    }

    /// A lane: only its clock may be patched, from a clock.
    fn lane(&mut self, chain: &Chain<'_>, spec: &ModuleSpec) -> Option<()> {
        if configured_by_instance(chain, &spec.id) {
            return None;
        }
        let level = *chain.last()?;
        let mut eighths = None;
        for connection in into(level.document, &spec.id) {
            if connection.to_port.as_deref() != Some("clock") || eighths.is_some() {
                return None;
            }
            eighths = Some(self.clock(chain, &connection.from, connection.from_port.as_deref())?);
        }
        if chain.len() > 1 {
            let inputs = level.document.inputs.iter();
            for input in inputs.filter(|input| input.to == spec.id) {
                if input.to_port != "clock" || eighths.is_some() {
                    return None;
                }
                let outer: Chain<'_> = chain[..chain.len() - 1].to_vec();
                eighths = Some(self.clock_into(&outer, level.id, &input.name)?);
            }
        }
        let (once, turn) = steps(spec)?;
        let eighths = eighths?;
        self.lanes.push(Lane {
            once: once * eighths,
            turn: turn * eighths,
        });
        Some(())
    }

    /// The clock feeding input `port` of module `id`: its output's gates
    /// apart, in eighths of a beat.
    fn clock_into(&mut self, chain: &Chain<'_>, id: &str, port: &str) -> Option<u64> {
        let level = *chain.last()?;
        let mut found = None;
        for connection in into(level.document, id) {
            if connection.to_port.as_deref() == Some(port) {
                if found.is_some() {
                    return None;
                }
                found =
                    Some(self.clock(chain, &connection.from, connection.from_port.as_deref())?);
            }
        }
        if chain.len() > 1 {
            let inputs = level.document.inputs.iter();
            for input in inputs.filter(|input| input.to == id && input.to_port == port) {
                if found.is_some() {
                    return None;
                }
                let outer: Chain<'_> = chain[..chain.len() - 1].to_vec();
                found = Some(self.clock_into(&outer, level.id, &input.name)?);
            }
        }
        found
    }

    /// Output `port` of module `id`, which must be a clock's gates or a
    /// development's output carrying them.
    fn clock(&mut self, chain: &Chain<'_>, id: &str, port: Option<&str>) -> Option<u64> {
        let level = *chain.last()?;
        let spec = find(level.document, id)?;
        let port = port?;
        if spec.module_type == "clock" {
            if configured_by_instance(chain, id) {
                return None;
            }
            let unpatched = into(level.document, id).next().is_none()
                && (chain.len() == 1 || !level.document.inputs.iter().any(|i| i.to == id));
            let bpm = match spec.config.get("bpm") {
                None => 120.0,
                Some(bpm) => bpm.as_f64()?,
            };
            if !unpatched || !bpm.is_finite() || bpm <= 0.0 {
                return None;
            }
            let at = path_of(chain, id);
            match &self.clock {
                Some((clock, _)) if *clock != at => return None,
                _ => self.clock = Some((at, bpm)),
            }
            return output_eighths(port);
        }
        let factory = level.registry.development(&spec.module_type)?;
        let output = (factory.definition.outputs.iter()).find(|output| output.name == port)?;
        let mut inner = chain.clone();
        inner.push(Level {
            document: &factory.definition,
            registry: &factory.registry,
            id: spec.id.as_str(),
        });
        self.clock(&inner, &output.from, Some(&output.from_port))
    }

    /// The plan, when the lanes turn together within the preview's limit.
    fn plan(self) -> Option<Plan> {
        let (clock, bpm) = self.clock?;
        let clock = clock.split('/').next()?.to_string();
        let once = self.lanes.iter().map(|lane| lane.once).max()?;
        let mut turn: u64 = 1;
        for lane in &self.lanes {
            turn = lcm(turn, lane.turn.max(1))?;
        }
        let eighths = once.checked_add(turn)?;
        let seconds = eighths as f64 / 8.0 * 60.0 / bpm;
        (seconds <= MAX_SECONDS as f64).then(|| Plan {
            seconds,
            sources: self.sources.into_iter().collect(),
            clock,
        })
    }
}

/// The keys that decide how long a lane or a clock takes to turn.
const TIMING: &[&str] = &["step_count", "mode", "cells", "follow_cell_length", "bpm"];

/// Whether module `id` of the innermost document of `chain` may start
/// timed otherwise than its config says: a control reaching one of its
/// timing keys is set by an instance's config (or by an outer instance's,
/// through an alias), or starts within a range its alias declares. What
/// the module plays is the copy's to find; only its timing is read here.
fn configured_by_instance(chain: &Chain<'_>, id: &str) -> bool {
    use crate::invention::format::DevelopmentControl;
    // An alias holds its start within its range, or maps it onto its
    // target's: it starts its target, set or not.
    let starts = |alias: &DevelopmentControl, set: &HashSet<&str>| {
        set.contains(alias.name.as_str()) || alias.range.is_some() || alias.target_range.is_some()
    };
    let mut configured: HashSet<&str> = HashSet::new();
    for pair in chain.windows(2) {
        let (outer, inner) = (pair[0], pair[1]);
        let Some(instance) = find(outer.document, inner.id) else {
            return true;
        };
        // What the outer aliases start on this instance, then the
        // instance's own config.
        let mut next: HashSet<&str> = (outer.document.controls.iter())
            .filter(|alias| alias.module == inner.id && starts(alias, &configured))
            .map(|alias| alias.control.as_str())
            .collect();
        if let Some(config) = instance.config.as_object() {
            next.extend(config.keys().map(String::as_str));
        }
        configured = next;
    }
    let Some(level) = chain.last() else {
        return true;
    };
    (level.document.controls.iter()).any(|alias| {
        alias.module == id && TIMING.contains(&alias.control.as_str()) && starts(alias, &configured)
    })
}

/// The piece's module that holds module `id` of the innermost document.
fn top_id(chain: &Chain<'_>, id: &str) -> String {
    match chain.get(1) {
        Some(level) => level.id.to_string(),
        None => id.to_string(),
    }
}

fn path_of(chain: &Chain<'_>, id: &str) -> String {
    let mut path: Vec<&str> = chain.iter().skip(1).map(|level| level.id).collect();
    path.push(id);
    path.join("/")
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

fn lcm(a: u64, b: u64) -> Option<u64> {
    (a / gcd(a, b)).checked_mul(b)
}

/// A lane's steps played once only before it turns, and its turn: a looping
/// lane turns every cycle; one playing once is silent after it, so all of
/// it plays once and it turns on silence.
fn steps(spec: &ModuleSpec) -> Option<(u64, u64)> {
    let config = &spec.config;
    let count = |default: usize| match config.get("step_count") {
        None => Some(default as u64),
        Some(value) => value.as_u64().filter(|count| *count > 0),
    };
    let one_shot = config.get("mode").and_then(|mode| mode.as_str()) == Some("one_shot");
    let (cycle, cells): (u64, Vec<u64>) = if spec.module_type == "step_sequencer" {
        let cycle = count(crate::modules::step_sequencer::DEFAULT_STEPS)?;
        (cycle, vec![cycle])
    } else {
        let lengths = cell_lengths(config.get("cells"))?;
        let follow = config.get("follow_cell_length").and_then(|f| f.as_bool()) == Some(true);
        let step_count = count(crate::modules::cell_sequencer::DEFAULT_STEPS)?;
        let cycles: Vec<u64> = match follow {
            true => lengths.iter().map(|length| (*length).max(1)).collect(),
            false => vec![step_count; lengths.len().max(1)],
        };
        let mut cycle: u64 = 1;
        for each in &cycles {
            cycle = lcm(cycle, *each)?;
        }
        (cycle, cycles)
    };
    match one_shot {
        true => Some((cells.iter().sum(), 1)),
        false => Some((0, cycle)),
    }
}

/// The length of each cell of a `cells` config, written as an array or as
/// its JSON text.
fn cell_lengths(cells: Option<&serde_json::Value>) -> Option<Vec<u64>> {
    let text = match cells? {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let bank = crate::modules::cell_sequencer::parse_sequence_bank_json(&text).ok()?;
    Some(bank.iter().map(|cell| cell.len() as u64).collect())
}
