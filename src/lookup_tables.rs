//! The lookup tables modules read, each built once per process.
//!
//! A module that reads a table builds it as the module is built, on the
//! thread that builds the module, the first time any module does, so its
//! `process()` never builds one. A native host builds modules on a control
//! thread, away from its audio thread. A host that builds modules on its audio
//! thread (a browser's AudioWorklet builds an edit between two renders)
//! would hear that first build, so it readies the tables before it plays:
//! [`ready`] builds every table where it is called, and [`part`] with
//! [`provide`] moves them from another instance of the same engine, which
//! computes them a small part at a time, to this one. A table is always
//! built from its parts' values, so a provided table holds exactly the
//! values one built here would.
//!
//! Every table is a [`Table`] listed in [`ALL`]. The tests hold that no
//! module built after [`ready`] builds a table, that no module's
//! `process()` builds or first reads one even where nothing readied them
//! (checked in a process of its own), and that the modules' code keeps no
//! other lazily built static.

use std::fmt;
use std::sync::OnceLock;

/// What a table holds and how its values are computed.
pub(crate) trait Lookup: Sized + Send + Sync + 'static {
    /// The parts its values are computed in, each a small piece of the
    /// work, so a host can compute them between other work.
    fn parts() -> usize {
        1
    }

    /// Its values: every part's, end to end.
    fn len() -> usize;

    /// Appends part `index`'s values to `out`.
    fn write_part(index: usize, out: &mut Vec<f32>);

    /// The table from its values, every part's end to end (`len()` of
    /// them).
    fn from_values(values: Vec<f32>) -> Self;

    /// Its values, as [`Lookup::from_values`] takes them.
    #[cfg(test)]
    fn to_values(&self) -> Vec<f32>;
}

/// A lookup table, built on first use from its parts' values, or given
/// them by [`provide`].
pub(crate) struct Table<T> {
    cell: OnceLock<T>,
    /// Times it was read, in this process (see the process tests).
    #[cfg(test)]
    reads: std::sync::atomic::AtomicUsize,
}

impl<T: Lookup> Table<T> {
    pub(crate) const fn new() -> Self {
        Self {
            cell: OnceLock::new(),
            #[cfg(test)]
            reads: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// The table, built here unless it was built or provided already.
    #[inline]
    pub(crate) fn get(&self) -> &T {
        #[cfg(test)]
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.cell.get_or_init(|| {
            #[cfg(test)]
            tests::count_build();
            let mut values = Vec::with_capacity(T::len());
            for index in 0..T::parts() {
                T::write_part(index, &mut values);
            }
            T::from_values(values)
        })
    }
}

/// A [`Table`] whatever it holds.
trait Entry: Sync {
    fn parts(&self) -> usize;
    fn len(&self) -> usize;
    fn write_part(&self, index: usize, out: &mut Vec<f32>);
    fn provide(&self, values: Vec<f32>);
    fn ready(&self);
    #[cfg(test)]
    fn is_built(&self) -> bool;
    #[cfg(test)]
    fn reads(&self) -> usize;
    #[cfg(test)]
    fn provided_matches_built(&self) -> bool;
}

impl<T: Lookup> Entry for Table<T> {
    fn parts(&self) -> usize {
        T::parts()
    }

    fn len(&self) -> usize {
        T::len()
    }

    fn write_part(&self, index: usize, out: &mut Vec<f32>) {
        T::write_part(index, out);
    }

    fn provide(&self, values: Vec<f32>) {
        if self.cell.get().is_none() {
            let _ = self.cell.set(T::from_values(values));
        }
    }

    fn ready(&self) {
        self.get();
    }

    #[cfg(test)]
    fn is_built(&self) -> bool {
        self.cell.get().is_some()
    }

    #[cfg(test)]
    fn reads(&self) -> usize {
        self.reads.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether a table given this one's parts' values holds exactly what
    /// this one, built here, holds.
    #[cfg(test)]
    fn provided_matches_built(&self) -> bool {
        let mut values = Vec::new();
        for index in 0..T::parts() {
            T::write_part(index, &mut values);
        }
        let provided = Table::<T>::new();
        provided.provide(values.clone());
        let bits = |values: Vec<f32>| values.into_iter().map(f32::to_bits).collect::<Vec<_>>();
        values.len() == T::len() && bits(provided.get().to_values()) == bits(self.get().to_values())
    }
}

/// Every lookup table, in the order [`part`] and [`provide`] take them.
/// The largest comes first: [`provide`] hands it the values it was given,
/// not a copy.
static ALL: [&dyn Entry; 5] = [
    &crate::modules::macro_oscillator::WAVETABLES,
    &crate::modules::macro_oscillator::SHAPER_TABLES,
    &crate::modules::contour::CURVE_TABLES,
    &crate::dsp::drive::CALIBRATION,
    &crate::music::MIDI_FREQUENCIES,
];

/// Builds every table not built or provided yet, here and now.
pub fn ready() {
    for table in ALL {
        table.ready();
    }
}

/// How many parts the tables' values are computed in, every table's.
pub fn part_count() -> usize {
    ALL.iter().map(|table| table.parts()).sum()
}

/// How many values [`provide`] takes: every part's.
pub fn value_count() -> usize {
    ALL.iter().map(|table| table.len()).sum()
}

/// Part `index` of the tables' values, computed afresh: no table here is
/// built or changed by it. `None` past the last part.
pub fn part(index: usize) -> Option<Vec<f32>> {
    let mut index = index;
    for table in ALL {
        if index < table.parts() {
            let mut values = Vec::new();
            table.write_part(index, &mut values);
            return Some(values);
        }
        index -= table.parts();
    }
    None
}

/// Values [`provide`] refused: not as many as the tables take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProvideError {
    /// The values given.
    pub given: usize,
    /// The values the tables take ([`value_count`]).
    pub expected: usize,
}

impl fmt::Display for ProvideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "lookup tables take {} values, not {}",
            self.expected, self.given
        )
    }
}

impl std::error::Error for ProvideError {}

/// Gives every table not built or provided yet the values another
/// instance of this same engine build computed: every [`part`]'s, in
/// order, end to end. A table built already keeps what it holds, which is
/// the same. Values from another build of the engine must not be given.
///
/// The first table, the largest (about 98% of the values), keeps `values`
/// themselves; the others take copies of their ranges, so the tables hold
/// one copy of the values at most, never two.
pub fn provide(mut values: Vec<f32>) -> Result<(), ProvideError> {
    let expected = value_count();
    if values.len() != expected {
        return Err(ProvideError {
            given: values.len(),
            expected,
        });
    }
    let (first, rest) = ALL.split_first().expect("there are tables");
    let mut at = first.len();
    for table in rest {
        let len = table.len();
        table.provide(values[at..at + len].to_vec());
        at += len;
    }
    values.truncate(first.len());
    first.provide(values);
    Ok(())
}

#[cfg(test)]
#[path = "lookup_tables_tests.rs"]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "lookup_tables_process_tests.rs"]
mod process_tests;
