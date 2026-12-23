//! A running invention whose audio callback the test calls by hand, on its
//! own thread, so what has been rendered at any moment is exact.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use fugue::{AudioBackend, Invention, InventionBuilder, InventionRuntime, RunningInvention};

/// The sample rate the backend reports.
pub const RATE: u32 = 48_000;
/// Frames in one callback.
pub const BLOCK: usize = 64;

type Render = Box<dyn FnMut(&mut [f32], &mut [f32]) + Send>;

/// Calls the audio callback of the invention started with it.
pub struct Pump(Arc<Mutex<Option<Render>>>);

struct Backend(Arc<Mutex<Option<Render>>>);

impl AudioBackend for Backend {
    fn sample_rate(&self) -> u32 {
        RATE
    }

    fn start(&mut self, render: Render) -> Result<(), Box<dyn std::error::Error>> {
        *self.0.lock().unwrap() = Some(render);
        Ok(())
    }

    fn stop(&mut self) {
        self.0.lock().unwrap().take();
    }
}

/// Starts `runtime`, which renders only when the pump is told to.
pub fn start(runtime: InventionRuntime) -> (RunningInvention, Pump) {
    let slot = Arc::new(Mutex::new(None));
    let running = runtime
        .start_with_backend(Backend(slot.clone()))
        .expect("a backend driven by hand starts");
    (running, Pump(slot))
}

/// Builds `invention` with the built-in modules and starts it.
pub fn play(invention: Invention) -> (RunningInvention, Pump) {
    let (runtime, _) = InventionBuilder::new(RATE)
        .build(invention)
        .unwrap_or_else(|e| panic!("builds live: {e}"));
    start(runtime)
}

impl Pump {
    /// One callback that fills `left` and `right`.
    pub fn callback(&self, left: &mut [f32], right: &mut [f32]) {
        (self.0.lock().unwrap().as_mut().expect("still running"))(left, right);
    }

    /// `blocks` callbacks of [`BLOCK`] frames, as (left, right). The buffers
    /// start as NaN, so a sample the graph leaves unwritten shows.
    pub fn render(&self, blocks: usize) -> (Vec<f32>, Vec<f32>) {
        let mut left = vec![f32::NAN; blocks * BLOCK];
        let mut right = vec![f32::NAN; blocks * BLOCK];
        for (l, r) in left.chunks_mut(BLOCK).zip(right.chunks_mut(BLOCK)) {
            self.callback(l, r);
        }
        (left, right)
    }

    /// As [`Self::render`], the left channel alone.
    pub fn left(&self, blocks: usize) -> Vec<f32> {
        self.render(blocks).0
    }

    /// As [`Self::render`], both channels interleaved.
    pub fn interleaved(&self, blocks: usize) -> Vec<f32> {
        let (left, right) = self.render(blocks);
        left.iter()
            .zip(&right)
            .flat_map(|(l, r)| [*l, *r])
            .collect()
    }
}
