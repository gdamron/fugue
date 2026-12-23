//! A failing guest is signalled, not printed, on the audio thread.

use super::failure::Reason;
use super::*;
use crate::alloc_counter::allocator_events;
use crate::audio_thread::AudioThreadScope;

#[test]
fn a_trapping_guest_mutes_the_module_and_is_reported_through_its_handle() {
    let path = fixture::component_path();
    let (mut module, handle) =
        load_component_parts(&path, 48_000, "{}", &fixture::manifest()).expect("load");
    assert_eq!(handle.failure(), None, "nothing has failed yet");
    assert!(module.process(64));

    module.leave_fuel(0);
    let active = {
        let _audio = AudioThreadScope::enter();
        module.process(64)
    };

    assert!(!active);
    assert!(module.output_block(0)[..64]
        .iter()
        .all(|sample| *sample == 0.0));
    let message = handle.failure().expect("the trap was recorded");
    assert!(
        message.starts_with("wasm module 'FixtureOscillator' failed in `process`: "),
        "{message}"
    );
    assert!(message.ends_with("; muting output"), "{message}");
    // Latched: it stops calling in, and the first failure stands.
    assert!(!module.process(64));
    assert_eq!(handle.failure(), Some(message));
}

#[test]
fn a_guest_error_is_reported_with_the_guests_own_message() {
    let path = fixture::component_path();
    let (mut module, handle) =
        load_component_parts(&path, 48_000, "{}", &fixture::manifest()).expect("load");

    // The fixture guest refuses an input index it does not have.
    module.input_connected = vec![true, true];
    module.input_blocks = vec![[0.0; MAX_BLOCK]; 2];
    assert!(!module.process(64));

    let message = handle.failure().expect("the refusal was recorded");
    assert_eq!(
        message,
        "wasm module 'FixtureOscillator' failed in `set-input-block`: \
         unknown input index: 1; muting output"
    );
}

#[test]
fn signalling_a_failure_makes_no_host_allocation_and_takes_no_lock() {
    let path = fixture::component_path();
    let (mut module, handle) =
        load_component_parts(&path, 48_000, "{}", &fixture::manifest()).expect("load");
    // Built here: what the audio thread moves in already exists.
    let reason = Reason::Guest("refused".to_string());

    let (active, allocs, frees) = allocator_events(|| {
        let _audio = AudioThreadScope::enter();
        module.fail("process", reason)
    });

    assert!(!active);
    assert_eq!((allocs, frees), (0, 0));
    let message = handle.failure().expect("recorded");
    assert!(
        message.contains("failed in `process`: refused"),
        "{message}"
    );
}

#[test]
fn a_failed_guest_is_never_called_again() {
    let path = fixture::component_path();
    let (mut module, _) =
        load_component_parts(&path, 48_000, "{}", &fixture::manifest()).expect("load");
    module.leave_fuel(0);
    assert!(!module.process(64));

    // A call into a trapped store would return an error, allocating it.
    let (results, allocs, frees) = allocator_events(|| {
        let _audio = AudioThreadScope::enter();
        module.set_input_connected(0, true);
        (
            module.set_input("frequency", 220.0),
            module.set_control("frequency", 220.0),
        )
    });
    assert_eq!(results, (Ok(()), Ok(())));
    assert_eq!((allocs, frees), (0, 0));
}

#[test]
fn a_guest_that_traps_on_a_write_is_latched_and_reported() {
    let path = fixture::component_path();
    type Write = fn(&mut WasmModule) -> Result<(), String>;
    let writes: [(&str, Write); 3] = [
        ("set-input", |module| module.set_input("frequency", 220.0)),
        ("set-control", |module| {
            module.set_control("frequency", 220.0)
        }),
        ("set-input-connected", |module| {
            module.set_input_connected(0, true);
            Ok(())
        }),
    ];
    for (export, write) in writes {
        let (mut module, handle) =
            load_component_parts(&path, 48_000, "{}", &fixture::manifest()).expect("load");
        module.set_control("frequency", 440.0).unwrap();
        assert!(module.process(64));
        assert!(module.output_block(0)[..64].iter().any(|x| *x != 0.0));

        module.leave_fuel(0);
        assert_eq!(write(&mut module), Ok(()), "{export}");
        let message = handle.failure().expect(export);
        assert!(
            message.contains(&format!("failed in `{export}`")),
            "{message}"
        );
        assert!(module.output_block(0)[..64].iter().all(|x| *x == 0.0));
        assert!(!module.process(64), "{export}");
    }
}

/// A loaded fixture guest that traps on its first block, with the handle
/// that reads its failure.
pub(crate) fn failing_guest(path: &std::path::Path) -> (GraphModule, WasmModuleHandle) {
    let (mut module, handle) =
        load_component_parts(path, 48_000, "{}", &fixture::manifest()).expect("load");
    // Connecting an input takes 6, a block of one frame over 300.
    module.leave_fuel(100);
    (GraphModule::Module(Box::new(module)), handle)
}
