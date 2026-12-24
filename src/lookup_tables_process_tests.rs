//! No module's `process()` builds a lookup table, even where nothing
//! readied them: a module that reads a table builds it as it is made, on
//! the control thread that makes it. The tables are built once per
//! process, so this runs in a process of its own, where no other test has
//! readied or built them first.

use std::process::Command;

use super::*;
use crate::module_config::tests::registry::base_config;
use crate::{Module, MAX_BLOCK};

/// Set in the process the check runs alone in.
const ALONE: &str = "FUGUE_LOOKUP_TABLES_ALONE";

/// What that process prints once the check has run to its end.
const CHECKED: &str = "every module's tables checked";

#[test]
fn no_module_process_builds_a_table_when_none_was_readied() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "lookup_tables::process_tests::alone",
            "--ignored",
            "--test-threads=1",
            "--nocapture",
        ])
        .env(ALONE, "1")
        .output()
        .unwrap();
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{printed}");
    assert!(
        printed.contains(CHECKED),
        "the check did not run: is `alone` still where this looks for it?\n{printed}"
    );
}

/// Every table's reads so far.
fn reads() -> Vec<usize> {
    ALL.iter().map(|table| table.reads()).collect()
}

/// The tables read since `before`, by their place in `ALL`.
fn read_since(before: &[usize]) -> Vec<usize> {
    let now = reads();
    (0..ALL.len()).filter(|&i| now[i] > before[i]).collect()
}

/// Runs `module` for some blocks with every input a square wave between 0
/// and 1, so clocks and gates rise and fall.
fn play(module: &mut dyn Module) {
    let inputs = module.inputs().len();
    for index in 0..inputs {
        module.set_input_connected(index, true);
    }
    let frames = MAX_BLOCK.min(64);
    for block in 0..16 {
        for index in 0..inputs {
            let buffer = module.input_block_mut(index);
            for (frame, sample) in buffer[..frames].iter_mut().enumerate() {
                let at = block * frames + frame;
                *sample = if (at / 4).is_multiple_of(2) { 1.0 } else { 0.0 };
            }
        }
        module.process(frames);
    }
}

#[test]
#[ignore = "runs alone, in a process of its own: see no_module_process_builds_a_table_when_none_was_readied"]
fn alone() {
    if std::env::var_os(ALONE).is_none() {
        return;
    }
    assert!(
        ALL.iter().all(|table| !table.is_built()),
        "a table was built before any module was"
    );
    let registry = crate::ModuleRegistry::default();
    let mut configs: Vec<(String, serde_json::Value)> = registry
        .types()
        // Building a sink may open a file or stream; sinks read no table.
        .filter(|type_id| !registry.is_sink(type_id))
        .map(|type_id| (type_id.to_string(), base_config(type_id)))
        .collect();
    // Steps to play: an empty pattern reads no frequency.
    configs.push((
        "step_sequencer".into(),
        serde_json::json!({ "pattern": [0, 4, 7] }),
    ));
    let mut failures = Vec::new();
    let mut read_in_process = Vec::new();
    let mut not_built = Vec::new();
    for (type_id, config) in &configs {
        let before = reads();
        let Ok(mut built) = registry.build(type_id, 48_000, config) else {
            not_built.push(type_id.clone());
            continue;
        };
        built.module.module_mut().prepare_for_publication();
        let made = read_since(&before);
        let before = reads();
        let builds = super::tests::builds();
        let ((), allocs, frees) =
            crate::alloc_counter::allocator_events(|| play(built.module.module_mut()));
        let played = read_since(&before);
        if super::tests::builds() != builds || (allocs, frees) != (0, 0) {
            failures.push(format!(
                "'{type_id}' {config}: process built {} tables, {allocs} allocations, {frees} frees",
                super::tests::builds() - builds
            ));
        }
        // Read as it played, but not as it was made: built by whichever
        // reader came first, here or on the audio thread.
        let unforced: Vec<usize> = played
            .iter()
            .filter(|i| !made.contains(i))
            .copied()
            .collect();
        if !unforced.is_empty() {
            failures.push(format!(
                "'{type_id}' {config}: process read tables {unforced:?} of ALL it did not build as it was made"
            ));
        }
        if !played.is_empty() {
            read_in_process.push(type_id.clone());
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    // A host readies the tables in `ALL` so no module builds one later: a
    // table built here but left out of `ALL` would be.
    assert_eq!(
        super::tests::builds(),
        ALL.iter().filter(|table| table.is_built()).count(),
        "a module reads a table missing from ALL"
    );
    // The run reaches the frequency readers' process paths.
    for reader in ["step_sequencer", "cell_sequencer", "chance"] {
        assert!(
            read_in_process.iter().any(|t| t == reader),
            "'{reader}' read no table as it played: {read_in_process:?}"
        );
    }
    // Only a type that needs what a test cannot give it goes unbuilt.
    assert!(
        not_built.iter().all(|t| t == "wasm_module"),
        "not built: {not_built:?}"
    );
    println!("{CHECKED}");
}
