use fugue::dsp::{Factor, Oversampler};
use fugue::MAX_BLOCK;

#[path = "../support/counting_alloc.rs"]
mod counting_alloc;

use counting_alloc::measured;

#[test]
fn process_does_not_allocate() {
    for factor in [Factor::Two, Factor::Four] {
        for len in [1, 64, MAX_BLOCK] {
            let mut os = Oversampler::new(factor, 48_000);
            let mut block = vec![0.25f32; len];
            let ((), counts) = measured(|| {
                for _ in 0..8 {
                    os.process(&mut block, |hi| hi.iter_mut().for_each(|s| *s = s.tanh()));
                }
            });
            assert_eq!(counts, (0, 0), "{factor:?}, block of {len}");
        }
    }
}
