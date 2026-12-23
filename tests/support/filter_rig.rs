//! The `filter` module built through the public registry, with live writes
//! placed on exact frames.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use fugue::{GraphModule, ModuleRegistry};
use serde_json::Value;

/// The most frames in one `process` call.
pub const BLOCK: usize = 128;

/// The `filter` module built through the public registry, ports by name.
pub struct Filter {
    module: GraphModule,
    audio: usize,
    cutoff: usize,
}

/// A live write: (frame before which it is made, control key, value).
/// Bools are 1.0 / 0.0.
pub type Write = (usize, &'static str, f32);

/// A filter at `rate`, its audio input connected.
pub fn filter_at(rate: u32, config: &Value) -> Filter {
    let built = ModuleRegistry::default()
        .build("filter", rate, config)
        .unwrap_or_else(|err| panic!("filter builds with {config}: {err}"));
    let module = built.module;
    let port = |name: &str| {
        module
            .module()
            .input_port_index(name)
            .unwrap_or_else(|| panic!("filter has an input named {name}"))
    };
    let (audio, cutoff) = (port("audio"), port("cutoff"));
    assert_eq!(module.module().output_port_index("audio"), Some(0));
    let mut f = Filter {
        module,
        audio,
        cutoff,
    };
    f.module.module_mut().set_input_connected(audio, true);
    f
}

/// A filter at 48 kHz.
pub fn filter(config: Value) -> Filter {
    filter_at(48_000, &config)
}

impl Filter {
    pub fn set(&mut self, key: &str, value: f32) {
        (self.module.module_mut().set_control(key, value))
            .unwrap_or_else(|err| panic!("filter accepts {key} = {value}: {err}"));
    }

    /// Renders `input` in blocks of at most `BLOCK`, split so each write in
    /// `writes` lands exactly before its frame. With `cutoff_in`, the
    /// `cutoff` input is connected and fed it sample by sample (Hz).
    pub fn run_with(
        &mut self,
        input: &[f32],
        writes: &[Write],
        cutoff_in: Option<&[f32]>,
    ) -> Vec<f32> {
        if cutoff_in.is_some() {
            let idx = self.cutoff;
            self.module.module_mut().set_input_connected(idx, true);
        }
        let mut out = Vec::with_capacity(input.len());
        let mut pos = 0;
        while pos < input.len() {
            for &(at, key, value) in writes {
                if at == pos {
                    self.set(key, value);
                }
            }
            let next_write = (writes.iter().map(|w| w.0))
                .filter(|&at| at > pos)
                .min()
                .unwrap_or(usize::MAX);
            let end = (pos + BLOCK).min(input.len()).min(next_write);
            let n = end - pos;
            let (audio, cutoff) = (self.audio, self.cutoff);
            let m = self.module.module_mut();
            m.input_block_mut(audio)[..n].copy_from_slice(&input[pos..end]);
            if let Some(c) = cutoff_in {
                m.input_block_mut(cutoff)[..n].copy_from_slice(&c[pos..end]);
            }
            m.process(n);
            out.extend_from_slice(&m.output_block(0)[..n]);
            pos = end;
        }
        out
    }

    pub fn run(&mut self, input: &[f32], writes: &[Write]) -> Vec<f32> {
        self.run_with(input, writes, None)
    }
}
