use crate::control_request::{ControlCells, ControlIndex, ControlTable, Refusal, RtValue};
use crate::factory::GraphModule;
use crate::invention::graph::RoutingConnection;
use crate::invention::runtime::{
    validate_input_port, validate_output_port, ControlSurfaceInstance, InventionRuntime,
};
use crate::payload::{Payload, Retired};
use crate::{ControlMeta, ControlSurface, ControlValue, Invention, Module, MAX_BLOCK};
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use super::builder::InventionBuilder;
use super::timelines::Enclosure;
// What the tests here reach through `use super::*`.
#[cfg(test)]
use {super::reload::LoadedDevelopments, crate::factory::ModuleFactory, crate::ModuleRegistry};

mod alias_values;
mod alike;
#[cfg(test)]
mod batch_check_tests;
#[cfg(test)]
mod build_count_tests;
pub(crate) mod carry;
mod compiled_graph;
mod config;
mod control_surface;
mod declared_controls;
#[cfg(test)]
mod declared_default_tests;
#[cfg(test)]
mod declared_tests;
mod definition_starts;
mod entries;
#[cfg(test)]
mod exact_tests;
mod factory;
mod fan_out;
#[cfg(test)]
mod fan_out_tests;
#[cfg(test)]
mod feedback_tests;
#[cfg(test)]
mod instrument_fan_out_tests;
#[cfg(test)]
mod instrument_note_off_tests;
#[cfg(test)]
mod kit_fan_out_tests;
mod listing;
#[cfg(test)]
mod lost_tests;
#[cfg(test)]
mod mapped_tests;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod payload_tests;
mod payload_writes;
mod probe;
mod process;
#[cfg(test)]
mod ramp_tests;
mod ranges;
#[cfg(test)]
mod ranges_tests;
mod replacing;
pub(crate) mod rest;
#[cfg(test)]
mod rest_edge_tests;
#[cfg(test)]
mod rest_tests;
mod retarget;
#[cfg(test)]
mod retire_tests;
#[cfg(test)]
mod sample_player_tests;
mod starting_values;
#[cfg(test)]
mod starting_values_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod unwind_tests;
pub(crate) mod voices;
#[cfg(test)]
mod voices_counts_tests;
#[cfg(test)]
mod voices_tests;

use compiled_graph::{
    enclosure_of, module_indexes_slice, routes_of, unique_port_names, CompiledDevelopmentGraph,
    ExternalInputRoute, ExternalOutputRoute, Grouping,
};
use control_surface::DevelopmentControlSurface;
use declared_controls::{enclose, DevelopmentControls};
pub(crate) use factory::DevelopmentFactory;
use listing::Started;
use retarget::{apply_reordered, InnerOrder};

pub(crate) struct DevelopmentModule {
    name: String,
    input_ports: Vec<&'static str>,
    output_ports: Vec<&'static str>,
    /// Per-external-input-port block buffer (fed by the parent graph).
    input_buffers: Vec<[f32; MAX_BLOCK]>,
    /// Per-external-output-port block buffer (read by the parent graph).
    output_buffers: Vec<[f32; MAX_BLOCK]>,
    outputs: Vec<ExternalOutputRoute>,
    graph: CompiledDevelopmentGraph,
    /// Exposed controls reaching declared inner controls.
    controls: Option<DevelopmentControls>,
    /// Its signal flow seen from outside (see `crate::invention::timelines`).
    enclosure: Arc<Enclosure>,
    /// Whether it rests, and on what (see `rest`).
    rest: rest::Resting,
    /// Its inputs as they held while it rested, for the warm-up.
    warm_inputs: Vec<[f32; MAX_BLOCK]>,
    /// How it plays voices and takes them over (see `carry`).
    carry: carry::Carry,
}

impl DevelopmentModule {
    #[cfg(test)]
    fn new(
        name: &str,
        runtime: InventionRuntime,
        definition: &Invention,
    ) -> Result<(Self, Arc<dyn ControlSurface + Send + Sync>), Box<dyn std::error::Error>> {
        Self::started(name, runtime, definition, &Started::default())
    }

    /// The development `runtime` builds, with what an instance's config
    /// `started` its exposed controls at apart from `definition`.
    fn started(
        name: &str,
        runtime: InventionRuntime,
        definition: &Invention,
        started: &Started,
    ) -> Result<(Self, Arc<dyn ControlSurface + Send + Sync>), Box<dyn std::error::Error>> {
        for input in &definition.inputs {
            let module = runtime
                .modules
                .get(&input.to)
                .ok_or_else(|| format!("Unknown input target module: {}", input.to))?;
            validate_input_port(module, &input.to_port)?;
        }

        for output in &definition.outputs {
            let module = runtime
                .modules
                .get(&output.from)
                .ok_or_else(|| format!("Unknown output source module: {}", output.from))?;
            validate_output_port(module, &output.from_port)?;
        }

        let input_ports = unique_port_names(definition.inputs.iter().map(|entry| &entry.name));
        let output_ports = unique_port_names(definition.outputs.iter().map(|entry| &entry.name));

        let mut route_indexes: HashMap<&str, usize> = HashMap::new();
        for (index, name) in input_ports.iter().enumerate() {
            route_indexes.insert(*name, index);
        }

        // Take ownership before building the index map to avoid a borrow
        // of the IndexMap that outlives the consumption point.
        let mut module_list: Vec<(String, GraphModule)> = runtime.modules.into_iter().collect();
        let module_indexes: HashMap<String, usize> = module_list
            .iter()
            .enumerate()
            .map(|(i, (id, _))| (id.clone(), i))
            .collect();

        let surfaces = runtime.control_surfaces.lock().unwrap().clone();
        enclose(&surfaces, &mut module_list);
        let (controls, declared) = match DevelopmentControls::new(
            name,
            definition,
            &surfaces,
            &module_indexes,
            started,
        )? {
            Some((controls, declared)) => (Some(controls), Some(declared)),
            None => (None, None),
        };
        // The inner modules grouped by their routes, as the main graph
        // groups its own: each loop runs sample by sample, the rest a block
        // at a time (see `process`).
        let routes = routes_of(&runtime.routing, &module_indexes_slice(&module_list));
        let entries: Vec<usize> = definition
            .inputs
            .iter()
            .filter_map(|input| module_indexes.get(input.to.as_str()).copied())
            .collect();
        let grouping = Grouping::of(module_list.len(), &routes, &entries);
        // What the surface orders the inner groups again from when a
        // payload retargets one of their modules (see `retarget`).
        let order = InnerOrder {
            ids: module_list.iter().map(|(id, _)| id.clone()).collect(),
            routes,
            group_of: grouping.group_of.clone(),
            groups: grouping.groups.len(),
        };
        // The surface keeps the internal directory alive once `runtime` is
        // consumed, so inner schedulers can still resolve schedules.
        let control_surface = Arc::new(DevelopmentControlSurface::new(
            name,
            definition,
            runtime.control_surfaces.clone(),
            declared,
            order,
            started,
        )?);

        let mut input_routes: Vec<Vec<ExternalInputRoute>> =
            (0..input_ports.len()).map(|_| Vec::new()).collect();
        for input in &definition.inputs {
            let index = *route_indexes
                .get(input.name.as_str())
                .ok_or_else(|| format!("Unknown development input: {}", input.name))?;
            let module_index = *module_indexes
                .get(input.to.as_str())
                .ok_or_else(|| format!("Unknown input target module: {}", input.to))?;
            let port_index = module_list
                .get(module_index)
                .and_then(|(_, m)| m.module().input_port_index(input.to_port.as_str()))
                .ok_or_else(|| {
                    format!(
                        "Unknown input port '{}' on module '{}'",
                        input.to_port, input.to
                    )
                })?;
            input_routes[index].push(ExternalInputRoute {
                module_index,
                port_index,
            });
        }

        let outputs = definition
            .outputs
            .iter()
            .enumerate()
            .map(|(index, output)| {
                let module_index = *module_indexes
                    .get(output.from.as_str())
                    .ok_or_else(|| format!("Unknown output source module: {}", output.from))?;
                let port_index = module_list
                    .get(module_index)
                    .and_then(|(_, m)| m.module().output_port_index(output.from_port.as_str()))
                    .ok_or_else(|| {
                        format!(
                            "Unknown output port '{}' on module '{}'",
                            output.from_port, output.from
                        )
                    })?;
                Ok(ExternalOutputRoute {
                    name: output_ports[index],
                    module_index,
                    port_index,
                })
            })
            .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?;

        let enclosure = Arc::new(enclosure_of(
            &module_list,
            &runtime.routing,
            &input_routes,
            &output_ports,
            &outputs,
        ));
        let mut graph = CompiledDevelopmentGraph::from_modules(
            module_list,
            &runtime.routing,
            &input_routes,
            grouping,
        )?;

        // Mark every sub-module input port that receives a signal (from an
        // external input or an internal route) as connected, so modules that
        // arbitrate signal-vs-control use the incoming value.
        for (module, routes) in graph.modules.iter_mut().zip(&graph.routes) {
            for route in routes {
                module.module_mut().set_input_connected(route.to_port, true);
            }
        }

        let input_count = input_ports.len();
        let output_count = output_ports.len();
        let resting = rest::Resting::new(&graph, input_count, output_count);

        Ok((
            Self {
                name: name.to_string(),
                input_ports,
                output_ports,
                input_buffers: vec![[0.0; MAX_BLOCK]; input_count],
                output_buffers: vec![[0.0; MAX_BLOCK]; output_count],
                outputs,
                graph,
                controls,
                enclosure,
                rest: resting,
                warm_inputs: vec![[0.0; MAX_BLOCK]; input_count],
                carry: carry::Carry::default(),
            },
            control_surface,
        ))
    }
}

impl Module for DevelopmentModule {
    fn name(&self) -> &str {
        &self.name
    }

    fn process(&mut self, frames: usize) -> bool {
        let resting_on = rest::resting_on();
        if self.rest.resting {
            let waiting = self.automation_waiting();
            if resting_on && !self.rest.wakes(&self.input_buffers, frames, waiting) {
                self.rest.sleep(frames);
                return true;
            }
            self.catch_up(frames);
        } else if resting_on {
            self.rest.retire_due(&mut self.graph);
        }
        self.process_graph(frames);
        self.ring_leaving(frames);
        if resting_on {
            let (graph, inputs) = (&self.graph, &self.input_buffers);
            let (outputs, routes) = (&self.output_buffers, &self.outputs);
            // Never at rest while a voice a count change dropped rings.
            match self.carry.rings() {
                true => self.rest.dirty = false,
                false => self.rest.consider(graph, inputs, outputs, routes, frames),
            }
            if !self.rest.resting {
                self.rest
                    .consider_tails(graph, inputs, outputs, routes, frames);
            }
            self.owe_late_join();
            if self.rest.resting {
                // Silent through this block: silent through every frame a
                // longer one reads while it rests.
                for block in &mut self.output_buffers {
                    block.fill(0.0);
                }
            }
        } else {
            self.rest.dirty = false;
            self.rest.retiring_paused();
        }
        true
    }

    /// Resting, it is silent while the inputs its silence depends on stay
    /// quiet.
    fn silent_while(&self, _output: usize) -> Option<crate::Ports> {
        (self.rest.resting && !self.rest.dirty).then(|| self.rest.quiet_inputs())
    }

    /// Resting, it is skipped exactly: it counts the frames it was skipped
    /// for as slept.
    fn skip(&self, _inputs: &dyn crate::InputBounds) -> crate::Skip {
        match self.rest.resting && !self.rest.dirty {
            true => crate::Skip::Exact(self.rest.wake_inputs()),
            false => crate::Skip::Never,
        }
    }

    fn advance(&mut self, frames: u64) {
        self.rest.advance(frames);
    }

    fn resting_instances(&self) -> usize {
        let inner: usize = (self.graph.modules.iter())
            .map(|m| m.module().resting_instances())
            .sum();
        usize::from(self.rest.resting) + inner + self.leaving_instances().1
    }

    fn development_instances(&self) -> usize {
        let inner: usize = (self.graph.modules.iter())
            .map(|m| m.module().development_instances())
            .sum();
        1 + inner + self.leaving_instances().0
    }

    fn tails_retired(&self) -> u64 {
        let inner: u64 = (self.graph.modules.iter())
            .map(|m| m.module().tails_retired())
            .sum();
        self.rest.tails_retired() + inner + self.leaving_tails_retired()
    }

    fn warm_owed(&self) -> u64 {
        self.rest.owed()
    }

    /// Automation writing its controls lands in its inner modules' slots.
    fn automation_waiting(&self) -> bool {
        (self.graph.modules.iter()).any(|m| m.module().automation_waiting())
    }

    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        self.controls.as_ref().map(DevelopmentControls::declared)
    }

    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        self.wake_for_write();
        let applied = match &self.controls {
            Some(controls) => controls.apply(&mut self.graph.modules, control, value),
            None => Err(Refusal::Unsupported),
        };
        if applied.is_ok() {
            self.write_leaving(control, value);
        }
        applied
    }

    fn enclosure(&self) -> Option<&Arc<Enclosure>> {
        Some(&self.enclosure)
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    /// Takes over the voices of the instance it replaces, when the change
    /// that built it was planned as a count-only change of that very
    /// instance, or the inner modules the change left as they were, when
    /// it was planned to keep them (see `carry`).
    fn take_over(&mut self, previous: &mut dyn Module) -> bool {
        let took = self.take_voices_from(previous) || self.keep_inner_from(previous);
        self.installed();
        took
    }

    fn apply_payload(
        &mut self,
        control: ControlIndex,
        payload: Payload,
    ) -> Result<Retired, (Refusal, Payload)> {
        self.wake_for_write();
        let Some(controls) = &self.controls else {
            return Err((Refusal::Unsupported, payload));
        };
        let graph = &mut self.graph;
        let modules = &mut graph.modules;
        let (order, written) = (&mut graph.group_order, &mut graph.written_within);
        apply_reordered(order, written, payload, |payload| {
            controls.apply_payload(modules, control, payload)
        })
    }

    /// Finishes the events of the inner modules an alias reached.
    fn finish_events(&mut self) {
        for module in &mut self.graph.modules {
            module.module_mut().finish_events();
        }
        self.finish_leaving_events();
    }

    fn for_each_alias(
        &self,
        control: ControlIndex,
        f: &mut dyn FnMut(&ControlTable, &ControlCells, ControlIndex),
    ) {
        if let Some(controls) = &self.controls {
            controls.for_each_alias(&self.graph.modules, control, f);
        }
    }

    fn alias_value(&self, control: ControlIndex) -> Option<RtValue> {
        self.controls
            .as_ref()?
            .alias_value(&self.graph.modules, control)
    }

    /// Prepares every inner module, so a scheduler inside a development
    /// adopts its schedule here rather than on its first audio block.
    fn prepare_for_publication(&mut self) {
        for module in &mut self.graph.modules {
            module.module_mut().prepare_for_publication();
        }
    }

    fn inputs(&self) -> &[&str] {
        &self.input_ports
    }

    fn outputs(&self) -> &[&str] {
        &self.output_ports
    }

    fn input_block_mut(&mut self, index: usize) -> &mut [f32] {
        &mut self.input_buffers[index]
    }

    fn output_block(&self, index: usize) -> &[f32] {
        &self.output_buffers[index]
    }

    fn set_input(&mut self, port: &str, value: f32) -> Result<(), String> {
        let index = self
            .input_ports
            .iter()
            .position(|name| *name == port)
            .ok_or_else(|| format!("Unknown input port: {}", port))?;
        self.wake_for_write();
        self.input_buffers[index].fill(value);
        Ok(())
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        let index = self
            .outputs
            .iter()
            .position(|route| route.name == port)
            .ok_or_else(|| format!("Unknown output port: {}", port))?;
        Ok(self.output_buffers[index][0])
    }
}
