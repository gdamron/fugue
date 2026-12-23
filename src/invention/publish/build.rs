//! Edits that build a module: off the publisher's lock, and again when a
//! commit adopts another registry meanwhile.

use super::{Committed, EditTime, GraphChange, LiveGraph};
use crate::control_request::RequestId;
use crate::invention::runtime::GraphCommandError;

/// How many times an edit that builds a module ([`LiveGraph::add_module`],
/// [`LiveGraph::swap_module`]) builds it when commits keep adopting new
/// registries underneath it.
const BUILD_ATTEMPTS: usize = 3;

impl LiveGraph {
    /// Adds a module, replacing one with the same id in place. Built
    /// against the live graph's current registry (see [`Self::build_then`]).
    pub(crate) fn add_module(
        &self,
        sample_rate: u32,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
    ) -> Result<Committed, GraphCommandError> {
        let swap = (id, module_type, config, false);
        self.build_then(sample_rate, swap, |_| Ok(()))
    }

    /// Replaces an existing module. Compatible connections survive when
    /// `preserve_connections` is true; otherwise all of its connections go.
    /// A count-only change of a development instance playing voices takes
    /// over the running instance (see `count_only_swap`).
    pub(crate) fn swap_module(
        &self,
        sample_rate: u32,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
        preserve_connections: bool,
    ) -> Result<Committed, GraphCommandError> {
        let swap = (id, module_type, config, true);
        self.build_then(sample_rate, swap, |change| {
            if !change.contains(id) {
                return Err(GraphCommandError::UnknownModule(id.to_string()));
            }
            if !preserve_connections {
                change.disconnect_module(id);
            }
            Ok(())
        })
    }

    /// Builds module `id` against the current registry, off the publisher's
    /// lock, then under the lock runs `edit` and upserts the module. When a
    /// commit adopts another registry in between (a reload that changed a
    /// development's definition, say), the module is dropped and built again
    /// against the new one, up to [`BUILD_ATTEMPTS`] times in all, after
    /// which the edit fails with [`GraphCommandError::TopologyMoved`].
    /// With `carry`, a count-only change of the running module takes it
    /// over (see `count_only_swap`).
    fn build_then(
        &self,
        sample_rate: u32,
        (id, module_type, config, carry): (&str, &str, &serde_json::Value, bool),
        edit: impl Fn(&mut GraphChange) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        let mut attempt = 1;
        loop {
            let registry = self.registry.current();
            let policy = self.graph_policy();
            let build = || GraphChange::build(&registry, sample_rate, id, module_type, config);
            let mut built = match policy.run(build) {
                Ok(built) => Some(built),
                // A registry adopted since may know the type, or build it.
                Err(_) if attempt < BUILD_ATTEMPTS && !self.registry.is_current(&registry) => {
                    attempt += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            // `built` is held out here so a refused edit drops the module
            // after `edit_against` releases the publisher, not inside the
            // closure.
            let result = self.edit_against(Some(&registry), |change| {
                // Under the publisher: a reload that committed another
                // policy since the build moves the topology too.
                if self.policy_moved(&policy) {
                    return Err(GraphCommandError::TopologyMoved);
                }
                edit(change)?;
                let built = built.take().expect("upserted once");
                match carry && self.count_only_swap(&registry, id, &built) {
                    true => change.upsert_carried(id, built),
                    false => change.upsert(id, built),
                }
                Ok(())
            });
            drop(built);
            match result {
                // Under the publisher, only a registry or a policy adopted
                // since the build moves the topology.
                Err(GraphCommandError::TopologyMoved) if attempt < BUILD_ATTEMPTS => attempt += 1,
                result => return result,
            }
        }
    }

    /// [`Self::swap_module`], landing at `time` rather than at once, and
    /// refused once `ttl` samples pass first (see [`Self::commit_built_when`]).
    /// The replacement is built now, against the current registry, and
    /// built again when a commit adopts another one first, as an untimed
    /// swap is.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn swap_module_at(
        &self,
        sample_rate: u32,
        id: &str,
        module_type: &str,
        config: &serde_json::Value,
        preserve_connections: bool,
        time: EditTime<'_>,
        ttl: Option<u64>,
    ) -> Result<RequestId, GraphCommandError> {
        let mut attempt = 1;
        loop {
            let registry = self.registry.current();
            let policy = self.graph_policy();
            let build = || GraphChange::build(&registry, sample_rate, id, module_type, config);
            let built = match policy.run(build) {
                Ok(built) => built,
                Err(_) if attempt < BUILD_ATTEMPTS && !self.registry.is_current(&registry) => {
                    attempt += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let mut change = self.begin();
            // A reload that committed another policy before `begin` is not
            // caught when the swap publishes; one after it is.
            if self.policy_moved(&policy) {
                if attempt < BUILD_ATTEMPTS {
                    attempt += 1;
                    continue;
                }
                return Err(GraphCommandError::TopologyMoved);
            }
            if !change.contains(id) {
                return Err(GraphCommandError::UnknownModule(id.to_string()));
            }
            if !preserve_connections {
                change.disconnect_module(id);
            }
            match self.count_only_swap(&registry, id, &built) {
                true => change.upsert_carried(id, built),
                false => change.upsert(id, built),
            }
            let prepared = change.prepare()?;
            // The swap's document change is the module's, which adopting
            // it records (see `Mirrors::commit`): nothing more to retain.
            let committed =
                self.commit_built_when(prepared, Some(&registry), time, ttl, |_| {}, &[]);
            match committed {
                // Another commit published, or adopted another registry,
                // since `begin`.
                Err(GraphCommandError::TopologyMoved) if attempt < BUILD_ATTEMPTS => attempt += 1,
                result => return result,
            }
        }
    }
}
