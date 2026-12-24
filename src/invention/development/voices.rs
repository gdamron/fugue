//! A development instance that plays several voices of its development.
//!
//! `"voice_count": N` on an instance of a development builds N copies of
//! it behind voice allocation, as a piece would wire them by hand: a
//! `divisi` gives the notes out (`frequency`, `gate` and `velocity`, those
//! of them the development takes), every other input and every control
//! reaches every voice, and each output is the sum of the voices' (one
//! mixer per output name, each voice at level 1 and centered, as the
//! hand-wired piece sums them: the mixer's equal-power center, about 3 dB
//! under the voice alone). An allocated input the piece leaves unwired
//! reads 0 in every voice, as it reaches a plain instance's inner modules
//! (an exposed input counts as wired inside a development).
//! `"reuse_pitch": true` beside it is `divisi`'s own key, passed on.
//!
//! The instance is still the one module the document names. Core builds it
//! as a development of its own making around the voices, which nothing
//! registers as a development of the document: a timed reload, which
//! refuses changes to a document's development definitions, never sees it,
//! and changing the count is a change to one instance's config. Its inner
//! ids are never shown: a load warning a voice reports is said once, as
//! the instance's own, and a refusal names the instance. Every module it
//! builds goes through the registry the instance was built with, so a host
//! that counts what its registry builds counts the voices too.
//!
//! This is the only key that replicates modules (see the module design
//! guide, `docs/module-design.md`): the copies are identical by
//! construction, so no routing is hidden that the document could have said
//! differently.

use std::error::Error;
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

use super::DevelopmentFactory;
use crate::factory::{ModuleBuildResult, ModuleFactory};
use crate::invention::load_warnings::{self, Warning};
use crate::invention::reload::LoadedDevelopments;
use crate::modules::divisi::MAX_VOICES;
use crate::Invention;

/// How many voices of a development an instance plays.
pub(crate) const VOICE_COUNT: &str = "voice_count";
/// Whether a repeated pitch goes back to the voice still holding it
/// (`divisi`'s key, taken only beside [`VOICE_COUNT`]).
pub(crate) const REUSE_PITCH: &str = "reuse_pitch";
/// The keys an instance's config may hold beside its exposed controls.
pub(crate) const RESERVED: [&str; 2] = [VOICE_COUNT, REUSE_PITCH];

/// The inputs `divisi` gives out to the voices; every other reaches all.
const ALLOCATED: [&str; 3] = ["frequency", "gate", "velocity"];

/// What an instance's config asks of its voices.
pub(super) struct Voices {
    count: usize,
    reuse_pitch: Option<bool>,
    /// The rest of the config: each voice's own.
    each: Map<String, Value>,
}

/// The voices `config` asks development `name` (defined by `definition`)
/// for; `None` when it asks for none, and the instance builds as one.
/// Refuses a count or a `reuse_pitch` the instance cannot play, naming the
/// key (the build names the instance).
pub(super) fn requested(
    name: &str,
    definition: &Invention,
    config: &Value,
) -> Result<Option<Voices>, String> {
    let Some(map) = config.as_object() else {
        return Ok(None);
    };
    let exposes = |key: &str| definition.controls.iter().any(|alias| alias.name == key);
    let Some(count) = map.get(VOICE_COUNT) else {
        return match map.contains_key(REUSE_PITCH) && !exposes(REUSE_PITCH) {
            // A development's own control of that name is set as any other.
            false => Ok(None),
            true => Err(format!(
                "{REUSE_PITCH} is taken only beside {VOICE_COUNT}: it says whether a voice \
                 still holding a pitch plays it again"
            )),
        };
    };
    for key in RESERVED {
        if map.contains_key(key) && exposes(key) {
            return Err(format!(
                "development '{name}' exposes a control named {key}, so an instance cannot \
                 also take {key} for its voices; rename the control to play voices of it"
            ));
        }
    }
    let count = count
        .as_f64()
        .filter(|count| count.fract() == 0.0 && (1.0..=MAX_VOICES as f64).contains(count))
        .ok_or_else(|| {
            format!(
                "{VOICE_COUNT} must be a whole number from 1 to {MAX_VOICES}, the most voices \
                 divisi gives notes to; got {count}"
            )
        })? as usize;
    let takes_notes = (definition.inputs.iter()).any(|input| ALLOCATED.contains(&&*input.name));
    if !takes_notes {
        return Err(format!(
            "{VOICE_COUNT} gives each voice of development '{name}' its own notes through \
             frequency, gate and velocity inputs, and '{name}' takes none of them"
        ));
    }
    let reuse_pitch = match map.get(REUSE_PITCH) {
        None => None,
        Some(Value::Bool(reuse)) => Some(*reuse),
        Some(other) => {
            return Err(format!("{REUSE_PITCH} must be true or false; got {other}"));
        }
    };
    let mut each = map.clone();
    for key in RESERVED {
        each.remove(key);
    }
    Ok(Some(Voices {
        count,
        reuse_pitch,
        each,
    }))
}

/// Builds `voices` of `factory`'s development as one instance (see the
/// module docs).
pub(super) fn build(
    factory: &DevelopmentFactory,
    sample_rate: u32,
    voices: Voices,
) -> Result<ModuleBuildResult, Box<dyn Error>> {
    let definition = wrapper(&factory.definition, &factory.name, &voices)?;
    // The voices build from the instance's own registry, under the
    // development's own name, with what its other instances share.
    let mut registry = factory.registry.clone();
    let voice = factory.rebuilt_with(factory.registry.clone());
    registry.register_boxed(factory.name.clone(), Arc::new(voice));
    let registered = factory.registered.lock().unwrap().clone();
    let wrapper = DevelopmentFactory {
        name: factory.name.clone(),
        definition,
        registry,
        registered: Arc::new(Mutex::new(registered)),
        loaded: Arc::new(LoadedDevelopments::default()),
        held_starts: Default::default(),
        probed: Default::default(),
        config_keys: Default::default(),
    };
    let (built, warnings) = load_warnings::collected(|| wrapper.build(sample_rate, &Value::Null));
    let mut said: Vec<Warning> = Vec::new();
    for mut warning in warnings {
        // Every voice says it alike: once, as the instance's.
        if !warning.modules.is_empty() {
            warning.modules.remove(0);
        }
        if !said.contains(&warning) {
            said.push(warning);
        }
    }
    said.into_iter().for_each(load_warnings::warn);
    let mut built = built.map_err(|error| as_the_instance(&error.to_string()))?;
    let outputs = names(factory.definition.outputs.iter().map(|o| &o.name)).len();
    let definition = fingerprint(&factory.definition);
    super::carry::mark_voiced(&mut built, (voices.count, outputs), definition);
    Ok(built)
}

/// The definition an instance playing `voices` of development `name`
/// (defined by `voice`) builds.
fn wrapper(voice: &Invention, name: &str, voices: &Voices) -> Result<Invention, Box<dyn Error>> {
    let count = voices.count;
    let mut allocator = json!({ "voice_count": count });
    if let Some(reuse) = voices.reuse_pitch {
        allocator[REUSE_PITCH] = json!(reuse);
    }
    let mut modules = vec![json!({ "id": "div", "type": "divisi", "config": allocator })];
    let mut connections = Vec::new();
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut controls = Vec::new();
    let each = (!voices.each.is_empty()).then(|| Value::Object(voices.each.clone()));
    for v in 0..count {
        let mut spec = json!({ "id": format!("voice{v}"), "type": name });
        if let Some(each) = &each {
            spec["config"] = each.clone();
        }
        modules.push(spec);
    }
    for input in names(voice.inputs.iter().map(|input| &input.name)) {
        if ALLOCATED.contains(&input) {
            inputs.push(json!({ "name": input, "to": "div", "to_port": input }));
            for v in 0..count {
                connections.push(json!({
                    "from": "div", "from_port": format!("{input}.{v}"),
                    "to": format!("voice{v}"), "to_port": input
                }));
            }
        } else {
            for v in 0..count {
                inputs.push(json!({ "name": input, "to": format!("voice{v}"), "to_port": input }));
            }
        }
    }
    for (o, output) in names(voice.outputs.iter().map(|output| &output.name))
        .into_iter()
        .enumerate()
    {
        let sum = format!("sum{o}");
        modules.push(json!({
            "id": sum, "type": "mixer",
            "config": { "channel_count": count, "levels": vec![1.0; count], "master": 1.0 }
        }));
        for v in 0..count {
            connections.push(json!({
                "from": format!("voice{v}"), "from_port": output,
                "to": sum, "to_port": format!("audio.{v}")
            }));
        }
        outputs.push(json!({ "name": output, "from": sum, "from_port": "audio_left" }));
    }
    for control in names(voice.controls.iter().map(|control| &control.name)) {
        for v in 0..count {
            controls.push(
                json!({ "name": control, "module": format!("voice{v}"), "control": control }),
            );
        }
    }
    let definition = json!({
        "version": voice.version,
        "modules": modules,
        "connections": connections,
        "inputs": inputs,
        "outputs": outputs,
        "controls": controls,
    });
    Ok(serde_json::from_value(definition)?)
}

/// Each of `names` once, in the order first given.
fn names<'a>(names: impl Iterator<Item = &'a String>) -> Vec<&'a str> {
    let mut unique: Vec<&str> = Vec::new();
    for name in names {
        if !unique.contains(&name.as_str()) {
            unique.push(name);
        }
    }
    unique
}

/// A refusal from inside the voices, said as the instance's: every voice
/// builds alike, so the first one's says it, without its generated id.
pub(super) fn as_the_instance(error: &str) -> String {
    // A payload (a sequence, a melody) reaches one inner control, so it
    // cannot reach every voice; the refusal would name two voices.
    if let Some(rest) = error.strip_prefix("Development control '") {
        if let Some((control, said)) = rest.split_once("': ") {
            if said.starts_with("a payload control reaches exactly one inner control") {
                return format!(
                    "control '{control}' carries a payload, which reaches one inner control \
                     only, so an instance cannot play several voices of it"
                );
            }
        }
    }
    let Some(rest) = error.strip_prefix("module '") else {
        return error.to_string();
    };
    match rest.split_once("': ") {
        Some((id, said)) if generated(id) => said.to_string(),
        _ => error.to_string(),
    }
}

/// Whether `id` names a module the wrapper made.
fn generated(id: &str) -> bool {
    let numbered = |prefix: &str| {
        id.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    id == "div" || numbered("voice") || numbered("sum")
}

/// A fingerprint of `definition`, for telling whether two instances' voices
/// play the same one: of what it builds alone, however its whole numbers are
/// spelled (`1.0` or `1`), as a reload calls two such definitions the same
/// and builds later instances from the one last sent.
pub(super) fn fingerprint(definition: &crate::Invention) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_value(definition.as_built())
        .map(|value| crate::module_config::spelled_whole(value).to_string())
        .unwrap_or_default()
        .hash(&mut hasher);
    hasher.finish()
}
