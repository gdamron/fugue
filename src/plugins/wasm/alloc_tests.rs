//! The host side of the input and output paths makes no allocation per call.

use super::fixture;
use crate::alloc_counter::allocator_events;

#[test]
fn set_input_and_set_control_make_no_host_allocation() {
    let path = fixture::component_path();
    let mut graph_module =
        super::load_component_module(&path, 48_000, "{}", &fixture::manifest()).expect("load");
    let module = graph_module.module_mut();
    // Warm up: the first call into each export may set up guest state.
    module.set_input("frequency", 440.0).expect("set input");
    module.set_control("frequency", 440.0).expect("set control");

    let (results, allocs, frees) = allocator_events(|| {
        (
            module.set_input("frequency", 220.0),
            module.set_control("frequency", 220.0),
        )
    });

    assert_eq!(results, (Ok(()), Ok(())));
    assert_eq!((allocs, frees), (0, 0));
}

#[test]
fn set_input_block_lowers_the_input_block_without_a_host_allocation() {
    let path = fixture::component_path();
    let mut module =
        super::WasmModule::load(&path, 48_000, "{}", &fixture::manifest()).expect("load");
    module.init_ports().expect("ports");
    module.input_blocks[0][..64].fill(24_000.0);
    // Warm up the export.
    let call = |module: &mut super::WasmModule| {
        module
            .set_input_block
            .call(&mut module.store, (0, &module.input_blocks[0][..64]))
            .map(|(result,)| result)
    };
    call(&mut module).expect("call").expect("set input block");

    let (result, allocs, frees) = allocator_events(|| call(&mut module));

    assert!(matches!(result, Ok(Ok(()))));
    assert_eq!((allocs, frees), (0, 0));
}

#[test]
fn process_copies_the_emitted_output_without_a_host_allocation() {
    let path = fixture::component_path();
    let mut graph_module =
        super::load_component_module(&path, 48_000, "{}", &fixture::manifest()).expect("load");
    let module = graph_module.module_mut();
    module.set_input_connected(0, true);
    module.input_block_mut(0)[..64].fill(12_000.0);
    // Warm up: the first block may set up guest state.
    assert!(module.process(64));

    let (active, allocs, frees) = allocator_events(|| module.process(64));

    assert!(active);
    assert_eq!((allocs, frees), (0, 0));
    // The fixture's phase ramps by a quarter per sample, from where the
    // warm-up block left it.
    assert_eq!(&module.output_block(0)[..4], &[0.0, 0.25, 0.5, 0.75]);
}
