//! A plugin built against the WIT loads and processes audio.
#![cfg(all(feature = "plugins", not(target_arch = "wasm32")))]

#[path = "support/child_process.rs"]
mod child_process;
#[path = "support/plugin_guest.rs"]
mod plugin_guest;

#[test]
fn loads_fixture_component_and_processes_audio_block() {
    // Compiled components go in a folder of their own, not under `~/.fugue`.
    let test = "loads_fixture_component_and_processes_audio_block";
    if !child_process::has_folder(fugue::WASM_CACHE_DIR_ENV, test) {
        return;
    }

    let temp = tempfile::tempdir().expect("tempdir");
    let (wasm_path, manifest) = plugin_guest::build(temp.path());
    let mut graph_module =
        fugue::load_component_module(&wasm_path, 48_000, "{}", &manifest).expect("load component");
    let module = graph_module.module_mut();

    assert_eq!(module.name(), "FixtureOscillator");
    assert_eq!(module.inputs(), &["frequency"]);
    assert_eq!(module.outputs(), &["audio"]);

    module.set_input_connected(0, true);
    module.input_block_mut(0)[..2].fill(48_000.0);
    assert!(module.process(2));
    assert_eq!(module.output_block(0)[0], 0.0);
    assert_eq!(module.output_block(0)[1], 0.0);

    module.input_block_mut(0)[..2].fill(24_000.0);
    assert!(module.process(2));
    assert_eq!(module.get_output("audio").expect("get output"), 0.0);
    assert_eq!(module.output_block(0)[1], 0.5);

    module
        .set_input("frequency", 12_000.0)
        .expect("set frequency");
    module
        .set_control("frequency", 12_000.0)
        .expect("set control");
}
