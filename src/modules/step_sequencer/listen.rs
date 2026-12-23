//! Clocks a sequencer in a test and notes what it plays.

use std::ops::Range;

use crate::Module;

/// What a sequencer puts out on one sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Heard {
    pub frequency: f32,
    pub gate: bool,
    pub velocity: f32,
}

/// Plays `seq` for `samples`, a clock edge at each of `edges`.
pub(crate) fn listen(seq: &mut dyn Module, edges: &[usize], samples: usize) -> Vec<Heard> {
    listen_with(seq, edges, samples, |_, _| ())
}

/// [`listen`], with `before` run ahead of each sample.
pub(crate) fn listen_with(
    seq: &mut dyn Module,
    edges: &[usize],
    samples: usize,
    mut before: impl FnMut(&mut dyn Module, usize),
) -> Vec<Heard> {
    (0..samples)
        .map(|n| {
            before(seq, n);
            let edge = f32::from(edges.contains(&n));
            seq.set_input("clock", edge).unwrap();
            seq.process(1);
            let read = |port| seq.get_output(port).unwrap();
            Heard {
                frequency: read("frequency"),
                gate: read("gate") > 0.5,
                velocity: read("velocity"),
            }
        })
        .collect()
}

/// `count` clock edges, `period` samples apart from sample 0.
pub(crate) fn every(period: usize, count: usize) -> Vec<usize> {
    (0..count).map(|n| n * period).collect()
}

/// The samples of `range` the gate rises on.
pub(crate) fn attacks(heard: &[Heard], range: Range<usize>) -> Vec<usize> {
    range
        .filter(|&n| heard[n].gate && (n == 0 || !heard[n - 1].gate))
        .collect()
}
