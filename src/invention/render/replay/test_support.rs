//! What the replay's tests share: a live session played by hand, and an
//! offline render of the same document replaying its log.

use crate::invention::manual_backend::{start_manual, Pump, SAMPLE_RATE};
use crate::invention::render::test_support::loaded;
use crate::invention::RunningInvention;
use crate::modules::dac::device_sample;
use crate::{Invention, InventionBuilder, RenderEngine, RequestLog};

/// The device's callback size, which is also the graph's block size.
pub(super) const BLOCK: usize = 64;

/// A live session on a manual backend, and what it sent the DAC.
pub(super) struct Session {
    pub(super) running: RunningInvention,
    pump: Pump,
    /// Both channels, interleaved.
    pub(super) played: Vec<f32>,
}

impl Session {
    pub(super) fn start(document: &str) -> Self {
        let invention = Invention::from_json(document).unwrap();
        let (runtime, _) = InventionBuilder::new(SAMPLE_RATE).build(invention).unwrap();
        let (running, pump) = start_manual(runtime);
        Self {
            running,
            pump,
            played: Vec::new(),
        }
    }

    /// Plays `blocks` blocks more.
    pub(super) fn play(&mut self, blocks: usize) {
        let (left, right) = self.pump.render_stereo(blocks);
        self.played
            .extend(left.into_iter().zip(right).flat_map(|(l, r)| [l, r]));
    }

    /// Ends the session: its exported log, through JSON, and what played.
    pub(super) fn finish(self) -> (RequestLog, Vec<f32>) {
        let json = serde_json::to_string(&self.running.request_log()).unwrap();
        self.running.stop();
        (serde_json::from_str(&json).unwrap(), self.played)
    }
}

/// An offline render of `document` as loaded, in device-sized calls, as
/// long as `played`, replaying `log` when there is one.
pub(super) fn offline(
    document: &str,
    log: Option<&RequestLog>,
    played: &[f32],
) -> (RenderEngine, Vec<f32>) {
    let mut engine = loaded(document);
    if let Some(log) = log {
        engine.replay(log).unwrap();
    }
    let mut out = vec![0.0f32; played.len()];
    for chunk in out.chunks_mut(2 * BLOCK) {
        engine.render_interleaved(chunk).unwrap();
    }
    (engine, out)
}

/// An offline replay of `log` over `document`, none of it refused.
pub(super) fn replayed(document: &str, log: &RequestLog, played: &[f32]) -> Vec<f32> {
    let (engine, out) = offline(document, Some(log), played);
    assert_eq!(engine.replay_refused(), 0);
    out
}

/// The first frame a render differs on, bit for bit, from what the device
/// clamp made of `played`.
pub(super) fn first_difference(played: &[f32], render: &[f32]) -> Option<usize> {
    let heard = played.iter().map(|sample| device_sample(*sample).to_bits());
    let rendered = render.iter().map(|sample| sample.to_bits());
    let first = heard.zip(rendered).position(|(a, b)| a != b);
    first.map(|at| at / 2)
}
