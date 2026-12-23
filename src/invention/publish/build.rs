//! Edits that build a module: off the publisher's lock, and again when a
//! commit adopts another registry meanwhile.

use std::sync::Arc;

use super::change::BuiltModule;
use super::{Committed, EditTime, GraphChange, LiveGraph};
use crate::control_request::RequestId;
use crate::invention::runtime::GraphCommandError;
use crate::pkg::lock::BuildPolicy;
use crate::ModuleRegistry;

/// How many times an edit that builds a module builds it when commits keep
/// superseding what it was built under.
const BUILD_ATTEMPTS: usize = 3;

/// The module an edit builds: its id, type and config.
type Spec<'a> = (&'a str, &'a str, &'a serde_json::Value);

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
        let spec = (id, module_type, config);
        self.build_then(sample_rate, spec, |built, registry, policy| {
            self.edit_built((built, registry, policy), |change, built| {
                change.upsert(id, built.take().expect("upserted once"));
                Ok(())
            })
        })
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
        let spec = (id, module_type, config);
        self.build_then(sample_rate, spec, |built, registry, policy| {
            self.edit_built((built, registry, policy), |change, built| {
                self.swap_in(change, registry, (id, built), preserve_connections)
            })
        })
    }

    /// [`Self::swap_module`], landing at `time` rather than at once, and
    /// refused once `ttl` samples pass first (see
    /// [`Self::commit_built_when`]).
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
        let spec = (id, module_type, config);
        self.build_then(sample_rate, spec, |built, registry, policy| {
            let mut change = self.begin();
            // A reload that committed another policy before `begin` is not
            // caught when the swap publishes; one after it is.
            if self.policy_moved(policy) {
                return Err(GraphCommandError::TopologyMoved);
            }
            self.swap_in(
                &mut change,
                registry,
                (id, &mut Some(built)),
                preserve_connections,
            )?;
            // The swap's document change is the module's, which adopting
            // it records (see `Mirrors::commit`): nothing more to retain.
            self.commit_built_when(change.prepare()?, Some(registry), time, ttl, |_| {}, &[])
        })
    }

    /// Builds module `spec` against the current registry and policy, off
    /// the publisher's lock, and hands it to `commit` with the two. When a
    /// commit supersedes either in between (a reload that changed a
    /// development's definition, say), or `commit` finds the topology has
    /// moved, the module is dropped and built again, up to
    /// [`BUILD_ATTEMPTS`] times in all, after which the edit fails with
    /// [`GraphCommandError::TopologyMoved`].
    fn build_then<T>(
        &self,
        sample_rate: u32,
        (id, module_type, config): Spec<'_>,
        commit: impl Fn(BuiltModule, &Arc<ModuleRegistry>, &BuildPolicy) -> Result<T, GraphCommandError>,
    ) -> Result<T, GraphCommandError> {
        let mut attempt = 1;
        loop {
            let registry = self.registry.current();
            let policy = self.graph_policy();
            let build = || GraphChange::build(&registry, sample_rate, id, module_type, config);
            let refused = match policy.run(build) {
                Ok(built) => match commit(built, &registry, &policy) {
                    Err(GraphCommandError::TopologyMoved) => GraphCommandError::TopologyMoved,
                    result => return result,
                },
                // A registry adopted since may know the type, or build it.
                Err(error) if !self.registry.is_current(&registry) => error,
                Err(error) => return Err(error),
            };
            if attempt == BUILD_ATTEMPTS {
                return Err(refused);
            }
            attempt += 1;
        }
    }

    /// [`Self::edit_against`] with a module just built and what it was built
    /// under. `edit` takes the module out as it adds it: one it refuses to
    /// add drops here, off the publisher's lock.
    fn edit_built(
        &self,
        (built, registry, policy): (BuiltModule, &Arc<ModuleRegistry>, &BuildPolicy),
        edit: impl FnOnce(&mut GraphChange, &mut Option<BuiltModule>) -> Result<(), GraphCommandError>,
    ) -> Result<Committed, GraphCommandError> {
        let mut built = Some(built);
        self.edit_against(Some(registry), |change| {
            // Under the publisher: a reload that committed another policy
            // since the build moves the topology too.
            if self.policy_moved(policy) {
                return Err(GraphCommandError::TopologyMoved);
            }
            edit(change, &mut built)
        })
    }

    /// Replaces module `id` in `change` with `built`, left there when the
    /// module is not running.
    fn swap_in(
        &self,
        change: &mut GraphChange,
        registry: &ModuleRegistry,
        (id, built): (&str, &mut Option<BuiltModule>),
        preserve_connections: bool,
    ) -> Result<(), GraphCommandError> {
        if !change.contains(id) {
            return Err(GraphCommandError::UnknownModule(id.to_string()));
        }
        if !preserve_connections {
            change.disconnect_module(id);
        }
        let built = built.take().expect("swapped in once");
        match self.count_only_swap(registry, id, &built) {
            true => change.upsert_carried(id, built),
            false => change.upsert(id, built),
        }
        Ok(())
    }
}
