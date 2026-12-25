//! How a development runs as a module of the graph around it.

use super::*;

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

    /// An exposed output is held where the inner one it plays is.
    fn held_output(&self, output: usize) -> Option<f32> {
        let route = self.outputs.get(output)?;
        let inner = self.graph.modules.get(route.module_index)?;
        inner.module().held_output(route.port_index)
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
