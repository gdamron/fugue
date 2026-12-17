//! Planning which recordings a piece's `"as_needed"` sample instruments
//! play, before the piece is built (see `crate::invention::sample_loading`).

use std::sync::{Arc, Mutex};

use super::InventionBuilder;
use crate::invention::format::Invention;
use crate::invention::reload::LoadedDevelopments;
use crate::invention::sample_loading::{self, Planned};

impl InventionBuilder {
    /// Plans `invention`'s `"as_needed"` instruments before it is built,
    /// when this is a piece's own live build (`outermost`): a nested,
    /// validation or inspection build plans nothing. The developments it
    /// loads are kept for the build, which loads them no second time. A
    /// document whose developments do not load plans nothing: its build
    /// refuses it.
    pub(super) fn plan_ahead(&mut self, outermost: bool, invention: &Invention) -> Planned {
        if !outermost || !self.registry.builds_live() {
            return Planned::default();
        }
        let loaded = match &self.loaded {
            Some(loaded) => loaded.clone(),
            None => match LoadedDevelopments::load(invention) {
                Ok(loaded) => Arc::new(loaded),
                Err(_) => return Planned::default(),
            },
        };
        self.loaded = Some(loaded.clone());
        let says = sample_loading::says_as_needed;
        if !(invention.modules.iter()).any(|spec| says(&spec.config)) && !loaded.any_config(&says) {
            return Planned::default();
        }
        let registered = self.registered.lock().unwrap().clone();
        let builder = InventionBuilder {
            sample_rate: self.sample_rate,
            registry: self.registry.clone(),
            registered: Arc::new(Mutex::new(registered)),
            loaded: Some(loaded),
            seed: self.seed,
        };
        match builder.register_developments_only(invention) {
            Ok(registry) => {
                sample_loading::plan_ahead(&registry, invention, self.sample_rate, self.seed)
            }
            Err(_) => Planned::default(),
        }
    }
}
