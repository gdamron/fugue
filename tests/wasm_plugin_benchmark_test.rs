//! How much slower a component module renders than the same one built in.
#![cfg(all(feature = "plugins", not(target_arch = "wasm32")))]

#[path = "support/child_process.rs"]
mod child_process;
#[path = "support/plugin_guest.rs"]
mod plugin_guest;

use std::path::Path;
use std::time::{Duration, Instant};

use fugue::{Module, Oscillator, OscillatorType};

const SAMPLE_RATE: u32 = 48_000;
// Component calls have fixed overhead, so the acceptance benchmark uses a
// low-latency block that still amortizes the WIT boundary.
const BLOCK: usize = 128;
const FRAMES: usize = SAMPLE_RATE as usize;

fn render_native() -> Duration {
    let mut oscillator =
        Oscillator::new(SAMPLE_RATE, OscillatorType::Sawtooth).with_frequency(440.0);

    let start = Instant::now();
    for _ in 0..(FRAMES / BLOCK) {
        oscillator.process(BLOCK);
        std::hint::black_box(oscillator.output_block(0)[0]);
    }
    start.elapsed()
}

fn render_wasm(wasm_path: &Path, manifest: &fugue::PackageManifest) -> Duration {
    let mut graph_module =
        fugue::load_component_module(wasm_path, SAMPLE_RATE, "{}", manifest).expect("load");
    let module = graph_module.module_mut();
    module
        .set_control("frequency", 440.0)
        .expect("set frequency");

    let start = Instant::now();
    for _ in 0..(FRAMES / BLOCK) {
        module.process(BLOCK);
        std::hint::black_box(module.output_block(0)[0]);
    }
    start.elapsed()
}

#[test]
#[ignore = "local performance check; run with --ignored --nocapture"]
fn wasm_fixture_oscillator_overhead_is_within_target() {
    // Compiled components go in a folder of their own, not under `~/.fugue`.
    let test = "wasm_fixture_oscillator_overhead_is_within_target";
    if !child_process::has_folder(fugue::WASM_CACHE_DIR_ENV, test) {
        return;
    }
    let temp = tempfile::tempdir().expect("tempdir");
    let (component, manifest) = plugin_guest::build(temp.path());

    // Warm cache and JIT paths before measuring.
    std::hint::black_box(render_native());
    std::hint::black_box(render_wasm(&component, &manifest));

    let native = render_native();
    let wasm = render_wasm(&component, &manifest);
    let ratio = wasm.as_secs_f64() / native.as_secs_f64();

    eprintln!("wasm fixture oscillator: native={native:?}, wasm={wasm:?}, overhead={ratio:.2}x");
    assert!(
        ratio <= 2.0,
        "WASM oscillator overhead target is <=2x; measured {ratio:.2}x"
    );
}
