//! Loading only the recordings a piece plays.
//!
//! A sample instrument set to `loading: "as_needed"` is built with every
//! zone pending (see `crate::modules::sample_instrument::loading`) and
//! registers its control-side handle here, which decides what it loads.
//! For now every such instrument loads all its zones as it is built, so
//! it sounds exactly as one set to `"all"`.

use std::sync::Arc;

use crate::modules::sample_instrument::loading::InstrumentLoads;

/// Registers an `"as_needed"` instrument being built, which loads all its
/// zones now. Control thread.
pub(crate) fn register(loads: Arc<InstrumentLoads>) -> Result<(), String> {
    loads.fill_all()
}
