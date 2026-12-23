use super::*;

/// A compiled graph of oscillators under `module_ids`, wired by
/// `connections`.
fn test_graph(module_ids: &[&str], connections: &[(&str, &str)]) -> SignalGraph {
    let registry = crate::ModuleRegistry::default();
    let null_config = serde_json::Value::Null;

    let mut modules = IndexMap::new();
    for &id in module_ids {
        let result = registry
            .build("oscillator", 44100, &null_config)
            .expect("oscillator is a valid type");
        modules.insert(id.to_string(), result.module);
    }

    let edges: Vec<RoutingConnection> = connections
        .iter()
        .map(|&(from, to)| RoutingConnection {
            from_module: from.to_string(),
            from_port: "audio".to_string(),
            to_module: to.to_string(),
            to_port: "frequency_mod".to_string(),
        })
        .collect();

    let mut graph = SignalGraph::new(
        modules,
        Vec::new(),
        edges,
        super::MasterObservers::default(),
    );
    graph.recompile();
    graph
}

/// The process groups in order: each its members' ids, and whether it is a
/// feedback group.
fn groups(graph: &SignalGraph) -> Vec<(Vec<&str>, bool)> {
    let id = |&index: &usize| graph.modules.get_index(index).unwrap().0.as_str();
    (graph.topology.process_groups.iter())
        .map(|group| (group.members.iter().map(id).collect(), group.feedback))
        .collect()
}

/// The edges that read the sample before, as `(from, to)` ids.
fn delayed(graph: &SignalGraph) -> Vec<(&str, &str)> {
    let id = |index: usize| graph.modules.get_index(index).unwrap().0.as_str();
    (graph.topology.compiled_routes.iter().enumerate())
        .flat_map(|(to, routes)| routes.iter().map(move |route| (route, to)))
        .filter(|(route, _)| route.delayed)
        .map(|(route, to)| (id(route.from_module), id(to)))
        .collect()
}

#[test]
fn a_chain_runs_in_order_each_module_a_block_at_a_time() {
    let graph = test_graph(&["c", "b", "a"], &[("a", "b"), ("b", "c")]);
    let alone = |id| (vec![id], false);
    assert_eq!(groups(&graph), ["a", "b", "c"].map(alone));
    assert!(delayed(&graph).is_empty());
}

#[test]
fn a_loop_is_one_feedback_group_ahead_of_what_it_feeds() {
    let graph = test_graph(
        &["osc1", "osc2", "dac"],
        &[("osc1", "osc2"), ("osc2", "osc1"), ("osc1", "dac")],
    );
    assert_eq!(
        groups(&graph),
        [(vec!["osc1", "osc2"], true), (vec!["dac"], false)]
    );
    assert_eq!(delayed(&graph), [("osc2", "osc1")]);
}

#[test]
fn a_longer_loop_delays_only_the_edge_that_closes_it() {
    let graph = test_graph(&["a", "b", "c"], &[("a", "b"), ("b", "c"), ("c", "a")]);
    assert_eq!(groups(&graph), [(vec!["a", "b", "c"], true)]);
    assert_eq!(delayed(&graph), [("c", "a")]);
}

/// A live graph compiles its process order on the control thread from the
/// modules' control surfaces; offline render compiles it from the modules.
/// Every built-in type must report the same control targets both ways.
#[test]
fn every_module_type_reports_its_control_targets_on_its_surface() {
    let registry = crate::ModuleRegistry::default();
    let mut checked = Vec::new();
    for type_id in registry.types() {
        if registry.is_sink(type_id) {
            // Building a sink may open a file or stream; sinks expose no
            // control surface.
            continue;
        }
        let Ok(result) = registry.build(type_id, 48_000, &serde_json::json!({})) else {
            continue;
        };
        let from_module = result.module.module().control_targets();
        let from_surface = result
            .control_surface
            .map(|surface| surface.control_targets())
            .unwrap_or_default();
        assert_eq!(from_module, from_surface, "control targets of '{type_id}'");
        checked.push(type_id.to_string());
    }
    for expected in ["control_scheduler", "oscillator", "clock", "mixer", "code"] {
        assert!(
            checked.iter().any(|t| t == expected),
            "'{expected}' was not checked (checked: {checked:?})"
        );
    }
}
