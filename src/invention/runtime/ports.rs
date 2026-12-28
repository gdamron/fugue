//! The ports of an invention's modules: their names, and finding one.

use super::*;

/// Every module's port names, by module id: what a control thread reads
/// while the modules themselves are the audio thread's. Where a piece's own
/// controls play is no module of the piece.
pub(crate) fn module_ports(
    modules: &IndexMap<String, ModuleInstance>,
) -> IndexMap<String, ModulePorts> {
    let owned = |ports: &[&str]| ports.iter().map(|port| port.to_string()).collect();
    let ports = |instance: &ModuleInstance| ModulePorts {
        inputs: owned(instance.module().inputs()),
        outputs: owned(instance.module().outputs()),
    };
    modules
        .iter()
        .filter(|(_, instance)| instance.module().piece_controls().is_none())
        .map(|(id, instance)| (id.clone(), ports(instance)))
        .collect()
}

/// The index of `module`'s output `port`, or a refusal naming those it has.
pub(crate) fn validate_output_port(
    module: &ModuleInstance,
    port: &str,
) -> Result<usize, Box<dyn std::error::Error>> {
    let module = module.module();
    let found = module.output_port_index(port);
    Ok(found.ok_or_else(|| no_port(module.name(), "output", port, module.outputs()))?)
}

/// The index of `module`'s input `port`, or a refusal naming those it has.
pub(crate) fn validate_input_port(
    module: &ModuleInstance,
    port: &str,
) -> Result<usize, Box<dyn std::error::Error>> {
    let module = module.module();
    let found = module.input_port_index(port);
    Ok(found.ok_or_else(|| no_port(module.name(), "input", port, module.inputs()))?)
}

fn no_port(module: &str, side: &str, port: &str, available: &[&str]) -> String {
    format!("Module '{module}' does not have {side} port '{port}'. Available: {available:?}")
}
