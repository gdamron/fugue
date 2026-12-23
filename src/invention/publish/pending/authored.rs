//! The authored writes the pending log holds for the retained document:
//! those waiting to apply, and those applied and not yet recorded.

use super::{Authoring, DocumentStep, PendingLog};

impl PendingLog {
    /// Each authored write not yet recorded, waiting to apply or applied:
    /// its module, control and value.
    pub(crate) fn authored_writes(&self) -> impl Iterator<Item = (&str, &str, &Authoring)> {
        let waiting = self.writes.iter().filter_map(|(_, write)| {
            let authoring = write.authored.as_ref()?;
            Some((write.module_id.as_str(), write.key.as_str(), authoring))
        });
        waiting.chain(self.steps.iter().filter_map(DocumentStep::authored))
    }

    /// [`Self::authored_writes`], to change what is recorded.
    pub(crate) fn authored_writes_mut(
        &mut self,
    ) -> impl Iterator<Item = (&str, &str, &mut Authoring)> {
        let waiting = self.writes.iter_mut().filter_map(|(_, write)| {
            let authoring = write.authored.as_mut()?;
            Some((write.module_id.as_str(), write.key.as_str(), authoring))
        });
        waiting.chain(self.steps.iter_mut().filter_map(DocumentStep::authored_mut))
    }

    /// Leaves each authored write for which `replaced` holds unrecorded,
    /// when it applies or though it has.
    pub(crate) fn forget_authored(&mut self, replaced: impl Fn(&str, &str, &Authoring) -> bool) {
        for (_, write) in &mut self.writes {
            write.authored = (write.authored.take())
                .filter(|authoring| !replaced(&write.module_id, &write.key, authoring));
        }
        self.steps
            .retain(|step| !(step.authored()).is_some_and(|(m, k, a)| replaced(m, k, a)));
    }

    /// Whether an authored write waits to apply, or applied and is not yet
    /// recorded. A timed one waiting is not counted: it may wait long, and
    /// is recorded as it applies, after what is read now.
    pub(crate) fn authoring(&self) -> bool {
        !self.steps.is_empty()
            || (self.writes.iter())
                .any(|(_, write)| write.authored.as_ref().is_some_and(|a| !a.timed))
    }

    /// The modules of the timed authored writes waiting, or applied and
    /// not yet recorded, listed once each.
    pub(crate) fn timed_authored_modules(&self) -> Vec<String> {
        let mut modules: Vec<String> = Vec::new();
        for (module_id, _, authoring) in self.authored_writes() {
            if authoring.timed && !modules.iter().any(|listed| listed == module_id) {
                modules.push(module_id.to_string());
            }
        }
        modules
    }
}
