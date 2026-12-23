use super::*;

pub(crate) fn module_ports(
    modules: &IndexMap<String, ModuleInstance>,
) -> IndexMap<String, ModulePorts> {
    modules
        .iter()
        .map(|(id, module)| {
            (
                id.clone(),
                ModulePorts {
                    inputs: module
                        .module()
                        .inputs()
                        .iter()
                        .map(|port| (*port).to_string())
                        .collect(),
                    outputs: module
                        .module()
                        .outputs()
                        .iter()
                        .map(|port| (*port).to_string())
                        .collect(),
                },
            )
        })
        .collect()
}

/// The index of `module`'s output `port`, or a refusal naming those it has.
pub(crate) fn validate_output_port(
    module: &ModuleInstance,
    port: &str,
) -> Result<usize, Box<dyn std::error::Error>> {
    let m = module.module();
    let index = m.output_port_index(port).ok_or_else(|| {
        format!(
            "Module '{}' does not have output port '{}'. Available: {:?}",
            m.name(),
            port,
            m.outputs()
        )
    })?;
    Ok(index)
}

/// The index of `module`'s input `port`, or a refusal naming those it has.
pub(crate) fn validate_input_port(
    module: &ModuleInstance,
    port: &str,
) -> Result<usize, Box<dyn std::error::Error>> {
    let m = module.module();
    let index = m.input_port_index(port).ok_or_else(|| {
        format!(
            "Module '{}' does not have input port '{}'. Available: {:?}",
            m.name(),
            port,
            m.inputs()
        )
    })?;
    Ok(index)
}
