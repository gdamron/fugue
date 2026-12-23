//! Which inner ports a development's own inputs and outputs are.

use std::collections::HashMap;
use std::error::Error;

use super::compiled_graph::{ExternalInputRoute, ExternalOutputRoute};
use crate::invention::runtime::{validate_input_port, validate_output_port};
use crate::{GraphModule, Invention};

/// For each of `ports`, the development's input ports, the inner inputs it
/// feeds.
pub(super) fn external_inputs(
    definition: &Invention,
    ports: &[&str],
    modules: &[(String, GraphModule)],
    indexes: &HashMap<String, usize>,
) -> Result<Vec<Vec<ExternalInputRoute>>, Box<dyn Error>> {
    let mut routes: Vec<_> = ports.iter().map(|_| Vec::new()).collect();
    for input in &definition.inputs {
        let module_index = *indexes
            .get(&input.to)
            .ok_or_else(|| format!("Unknown input target module: {}", input.to))?;
        let port_index = validate_input_port(&modules[module_index].1, &input.to_port)?;
        let port = ports.iter().position(|port| *port == input.name);
        let port = port.ok_or_else(|| format!("Unknown development input: {}", input.name))?;
        routes[port].push(ExternalInputRoute {
            module_index,
            port_index,
        });
    }
    Ok(routes)
}

/// The inner output each of the development's outputs reads.
pub(super) fn external_outputs(
    definition: &Invention,
    ports: &[&'static str],
    modules: &[(String, GraphModule)],
    indexes: &HashMap<String, usize>,
) -> Result<Vec<ExternalOutputRoute>, Box<dyn Error>> {
    let outputs = definition.outputs.iter().enumerate();
    outputs
        .map(|(index, output)| {
            let module_index = *indexes
                .get(&output.from)
                .ok_or_else(|| format!("Unknown output source module: {}", output.from))?;
            Ok(ExternalOutputRoute {
                name: ports[index],
                module_index,
                port_index: validate_output_port(&modules[module_index].1, &output.from_port)?,
            })
        })
        .collect()
}
