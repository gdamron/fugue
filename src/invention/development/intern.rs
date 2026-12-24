//! Names that outlive the development they come from: ports and config keys
//! are named `&'static str`, while a development's names are read from its
//! document.

use std::collections::HashSet;
use std::sync::OnceLock;

use crate::audio_thread::ControlLock;

/// `name` for the life of the program. Each distinct name is leaked once,
/// however many developments, voices and throwaway builds use it. Control
/// thread: allocates and locks.
pub(super) fn intern(name: &str) -> &'static str {
    static NAMES: OnceLock<ControlLock<HashSet<&'static str>>> = OnceLock::new();
    let mut names = NAMES.get_or_init(Default::default).lock().unwrap();
    if let Some(interned) = names.get(name) {
        return interned;
    }
    let leaked: &'static str = Box::leak(name.into());
    names.insert(leaked);
    leaked
}
