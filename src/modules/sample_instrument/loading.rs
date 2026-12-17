//! When a sample instrument loads its recordings: `loading` is `"all"` (the
//! default: every zone's recording loads as the instrument is built) or
//! `"as_needed"` (only the zones the piece can reach load before it
//! starts, the rest when a change brings them into reach).
//!
//! An `"as_needed"` instrument is built with every zone pending: an empty
//! buffer, so building it decodes nothing. The runtime that built it then
//! loads what it needs through [`InstrumentLoads`], the instrument's
//! control-side handle (see `crate::invention::sample_loading`): each zone
//! it fills is the zone's own recording, decoded and loop-scaled on the
//! control thread and handed to the instrument through a ring of its own,
//! which it takes from before each block and before a note written to it,
//! handing back the empty buffer it replaces to be freed on the control
//! side. The ring reaches the instrument wherever it is, inside a
//! development too, whose inner controls only the development may write.
//! A note that reaches a zone still pending plays nothing and is counted as
//! missed; the runtime loads ahead so that none is.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use crate::audio_thread::ControlLock;
use crate::control_request::RtValue;
use crate::modules::sample_loading::AssetLoader;
use crate::payload::Shared;
use crate::spsc::{Consumer, Producer, Ring};

use super::controls::{zone_audio, LoopSpec, ZoneAudio, ZoneSpec};

/// The `loading` choices, in the order the control's positions name them.
pub(super) const CHOICES: &[&str] = &["all", "as_needed"];

/// When an instrument loads its recordings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Loading {
    #[default]
    All,
    AsNeeded,
}

impl Loading {
    /// The `loading` value `value` names, or why it names none.
    pub(super) fn parse(value: Option<&serde_json::Value>) -> Result<Self, String> {
        match value {
            None | Some(serde_json::Value::Null) => Ok(Self::All),
            Some(serde_json::Value::String(text)) if text == "all" => Ok(Self::All),
            Some(serde_json::Value::String(text)) if text == "as_needed" => Ok(Self::AsNeeded),
            Some(other) => Err(format!(
                "'loading' must be \"all\" or \"as_needed\", not {other}"
            )),
        }
    }

    /// The control's value for it.
    pub(super) fn value(self) -> RtValue {
        RtValue::U32(self as u32)
    }
}

/// What an `"as_needed"` instrument shares with its control-side handle:
/// which zones a note has reached, and how many notes met a zone still
/// pending.
#[derive(Debug)]
pub(crate) struct LoadingState {
    reached: Box<[AtomicBool]>,
    missed: AtomicU64,
}

impl LoadingState {
    fn new(zones: usize) -> Self {
        Self {
            reached: (0..zones).map(|_| AtomicBool::new(false)).collect(),
            missed: AtomicU64::new(0),
        }
    }

    /// A note reached zone `zone`. Audio thread: a relaxed store.
    pub(super) fn reach(&self, zone: usize) {
        if let Some(reached) = self.reached.get(zone) {
            reached.store(true, Ordering::Relaxed);
        }
    }

    /// A note met a zone still pending. Audio thread: a relaxed add.
    pub(super) fn miss(&self) {
        self.missed.fetch_add(1, Ordering::Relaxed);
    }
}

/// One zone's recording, as the handle loads it.
struct ZoneSource {
    asset: String,
    loop_spec: Option<LoopSpec>,
}

/// A zone filled: its index and its audio.
type Fill = (usize, Shared<ZoneAudio>);

/// The instrument's end of its fills: what the handle loaded, and where
/// the pending audio each replaces goes back. Audio thread: popping and
/// pushing take no lock and allocate nothing.
pub(super) struct Fills {
    filled: Consumer<Fill>,
    replaced: Producer<Shared<ZoneAudio>>,
}

impl Fills {
    /// The next zone filled, if any.
    pub(super) fn next(&mut self) -> Option<Fill> {
        self.filled.pop()
    }

    /// Hands back the audio a fill replaced. The ring holds a place for
    /// each zone, and each zone is filled once, so it always has room;
    /// were it full, the value would be leaked rather than freed here.
    pub(super) fn give_back(&mut self, audio: Shared<ZoneAudio>) {
        if let Err(audio) = self.replaced.push(audio) {
            std::mem::forget(audio);
        }
    }
}

/// An `"as_needed"` instrument's control-side handle: loads its zones'
/// recordings on the calling (control) thread and hands them to the
/// instrument, and reports what it holds.
// What it reports is read by the runtime loading for it.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct InstrumentLoads {
    state: Arc<LoadingState>,
    loader: AssetLoader,
    zones: Vec<ZoneSource>,
    /// Which zones have been filled, with the ring the fills go through.
    held: ControlLock<(Vec<bool>, Producer<Fill>)>,
    /// The pending audio the instrument handed back, freed here.
    replaced: Arc<Ring<Shared<ZoneAudio>>>,
}

impl std::fmt::Debug for InstrumentLoads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstrumentLoads")
            .field("zones", &self.zones.len())
            .finish_non_exhaustive()
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl InstrumentLoads {
    /// The handle of an instrument built from `specs` at `sample_rate`,
    /// with the state and the end of the fills the instrument keeps.
    pub(super) fn new(
        specs: &[ZoneSpec],
        sample_rate: u32,
    ) -> (Arc<Self>, Arc<LoadingState>, Fills) {
        let state = Arc::new(LoadingState::new(specs.len()));
        let zones = specs
            .iter()
            .map(|spec| ZoneSource {
                asset: spec.asset.clone(),
                loop_spec: spec.loop_spec,
            })
            .collect();
        let filled = Ring::with_capacity(specs.len());
        let replaced = Ring::with_capacity(specs.len());
        let fills = Fills {
            filled: Consumer::claim(filled.clone()),
            replaced: Producer::claim(replaced.clone()),
        };
        let loads = Self {
            state: state.clone(),
            loader: AssetLoader::current(sample_rate),
            zones,
            held: ControlLock::new((vec![false; specs.len()], Producer::claim(filled))),
            replaced,
        };
        (Arc::new(loads), state, fills)
    }

    /// Whether the instrument it loads for is still built: a build that
    /// was only a probe drops it at once.
    pub(crate) fn alive(&self) -> bool {
        Arc::strong_count(&self.state) > 1
    }

    /// How many zones it has.
    pub(crate) fn zone_count(&self) -> usize {
        self.zones.len()
    }

    /// Which zones a note has reached so far.
    pub(crate) fn reached(&self) -> Vec<bool> {
        (self.state.reached.iter())
            .map(|reached| reached.load(Ordering::Relaxed))
            .collect()
    }

    /// Notes that met a zone still pending.
    pub(crate) fn missed(&self) -> u64 {
        self.state.missed.load(Ordering::Relaxed)
    }

    /// The distinct recordings its zones name, and those it holds.
    pub(crate) fn recordings(&self) -> (usize, usize) {
        let (held, _) = &*self.held.lock().unwrap();
        let named: HashSet<&str> = self.zones.iter().map(|z| z.asset.as_str()).collect();
        let holding: HashSet<&str> = (self.zones.iter().zip(held.iter()))
            .filter(|(_, held)| **held)
            .map(|(zone, _)| zone.asset.as_str())
            .collect();
        (named.len(), holding.len())
    }

    /// Records that `zone` holds a recording written to it (`asset.N`),
    /// so no later fill loads the one it was built with.
    pub(crate) fn written(&self, zone: usize) {
        if let Some(held) = self.held.lock().unwrap().0.get_mut(zone) {
            *held = true;
        }
    }

    /// Whether every zone is held.
    pub(crate) fn holds_all(&self) -> bool {
        self.held.lock().unwrap().0.iter().all(|held| *held)
    }

    /// Loads every zone `wanted` says, and not yet held, refusing at the
    /// first recording that does not load, naming it. Control thread: each
    /// zone decodes here, then swaps in at the instrument's next block.
    pub(crate) fn fill(&self, wanted: &[bool]) -> Result<(), String> {
        // What the instrument handed back is freed here, off its thread.
        while self.replaced.pop().is_some() {}
        let mut guard = self.held.lock().unwrap();
        let (held, filled) = &mut *guard;
        for (zone, source) in self.zones.iter().enumerate() {
            if held[zone] || !wanted.get(zone).copied().unwrap_or(true) {
                continue;
            }
            let audio = zone_audio(&self.loader, &source.asset, source.loop_spec.as_ref())
                .map_err(|error| format!("zones[{zone}]: {error}"))?;
            // A place for every zone, each filled once: never full.
            if filled.push((zone, Shared::new(audio))).is_err() {
                return Err(format!("zones[{zone}]: the instrument's fills are full"));
            }
            held[zone] = true;
        }
        Ok(())
    }

    /// Loads every zone not yet held.
    pub(crate) fn fill_all(&self) -> Result<(), String> {
        self.fill(&vec![true; self.zones.len()])
    }
}

/// Refuses a zone whose recording cannot be found, naming it, without
/// decoding it: a missing recording refuses an `"as_needed"` piece as it
/// does any other, whether a note reaches it or not. Only a file on disk
/// can be checked here; a recording the host provides (the browser
/// engine's) or fetches is checked as it loads.
pub(super) fn check_present(specs: &[ZoneSpec]) -> Result<(), String> {
    for (index, spec) in specs.iter().enumerate() {
        check_one(&spec.asset).map_err(|error| format!("zones[{index}]: {error}"))?;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn check_one(asset: &str) -> Result<(), String> {
    let source = crate::modules::sample_loading::resolve_source(asset)?;
    if source.starts_with("https://") || source.starts_with("http://") {
        return Ok(());
    }
    std::fs::metadata(&source)
        .map(drop)
        .map_err(|error| format!("Failed to open sample '{source}': {error}"))
}

#[cfg(target_arch = "wasm32")]
fn check_one(_asset: &str) -> Result<(), String> {
    Ok(())
}
