//! A render's pacing natively and on an engine: short of time when the hook
//! makes it so, never when nothing paces it, and nothing allocated, freed or
//! locked on the audio thread along the way.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::stepped_clock::SteppedClock;
use super::RetireFractions;
use crate::alloc_counter::allocator_events;
use crate::invention::development::rest::retire::threshold;
use crate::modules::dac::BlockRenderFn;
use crate::{
    AudioBackend, AudioDiagnostics, ForcedSlow, Invention, InventionBuilder, RenderEngine,
    RunningInvention,
};

const RATE: u32 = 48_000;
pub(super) const BLOCK: usize = 128;
pub(super) const SECOND: usize = RATE as usize;

fn wire(from: &str, from_port: &str, to: &str, to_port: &str) -> Value {
    json!({ "from": from, "from_port": from_port, "to": to, "to_port": to_port })
}

/// A sine into the output.
pub(super) fn quiet() -> Invention {
    serde_json::from_value(json!({ "version": "1.0.0",
        "modules": [
            { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [wire("osc", "audio", "dac", "audio_left")] }))
    .unwrap()
}

/// Two voices of a struck resonator, struck at 0.25 s and 1.75 s of each
/// 4 s, whose tails ring down and retire.
pub(super) fn ringing() -> Invention {
    serde_json::from_value(ringing_document()).unwrap()
}

/// [`ringing`] with a second bank of bells struck alike, into the right.
fn ringing_twice() -> Invention {
    let mut document = ringing_document();
    let bells = json!({ "id": "more", "type": "bell", "config": { "voice_count": 2 } });
    document["modules"].as_array_mut().unwrap().push(bells);
    let connections = document["connections"].as_array_mut().unwrap();
    connections.push(wire("seq", "gate", "more", "gate"));
    connections.push(wire("more", "audio", "dac", "audio_right"));
    serde_json::from_value(document).unwrap()
}

fn ringing_document() -> Value {
    let voice = json!({ "version": "1.0.0",
        "modules": [
            { "id": "env", "type": "adsr", "config": {
                "attack": 0.001, "decay": 0.02, "sustain": 0.0, "release": 0.02 } },
            { "id": "burst", "type": "oscillator", "config": { "frequency": 660.0 } },
            { "id": "strike", "type": "vca" },
            { "id": "body", "type": "resonator", "config": {
                "model": "modal", "damping": 0.3, "frequency": 220.0 } }
        ],
        "connections": [
            wire("env", "envelope", "strike", "level"),
            wire("burst", "audio", "strike", "audio"),
            wire("strike", "audio", "body", "audio"),
        ],
        "inputs": [{ "name": "gate", "to": "env", "to_port": "gate" }],
        "outputs": [{ "name": "audio", "from": "body", "from_port": "audio" }] });
    let mut pattern = vec![json!({ "note": null }); 16];
    pattern[1] = json!({ "note": 0 });
    pattern[7] = json!({ "note": 0 });
    json!({ "version": "1.0.0",
        "developments": [{ "name": "bell", "definition": voice }],
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 120 } },
            { "id": "seq", "type": "step_sequencer", "config": {
                "step_count": 16, "gate_length": 0.4, "pattern": pattern } },
            { "id": "bells", "type": "bell", "config": { "voice_count": 2 } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            wire("clock", "beat_x2", "seq", "clock"),
            wire("seq", "gate", "bells", "gate"),
            wire("bells", "audio", "dac", "audio_left"),
        ] })
}

/// A device that reports diagnostics, so the render is paced, whose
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

pub(super) fn engine(piece: Invention, paced: bool) -> RenderEngine {
    let mut engine = RenderEngine::new(RATE);
    engine.load_invention(piece).unwrap();
    engine.set_block_size(BLOCK);
    engine.set_paced(paced);
    engine
}

pub(super) fn render(engine: &mut RenderEngine, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; frames * 2];
    for chunk in out.chunks_mut(BLOCK * 2) {
        engine.render_interleaved(chunk).unwrap();
    }
    out
}

#[test]
fn short_of_time_tightens_the_threshold_to_60_db_or_keeps_a_tighter_one() {
    let fractions = |decibels| {
        let fractions = RetireFractions::of(decibels);
        [fractions.at(false), fractions.at(true)]
    };
    assert_eq!(fractions(80.0), [threshold(80.0), threshold(60.0)]);
    assert_eq!(fractions(30.0), [threshold(30.0), threshold(30.0)]);
}

/// The driver's hook applies from the first callback after the stream
/// starts; a device-paced stream measures it, and is short of time after
/// a second of it.
#[test]
fn a_device_paced_stream_takes_the_backends_hook_and_is_short_of_time() {
    let _clock = SteppedClock::start();
    let (running, render) = on_a_device(quiet());
    assert_eq!(running.time_health(), (false, None));
    callbacks(&render, SECOND);
    let (short, share) = running.time_health();
    assert!(short, "short at a 90% hook");
    assert!((0.89..0.92).contains(&share.unwrap()), "{share:?}");
    // With the hook off, calm seconds bring it back after the fifth.
    running.set_forced_slow(ForcedSlow::Off);
    callbacks(&render, 4 * SECOND);
    assert!(running.time_health().0, "short after four calm seconds");
    callbacks(&render, SECOND);
    assert!(!running.time_health().0, "not short after the fifth");
    render.lock().unwrap().take();
}

/// The callbacks that measure, slow, close windows, turn short of time,
/// retire a tail under the tighter threshold and recover allocate and free
/// nothing.
#[test]
fn measuring_and_slowing_a_live_render_allocates_and_frees_nothing() {
    let _clock = SteppedClock::start();
    let (running, render) = on_a_device(ringing());
    // The first callback settles whatever is set up lazily.
    callbacks(&render, BLOCK);
    let ((), allocs, frees) = allocator_events(|| callbacks(&render, 2 * SECOND - BLOCK));
    assert_eq!((allocs, frees), (0, 0), "short of time");
    assert!(running.time_health().0);
    running.set_forced_slow(ForcedSlow::StallEverySecond { ms: 2.0 });
    let ((), allocs, frees) = allocator_events(|| callbacks(&render, 6 * SECOND));
    assert_eq!((allocs, frees), (0, 0), "stalls and the recovery");
    assert!(!running.time_health().0);
    render.lock().unwrap().take();
}

/// A paced engine is short of time at 90%; the same piece unpaced at 150%
/// is never short, measures nothing, and renders what it renders with the
/// hook off.
#[test]
fn an_engine_is_short_only_when_paced() {
    let _clock = SteppedClock::start();
    let mut paced = engine(quiet(), true);
    paced.set_forced_slow(ForcedSlow::Share(0.9));
    render(&mut paced, SECOND);
    assert!(paced.time_health().0);

    let mut plain = engine(ringing(), false);
    let expected = render(&mut plain, SECOND / 2);
    let mut slow = engine(ringing(), false);
    slow.set_forced_slow(ForcedSlow::Share(1.5));
    let heard = render(&mut slow, SECOND / 2);
    assert_eq!(slow.time_health(), (false, None));
    assert!(expected
        .iter()
        .zip(&heard)
        .all(|(a, b)| a.to_bits() == b.to_bits()));
}

/// A load starts the windows over; the hook stays.
#[test]
fn a_load_starts_an_engines_windows_over() {
    let _clock = SteppedClock::start();
    let mut engine = engine(quiet(), true);
    engine.set_forced_slow(ForcedSlow::Share(0.9));
    render(&mut engine, SECOND);
    assert!(engine.time_health().0);
    engine.load_invention(quiet()).unwrap();
    engine.set_block_size(BLOCK);
    assert_eq!(engine.time_health(), (false, None));
    render(&mut engine, SECOND);
    assert!(
        engine.time_health().0,
        "the hook is the engine's, not the piece's"
    );
}

/// Only the host can tell a late render: the status counts each it notes,
/// until the next load.
#[test]
fn late_renders_a_host_notes_count_until_the_next_load() {
    let mut engine = engine(quiet(), true);
    let late = |engine: &RenderEngine| engine.status().render.unwrap().late_renders;
    engine.record_late_render();
    engine.record_late_render();
    assert_eq!(late(&engine), 2);
    engine.load_invention(quiet()).unwrap();
    assert_eq!(late(&engine), 0);
}

/// A hook no spin can reach (an infinite share, from any setter) is off:
/// the render returns instead of spinning forever.
#[test]
fn an_unreachable_hook_is_off_at_every_setter() {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut engine = engine(quiet(), true);
        engine.set_forced_slow(ForcedSlow::Share(f32::INFINITY));
        render(&mut engine, BLOCK);
        let (running, render) = on_a_device(quiet());
        running.set_forced_slow(ForcedSlow::StallEverySecond { ms: f32::NAN });
        callbacks(&render, SECOND);
        render.lock().unwrap().take();
        done.send(()).unwrap();
    });
    let waited = finished.recv_timeout(std::time::Duration::from_secs(20));
    assert!(waited.is_ok(), "a render spun on an unreachable hook");
}

/// The audio thread publishes what the graph counts: every voice and the
/// instance holding them, and the tails retired, here both while short.
#[test]
fn a_live_render_reports_its_voices_and_the_tails_retired_while_short() {
    let _clock = SteppedClock::start();
    let (running, render) = on_a_device(ringing());
    callbacks(&render, SECOND);
    running.set_forced_slow(ForcedSlow::Off);
    callbacks(&render, 3 * SECOND);
    let report = crate::OrchestrationRuntime::status(&running)
        .render
        .unwrap();
    assert!(report.short_of_time, "four calm seconds are not five");
    assert_eq!(report.voices_resting + report.voices_awake, 3);
    assert_eq!(report.voices_awake, 0, "both tails retired: {report:?}");
    assert_eq!(report.tails_retired, 2);
    assert_eq!(report.tails_retired_short_of_time, 2);
    assert_eq!(report.late_renders, 0, "the test device records no timing");
    render.lock().unwrap().take();
}

/// A stream no device paces reports its counts and measures nothing.
#[test]
fn an_unpaced_stream_reports_no_share() {
    let _clock = SteppedClock::start();
    let (runtime, _) = InventionBuilder::new(RATE).build(ringing()).unwrap();
    let (running, pump) = crate::invention::manual_backend::start_manual(runtime);
    running.set_forced_slow(ForcedSlow::Share(2.0));
    pump.render(48_000 / 64);
    let report = crate::OrchestrationRuntime::status(&running)
        .render
        .unwrap();
    assert_eq!((report.short_of_time, report.time_share), (false, None));
    assert_eq!(report.voices_resting + report.voices_awake, 3);
}

/// [`ringing`] with `voices` voices of bells ringing at `frequency`.
pub(super) fn ringing_with(voices: usize, frequency: f64) -> Invention {
    let mut document = ringing_document();
    document["modules"][2]["config"]["voice_count"] = json!(voices);
    document["developments"][0]["definition"]["modules"][3]["config"]["frequency"] =
        json!(frequency);
    serde_json::from_value(document).unwrap()
}

/// The tails retired as the status and the engine's own count tell them,
/// after the next block (which lands a reload's install).
pub(super) fn tails_after_a_block(engine: &mut RenderEngine) -> (u64, u64) {
    render(engine, BLOCK);
    let status = engine.status().render.unwrap().tails_retired;
    (status, engine.tails_retired())
}

/// A reload that removes a bank keeps the tails it retired, and counts what
/// the bank it keeps retires before the next fold (here all of a 4 s render
/// in one call); a count-only change that takes over the playing voices
/// and a rebuild each keep the count as it was. The status and the
/// engine's own count agree throughout.
#[test]
fn a_reload_keeps_the_tails_a_removed_module_retired() {
    let mut engine = engine(ringing_twice(), false);
    render(&mut engine, 4 * SECOND - BLOCK);
    assert_eq!(
        tails_after_a_block(&mut engine),
        (4, 4),
        "two banks, two each"
    );
    engine.reload(ringing()).unwrap();
    let mut out = vec![0.0f32; 4 * SECOND * 2];
    engine.render_interleaved(&mut out).unwrap();
    let removed = tails_after_a_block(&mut engine);
    assert_eq!(removed, (6, 6), "the bank kept retires two more");
    engine.reload(ringing_with(4, 220.0)).unwrap();
    let grown = tails_after_a_block(&mut engine);
    assert_eq!(grown, removed, "a count-only grow takes the voices over");
    engine.reload(ringing_with(4, 330.0)).unwrap();
    let rebuilt = tails_after_a_block(&mut engine);
    assert_eq!(rebuilt, removed, "a rebuild keeps what the bank retired");
}
