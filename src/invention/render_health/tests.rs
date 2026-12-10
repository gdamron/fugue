//! The forced-slow hook natively and on an engine: a render takes what the
//! hook asks, plays what it would without it, and allocates, frees and
//! locks nothing on the audio thread along the way.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::alloc_counter::allocator_events;
use crate::modules::dac::BlockRenderFn;
use crate::{
    AudioBackend, AudioDiagnostics, ForcedSlow, Invention, InventionBuilder, RenderEngine,
    RunningInvention,
};

const RATE: u32 = 48_000;
const BLOCK: usize = 128;
const SECOND: usize = RATE as usize;

fn wire(from: &str, from_port: &str, to: &str, to_port: &str) -> Value {
    json!({ "from": from, "from_port": from_port, "to": to, "to_port": to_port })
}

/// A sine into the output.
fn quiet() -> Invention {
    serde_json::from_value(json!({ "version": "1.0.0",
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [wire("osc", "audio", "dac", "audio_left")] }))
    .unwrap()
}

/// A device that reports diagnostics and asks for a 90% hook, whose
/// callbacks the test makes.
struct Device {
    render: Arc<Mutex<Option<BlockRenderFn>>>,
    diagnostics: Arc<AudioDiagnostics>,
}

impl AudioBackend for Device {
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn start(&mut self, render: BlockRenderFn) -> Result<(), Box<dyn std::error::Error>> {
        *self.render.lock().unwrap() = Some(render);
        Ok(())
    }
    fn stop(&mut self) {
        self.render.lock().unwrap().take();
    }
    fn diagnostics(&self) -> Option<Arc<AudioDiagnostics>> {
        Some(self.diagnostics.clone())
    }
    fn forced_slow(&self) -> ForcedSlow {
        ForcedSlow::Share(0.9)
    }
}

/// A running invention on a [`Device`], and its render function.
fn on_a_device(piece: Invention) -> (RunningInvention, Arc<Mutex<Option<BlockRenderFn>>>) {
    let (runtime, _) = InventionBuilder::new(RATE).build(piece).unwrap();
    let render = Arc::new(Mutex::new(None));
    let device = Device {
        render: render.clone(),
        diagnostics: Arc::new(AudioDiagnostics::new()),
    };
    (runtime.start_with_backend(device).unwrap(), render)
}

/// `frames` frames in device callbacks of [`BLOCK`] frames, on this thread.
fn callbacks(render: &Mutex<Option<BlockRenderFn>>, frames: usize) {
    let mut render = render.lock().unwrap();
    let render = render.as_mut().unwrap();
    let (mut left, mut right) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
    for _ in 0..frames / BLOCK {
        render(&mut left, &mut right);
    }
}

fn engine(piece: Invention) -> RenderEngine {
    let mut engine = RenderEngine::new(RATE);
    engine.load_invention(piece).unwrap();
    engine.set_block_size(BLOCK);
    engine
}

fn render(engine: &mut RenderEngine, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; frames * 2];
    for chunk in out.chunks_mut(BLOCK * 2) {
        engine.render_interleaved(chunk).unwrap();
    }
    out
}

/// How long `f` takes.
fn timed(f: impl FnOnce()) -> Duration {
    let started = Instant::now();
    f();
    started.elapsed()
}

/// The driver's hook applies from the first callback after the stream
/// starts: a second of audio at 90% takes at least 0.9 s, less what the
/// last render spun over.
#[test]
fn a_live_render_takes_the_backends_hook() {
    let (_running, render) = on_a_device(quiet());
    let took = timed(|| callbacks(&render, SECOND));
    assert!(took >= Duration::from_millis(850), "{took:?}");
    render.lock().unwrap().take();
}

/// The callbacks that spin a share and a stall allocate and free nothing.
#[test]
fn slowing_a_live_render_allocates_and_frees_nothing() {
    let (running, render) = on_a_device(quiet());
    // The first callback settles whatever is set up lazily.
    callbacks(&render, BLOCK);
    let ((), allocs, frees) = allocator_events(|| callbacks(&render, SECOND / 2));
    assert_eq!((allocs, frees), (0, 0), "a share");
    running.set_forced_slow(ForcedSlow::StallEverySecond { ms: 2.0 });
    let ((), allocs, frees) = allocator_events(|| callbacks(&render, 2 * SECOND));
    assert_eq!((allocs, frees), (0, 0), "stalls");
    render.lock().unwrap().take();
}

/// An engine slowed to 150% takes that long, and renders exactly what it
/// renders with the hook off; the hook stays across a load.
#[test]
fn a_slowed_engine_renders_what_it_would_without_the_hook() {
    let mut plain = engine(quiet());
    let expected = render(&mut plain, SECOND / 4);
    let mut slow = engine(quiet());
    slow.set_forced_slow(ForcedSlow::Share(1.5));
    let mut heard = Vec::new();
    let took = timed(|| heard = render(&mut slow, SECOND / 4));
    assert!(took >= Duration::from_millis(350), "{took:?}");
    assert!(expected
        .iter()
        .zip(&heard)
        .all(|(a, b)| a.to_bits() == b.to_bits()));
    slow.load_invention(quiet()).unwrap();
    let took = timed(|| drop(render(&mut slow, SECOND / 4)));
    assert!(took >= Duration::from_millis(350), "{took:?}");
}

/// A hook no spin can reach (an infinite share, from any setter) is off:
/// the render returns instead of spinning forever.
#[test]
fn an_unreachable_hook_is_off_at_every_setter() {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut engine = engine(quiet());
        engine.set_forced_slow(ForcedSlow::Share(f32::INFINITY));
        render(&mut engine, BLOCK);
        let (running, render) = on_a_device(quiet());
        running.set_forced_slow(ForcedSlow::StallEverySecond { ms: f32::NAN });
        callbacks(&render, SECOND);
        render.lock().unwrap().take();
        done.send(()).unwrap();
    });
    let waited = finished.recv_timeout(Duration::from_secs(20));
    assert!(waited.is_ok(), "a render spun on an unreachable hook");
}
