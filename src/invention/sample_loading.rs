//! Loading only the recordings a piece plays, before it starts.
//!
//! A sample instrument set to `loading: "as_needed"` is built with every
//! zone pending (see `crate::modules::sample_instrument::loading`) and
//! registers its control-side handle with the build it is part of. Once a
//! document is built, its runtime decides what each such instrument needs
//! ([`settle`]); for now, every zone, so it sounds as `"all"` does. The
//! runtime keeps the instruments it built by the module holding them, as
//! edits and reloads build and remove modules, and reports what they hold
//! ([`SampleLoading`]).
//!
//! Every recording it loads is in before the first frame, so nothing
//! waits once the music has started. A change that could bring another
//! zone into reach makes the instrument load all its zones before the
//! change applies ([`before_write`], [`before_change`]): an edit or a
//! reload, a note played on it directly, or a write of its `loading`. An
//! instrument built outside a
//! document's build (by an edit, a reload or on its own) loads all its
//! zones as it is built.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;

use super::state::RuntimeState;
use crate::modules::sample_instrument::loading::InstrumentLoads;

#[cfg(test)]
mod tests;

/// What a runtime's `"as_needed"` sample instruments hold. Instruments
/// that load all their recordings are not counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SampleLoading {
    /// The `"as_needed"` instruments built, each instance of a development
    /// holding one counted apart.
    pub instruments: usize,
    /// The distinct recordings their zones name, summed over instruments.
    pub recordings_named: usize,
    /// The distinct recordings they hold, or have asked to load.
    pub recordings_held: usize,
    /// Notes that met a zone whose recording had not loaded, and so played
    /// nothing. Zero unless something went wrong.
    pub missed_notes: u64,
}

/// One instrument as a build registered it: where it is in the piece
/// (`instance/inner` inside a development), and its handle.
#[derive(Clone)]
pub(crate) struct Registered {
    pub(crate) path: String,
    pub(crate) loads: Arc<InstrumentLoads>,
}

thread_local! {
    /// The builds collecting instruments on this thread, innermost last.
    static FRAMES: RefCell<Vec<Vec<Registered>>> = const { RefCell::new(Vec::new()) };
}

/// Registers an `"as_needed"` instrument being built with the build that
/// collects it; built outside any (on its own), it loads all its zones
/// now. Control thread.
pub(crate) fn register(loads: Arc<InstrumentLoads>) -> Result<(), String> {
    let path = super::seeding::module_path();
    let unclaimed = FRAMES.with(|frames| match frames.borrow_mut().last_mut() {
        Some(frame) => {
            frame.push(Registered { path, loads });
            None
        }
        None => Some(loads),
    });
    match unclaimed {
        Some(loads) => loads.fill_all(),
        None => Ok(()),
    }
}

/// Whether a build on this thread collects instruments: a build nested in
/// one leaves deciding what they load to it.
pub(crate) fn collecting() -> bool {
    FRAMES.with(|frames| !frames.borrow().is_empty())
}

/// Runs `build`, returning with what it built the instruments it
/// registered that are still built. A frame nested in another hands them
/// on to it as well.
pub(crate) fn collect<R>(build: impl FnOnce() -> R) -> (R, Vec<Registered>) {
    FRAMES.with(|frames| frames.borrow_mut().push(Vec::new()));
    let leave = Leave;
    let built = build();
    drop(leave);
    let registered = FRAMES.with(|frames| frames.borrow_mut().pop().unwrap_or_default());
    // A probe or validation build drops what it built at once.
    let registered: Vec<Registered> = (registered.into_iter())
        .filter(|entry| entry.loads.alive())
        .collect();
    FRAMES.with(|frames| {
        if let Some(outer) = frames.borrow_mut().last_mut() {
            outer.extend(registered.iter().cloned());
        }
    });
    (built, registered)
}

/// Pops a frame left by a build that panicked.
struct Leave;

impl Drop for Leave {
    fn drop(&mut self) {
        if std::thread::panicking() {
            FRAMES.with(|frames| frames.borrow_mut().pop());
        }
    }
}

/// The instruments one module of a piece holds: an instrument itself, or
/// a development instance holding some.
#[derive(Debug)]
pub(crate) struct ModuleLoads {
    instruments: Vec<(String, Arc<InstrumentLoads>)>,
}

impl ModuleLoads {
    /// The loads of `registered`, or none.
    pub(crate) fn of(registered: Vec<Registered>) -> Option<Arc<Self>> {
        (!registered.is_empty()).then(|| {
            Arc::new(Self {
                instruments: (registered.into_iter())
                    .map(|entry| (entry.path, entry.loads))
                    .collect(),
            })
        })
    }

    fn live(&self) -> impl Iterator<Item = &(String, Arc<InstrumentLoads>)> {
        self.instruments.iter().filter(|(_, loads)| loads.alive())
    }

    /// Loads every zone of every instrument it holds.
    pub(crate) fn fill_all(&self) -> Result<(), String> {
        self.live().try_for_each(|(_, loads)| loads.fill_all())
    }

    /// Whether module `id` is an instrument itself, not an instance
    /// holding some.
    fn is_instrument(&self, id: &str) -> bool {
        (self.instruments.iter()).all(|(path, _)| path == id)
    }

    fn holds_all(&self) -> bool {
        self.live().all(|(_, loads)| loads.holds_all())
    }
}

/// A runtime's `"as_needed"` instruments, by the piece's module holding
/// them. Kept with its state, and moved along as edits and reloads build
/// and remove modules.
#[derive(Debug, Clone, Default)]
pub(crate) struct SampleLoads {
    modules: IndexMap<String, Arc<ModuleLoads>>,
}

impl SampleLoads {
    /// The loads a document's build recorded, by module.
    pub(crate) fn of(modules: IndexMap<String, Arc<ModuleLoads>>) -> Self {
        Self { modules }
    }

    /// Records what module `id`, built by a change, holds. A module that
    /// takes over the instance it replaces keeps that one's instruments
    /// too, as some play on in it.
    pub(crate) fn built(&mut self, id: &str, loads: Option<&Arc<ModuleLoads>>, carried: bool) {
        let old = match carried {
            true => self.modules.get(id).cloned(),
            false => None,
        };
        let merged = match (old, loads) {
            (Some(old), Some(new)) => Some(Arc::new(ModuleLoads {
                instruments: (old.instruments.iter().chain(new.instruments.iter()))
                    .cloned()
                    .collect(),
            })),
            (old, new) => new.cloned().or(old),
        };
        match merged {
            Some(loads) => self.modules.insert(id.to_string(), loads),
            None => self.modules.shift_remove(id),
        };
    }

    /// Forgets module `id`, removed.
    pub(crate) fn removed(&mut self, id: &str) {
        self.modules.shift_remove(id);
    }

    /// What its instruments hold.
    pub(crate) fn report(&self) -> SampleLoading {
        let mut report = SampleLoading::default();
        for (_, loads) in self.modules.values().flat_map(|module| module.live()) {
            let (named, held) = loads.recordings();
            report.instruments += 1;
            report.recordings_named += named;
            report.recordings_held += held;
            report.missed_notes += loads.missed();
        }
        report
    }

    fn all(&self) -> Vec<(String, Arc<ModuleLoads>)> {
        (self.modules.iter())
            .map(|(id, loads)| (id.clone(), loads.clone()))
            .collect()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }
}

/// Builds `build` as a document's own build, recording what each module
/// built for it holds into `loads`.
pub(crate) fn module_build<R>(
    id: &str,
    loads: &mut IndexMap<String, Arc<ModuleLoads>>,
    build: impl FnOnce() -> R,
) -> R {
    let (built, registered) = collect(build);
    if let Some(module) = ModuleLoads::of(registered) {
        loads.insert(id.to_string(), module);
    }
    built
}

/// Builds `build` for a change, which loads every zone of what it builds
/// before the change applies, refusing it when one does not load. A change
/// nested in a document's build leaves that to it.
pub(crate) fn change_build<R, E>(
    build: impl FnOnce() -> Result<R, E>,
    refused: impl FnOnce(String) -> E,
) -> Result<(R, Option<Arc<ModuleLoads>>), E> {
    let outermost = !collecting();
    let (built, registered) = collect(build);
    let built = built?;
    let loads = ModuleLoads::of(registered);
    if let (true, Some(loads)) = (outermost, &loads) {
        loads.fill_all().map_err(refused)?;
    }
    Ok((built, loads))
}

/// Makes every `"as_needed"` instrument of the runtime load all its zones,
/// before a change that could bring any into reach applies. Control
/// thread; loads with no lock held.
pub(crate) fn before_change(state: &Mutex<RuntimeState>) -> Unloaded {
    let modules = state.lock().unwrap().sample_loads.all();
    fill_reached(modules, |_, _| true)
}

/// The modules whose recordings a change could not load first, each with
/// why. The change goes through only if it settles each of them.
#[derive(Debug, Default)]
#[must_use]
pub(crate) struct Unloaded(Vec<(String, String)>);

impl Unloaded {
    /// Refuses the change unless, for each module whose recordings did
    /// not load, `settles` says it removes or replaces the module or
    /// rewrites its recordings or its `loading`.
    pub(crate) fn check(self, settles: impl Fn(&str) -> bool) -> Result<(), String> {
        (self.0.into_iter()).try_for_each(|(id, error)| unloadable(&id, &error, settles(&id)))
    }
}

/// What a change does when the recordings of module `id` did not load:
/// one that settles the module (see [`Unloaded::check`]) goes through, as
/// it no longer plays them; any other is refused, naming the recording
/// and how to recover. The one place this choice is made.
fn unloadable(id: &str, error: &str, settles: bool) -> Result<(), String> {
    match settles {
        true => Ok(()),
        false => Err(format!(
            "module '{id}' could not load a recording it may now play: {error}. Restore the \
             recording, or remove or replace '{id}', or change its recordings, then try again"
        )),
    }
}

/// Records a write of `key` to module `id` that was taken: a recording
/// written to a zone of an `"as_needed"` instrument is what the zone
/// holds from then on. Control thread.
pub(crate) fn after_write(state: &Mutex<RuntimeState>, id: &str, key: &str) {
    let Some(zone) = key
        .strip_prefix("asset.")
        .and_then(|zone| zone.parse().ok())
    else {
        return;
    };
    let module = state.lock().unwrap().sample_loads.modules.get(id).cloned();
    if let Some(module) = module.filter(|module| module.is_instrument(id)) {
        module.live().for_each(|(_, loads)| loads.written(zone));
    }
}

/// Whether a write of `key` to instrument `id` settles it: it rewrites a
/// recording or the instrument's `loading`.
fn write_settles(module: &ModuleLoads, id: &str, key: &str) -> bool {
    module.is_instrument(id) && (key == "loading" || key.starts_with("asset."))
}

/// The keys of an instrument that change no note it plays.
fn changes_no_note(key: &str) -> bool {
    matches!(key, "release" | "note_off" | "level") || key.starts_with("level.")
}

/// Makes the `"as_needed"` instruments a write to `module_id`'s `key`
/// could bring more zones into reach for load all their zones before it
/// applies: a write to the module holding them, other than one of an
/// instrument's own keys that changes no note it plays. Refuses the write when a recording does not
/// load, naming it. Control thread; loads with no lock held.
pub(crate) fn before_write(
    state: &Mutex<RuntimeState>,
    module_id: &str,
    key: &str,
) -> Result<(), String> {
    let modules = {
        let state = state.lock().unwrap();
        if state.sample_loads.is_empty() {
            return Ok(());
        }
        state.sample_loads.all()
    };
    let settled = (modules.iter())
        .find(|(id, _)| id == module_id)
        .is_some_and(|(id, module)| write_settles(module, id, key));
    fill_reached(modules, |id, module| {
        written_reaches(id, module, module_id, key)
    })
    .check(|id| settled && id == module_id)
}

/// Whether a write to `module_id`'s `key` can bring a zone of the
/// instruments module `id` holds into reach. Only an instrument's own keys
/// are known to change no note: a development's may alias anything.
fn written_reaches(id: &str, module: &ModuleLoads, module_id: &str, key: &str) -> bool {
    id == module_id && !(module.is_instrument(id) && changes_no_note(key))
}

/// Loads every zone of each module `reaches` names that does not hold
/// them all yet, keeping the modules whose recordings did not load.
fn fill_reached(
    modules: Vec<(String, Arc<ModuleLoads>)>,
    reaches: impl Fn(&str, &ModuleLoads) -> bool,
) -> Unloaded {
    let mut unloaded = Unloaded::default();
    for (id, module) in modules {
        if reaches(&id, &module) && !module.holds_all() {
            if let Err(error) = module.fill_all() {
                unloaded.0.push((id, error));
            }
        }
    }
    unloaded
}

/// Loads what each `"as_needed"` instrument of a document just built needs
/// before it starts: for now, every zone. `runtime` is the document's own
/// build. Refuses the document when a recording does not load.
pub(crate) fn settle(runtime: &super::runtime::InventionRuntime) -> Result<(), String> {
    let modules = {
        let state = runtime.state.lock().unwrap();
        if state.sample_loads.is_empty() {
            return Ok(());
        }
        state.sample_loads.all()
    };
    for (_, module) in &modules {
        module.fill_all()?;
    }
    Ok(())
}
