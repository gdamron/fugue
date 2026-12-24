//! Glitch-free reload: diff a new invention document against the running
//! graph and apply the difference as one atomic graph change.
//!
//! The entry point is [`RunningInvention::reload`], in four steps:
//! validate (a throwaway build of the whole document against a pristine
//! registry), plan (diff it against the running topology), prepare (build
//! and compile the next topology off the audio thread), and commit (publish
//! it as one change, then update the runtime's mirrors). An invalid document
//! or a failed preparation leaves the running invention untouched and
//! playback continues on the last good version. Modules unchanged by the
//! diff keep their phase and state, and the audio stream stays alive
//! throughout.

use serde::{Deserialize, Serialize};

use crate::Invention;

use super::runtime::{GraphCommandError, RunningInvention};

pub use change::{ReloadChange, Reloaded};
pub use developments::DevelopmentDefinitions;
pub(crate) use developments::{
    changed_development_types, inline_definition_mut, DevelopmentHome, LoadedDevelopments,
};
pub(crate) use document::ValidatedDocument;
pub(crate) use plan::{
    count_only, plan_reload, scalar_control_value, Implicit, ModuleFacts, ReloadPlan,
};

/// What a successful diff-applied reload did to the running graph.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ReloadReport {
    /// Module ids added to the graph.
    pub added: Vec<String>,
    /// Module ids removed from the graph.
    pub removed: Vec<String>,
    /// Module ids rebuilt in place (type, config, or development definition
    /// changed); their internal state restarts, everything else keeps playing.
    pub swapped: Vec<String>,
    /// The ids in `swapped` that kept their notes and values: a change to
    /// the voice count alone of a development instance playing voices
    /// rebuilds it at the new count taking over the voices sounding, its
    /// control values, holds and waiting requests. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carried: Vec<String>,
    /// Config deltas applied live as `module.key` control updates.
    pub controls_updated: Vec<String>,
    /// Config-as-control updates that passed validation but failed when
    /// written (a sample that did not load, say). The module keeps its
    /// previous value, and the retained document records that value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls_failed: Vec<ControlFailure>,
    /// Connections the document has that the graph did not.
    pub connections_added: usize,
    /// Connections the graph had that the document does not.
    pub connections_removed: usize,
    /// Modules untouched by the diff; they keep their phase and state.
    pub unchanged: usize,
    /// What the reload set aside rather than be refused: a value in the
    /// config of a module it adds, rebuilds or keeps under a new config (a
    /// development's starting value its control refuses, which starts where
    /// its definition starts it), or a layout entry placing a module the
    /// document does not have.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// A control write a reload could not make.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ControlFailure {
    /// The module whose control it is.
    pub module_id: String,
    /// The control's key.
    pub key: String,
    /// The module's reason, cut to at most 256 bytes on a UTF-8 character
    /// boundary.
    pub error: String,
}

/// Why a reload did not apply. Either way the running invention is
/// untouched and playback continues on the last good version.
#[derive(Debug)]
pub enum ReloadError {
    /// The new document failed validation or could not be built.
    Invalid(String),
    /// The validated document's difference could not be prepared (a module
    /// failed to build or a schedule failed to resolve against the new
    /// graph) or could not be delivered because the audio thread is gone.
    /// Preparation precedes any change, and delivery is all-or-nothing, so
    /// nothing was applied.
    Apply(GraphCommandError),
}

impl std::fmt::Display for ReloadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) => write!(formatter, "invalid invention: {reason}"),
            Self::Apply(error) => write!(formatter, "reload diff failed to apply: {error}"),
        }
    }
}

impl std::error::Error for ReloadError {}

/// How many times [`RunningInvention::reload`] (and an `ApplyEdits` batch)
/// plans and prepares its document when other edits keep changing the graph
/// underneath it.
pub(crate) const RELOAD_ATTEMPTS: usize = 3;

impl RunningInvention {
    /// Reloads a new invention document into the running graph without
    /// restarting the audio stream.
    ///
    /// The document is validated with a full throwaway build first, so any
    /// parse, port, config, or development error returns
    /// [`ReloadError::Invalid`] with the running invention untouched. The
    /// validated document is then diffed against the current topology,
    /// prepared off the audio thread, and published as one change: no audio
    /// block ever plays part of it. Modules whose development definition
    /// changed (directly or through a nested development) are rebuilt;
    /// everything else keeps its state. A config change expressible as
    /// controls is validated with the rest and written to the surviving
    /// module right after publication (an undeclared control's value may be
    /// heard up to one block before the new topology); one that still fails
    /// when written is listed in [`ReloadReport::controls_failed`].
    ///
    /// When another edit (a script's, say) changes the graph while the
    /// reload is planned or prepared, the reload is planned and prepared
    /// again from the same validated document, up to three times in all.
    /// Any error leaves the running invention untouched.
    pub fn reload(&mut self, invention: Invention) -> Result<ReloadReport, ReloadError> {
        self.reload_in(invention, &Ungoverned)
    }

    /// [`Self::reload`] for a session whose package resolution a lockfile
    /// may govern (see [`crate::pkg::lock`]): the document is validated and
    /// prepared under `lock` on this thread only, so the running session and
    /// its scripts keep the lock that governs them; `lock` becomes the
    /// session's as the reload commits, and the previous one is kept when it
    /// is refused.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn reload_governed(
        &mut self,
        invention: Invention,
        lock: crate::pkg::lock::Governance,
    ) -> Result<ReloadReport, ReloadError> {
        self.reload_in(invention, &governed::Candidate(lock))
    }

    fn reload_in(
        &mut self,
        invention: Invention,
        policy: &impl ReloadPolicy,
    ) -> Result<ReloadReport, ReloadError> {
        let validated = policy.prepare(|| self.validate_document(invention))?;
        let mut attempt = 1;
        loop {
            // Read before planning: the plan reads state that commits under
            // the publisher, so a change landing after this read is caught
            // when the prepared change publishes, at worst spuriously.
            let base = self.live.generation();
            let authored = self.live.authored_epoch();
            let prepared = policy.prepare(|| {
                let plan = self.plan_document(&validated)?;
                let adopt = (validated.registry.clone(), validated.definitions.clone());
                let document = Some(validated.document.clone());
                let prepared = self.prepare_plan(base, plan, document, Some(adopt));
                Ok::<_, ReloadError>(prepared.map(|prepared| prepared.planned_at(authored)))
            })?;
            // The candidate's lock becomes the session's only once its graph
            // has: the graph's own modules and live edits load under the
            // lock it was built under meanwhile (see `BuildPolicy`).
            let result = prepared.and_then(|prepared| {
                let committed = self.commit_prepared(prepared);
                if committed.is_ok() {
                    policy.adopt();
                }
                committed
            });
            match result {
                Err(GraphCommandError::TopologyMoved) if attempt < RELOAD_ATTEMPTS => attempt += 1,
                result => {
                    return result.map_err(ReloadError::Apply).map(|mut report| {
                        report.warnings.extend(validated.unplaced.iter().cloned());
                        report
                    })
                }
            }
        }
    }

    /// Validates a new document with a full throwaway build against the
    /// pristine base registry (see [`document::validate`]). Changes nothing.
    pub(crate) fn validate_document(
        &self,
        invention: Invention,
    ) -> Result<ValidatedDocument, ReloadError> {
        document::validate(invention, self.sample_rate, &self.base_registry)
    }

    /// Diffs a validated document against the current topology (see
    /// [`document::plan`]).
    pub(crate) fn plan_document(
        &self,
        validated: &ValidatedDocument,
    ) -> Result<ReloadPlan, ReloadError> {
        document::plan(&self.running(), validated)
    }

    /// The graph a reload is planned against.
    fn running(&self) -> document::Running<'_> {
        document::Running {
            state: &self.state,
            surfaces: &self.control_surfaces,
            governed: true,
        }
    }
}

pub(crate) mod change;
pub(crate) mod commit;
mod config_diff;
mod developments;
pub(crate) mod document;
mod plan;
pub(crate) mod timed;

#[cfg(test)]
impl LoadedDevelopments {
    /// These developments, with the one named `name` as an installed
    /// package's, without installing one.
    pub(crate) fn with_packaged(mut self, name: &str) -> Self {
        self.0[name].home = DevelopmentHome::Package;
        self
    }
}

#[cfg(test)]
mod tests;

/// How a reload governs package resolution: what its document is validated
/// and prepared under, and what the session adopts as it commits.
trait ReloadPolicy {
    /// Runs `body`, which validates or prepares the document, under it.
    fn prepare<T>(&self, body: impl FnOnce() -> T) -> T;
    /// Makes it the session's, the reload having committed.
    fn adopt(&self);
}

/// Resolution as the session's governing lock, if any, has it.
struct Ungoverned;

impl ReloadPolicy for Ungoverned {
    fn prepare<T>(&self, body: impl FnOnce() -> T) -> T {
        body()
    }

    fn adopt(&self) {}
}

#[cfg(not(target_arch = "wasm32"))]
mod governed;
