//! Which frames an analyser produces around audio it lost, checked frame by
//! frame rather than within tolerances.
//!
//! The tap's own tests prove that a reader left behind loses exactly the
//! audio the ring has overwritten. So the losses follow from what a test
//! feeds and when it polls, and from those, which frames had their whole
//! window arrive.

use super::*;
use crate::spectrum::tap::CAPACITY;

/// An analyser being fed silence, with an account of the losses it must
/// meet and the tiles it returned.
struct Stream {
    tap: SpectrumTap,
    analyzer: SpectrumAnalyzer,
    /// Samples fed since the analyser's reader started.
    written: u64,
    /// Each loss, as (stream position, length).
    losses: Vec<(u64, u64)>,
    tiles: Vec<SpectrogramTile>,
}

impl Stream {
    fn new(config: SpectrumConfig) -> Self {
        Self::on(SpectrumTap::new(), config)
    }

    fn on(tap: SpectrumTap, config: SpectrumConfig) -> Self {
        let analyzer = SpectrumAnalyzer::new(tap.reader(), RATE, "test", config).unwrap();
        Self {
            tap,
            analyzer,
            written: 0,
            losses: Vec::new(),
            tiles: Vec::new(),
        }
    }

    fn feed(&mut self, samples: usize) {
        feed_silence(&self.tap, samples);
        self.written += samples as u64;
    }

    /// One pass; returns whether it made a tile.
    fn poll(&mut self) -> bool {
        // Whatever the ring no longer holds is lost at the first read.
        let position = self.analyzer.reader.position();
        let oldest = self.written.saturating_sub(CAPACITY as u64);
        if oldest > position {
            self.losses.push((position, oldest - position));
        }
        let tile = self.analyzer.poll();
        let made = tile.is_some();
        self.tiles.extend(tile);
        made
    }

    fn drain(&mut self) {
        while self.poll() {}
    }

    /// Feeds and drains `blocks` blocks of 1,024 samples.
    fn keep_up(&mut self, blocks: usize) {
        for _ in 0..blocks {
            self.feed(1_024);
            self.drain();
        }
    }

    /// Every frame whose window arrived whole, between the losses.
    fn expected_frames(&self) -> Vec<u64> {
        let size = self.analyzer.config.fft_size as u64;
        let hop = self.analyzer.config.hop_size as u64;
        let mut frames = Vec::new();
        let mut arrived_from = 0u64;
        for (lost_at, lost) in self.losses.iter().copied().chain([(self.written, 0)]) {
            let from = arrived_from.div_ceil(hop);
            frames.extend((from..).take_while(|frame| frame * hop + size <= lost_at));
            arrived_from = lost_at + lost;
        }
        frames
    }

    /// Checks the drained analyser produced exactly the frames it should
    /// have, each at its true position, and nothing stitched across a loss.
    fn assert_frames_match(&self) {
        let lost: u64 = self.losses.iter().map(|(_, lost)| lost).sum();
        assert_eq!(self.analyzer.lost_total(), lost);
        let produced: Vec<u64> = (self.tiles.iter())
            .flat_map(|t| t.start_frame..t.start_frame + u64::from(t.frame_count))
            .collect();
        assert_eq!(produced, self.expected_frames(), "losses {:?}", self.losses);
        for tile in &self.tiles {
            assert!(tile.frame_count <= self.analyzer.config.max_frames_per_tile);
            assert!(
                tile.matches(self.analyzer.meta()),
                "tile {} is misshapen",
                tile.tile_seq
            );
        }
    }
}

/// The feature's headline claim: a stall leaves a gap exactly where the audio
/// was lost, and every frame after it keeps its true position.
#[test]
fn places_the_gap_where_the_audio_was_lost() {
    let mut stream = Stream::new(config());
    stream.keep_up(40);
    // Overrun: far more than the ring holds, with nobody draining.
    stream.feed(200_000);
    stream.keep_up(40);

    // Everything but the last ring-full before the first drain was lost.
    let lost = 200_000 + 1_024 - CAPACITY as u64;
    assert_eq!(stream.analyzer.lost_total(), lost);
    assert_eq!(stream.losses.len(), 1);
    stream.assert_frames_match();
}

/// Stopping and restarting analysis on the same invention is designed in, so
/// a second stream must number its frames by its own audio, not the tap's
/// life.
#[test]
fn a_later_stream_on_the_same_tap_counts_from_its_own_start() {
    let mut first = Stream::new(config());
    first.keep_up(50);
    let tap = first.tap.clone();
    drop(first);

    let mut second = Stream::on(tap, config());
    second.keep_up(10);
    assert_eq!(
        second.tiles[0].start_frame, 0,
        "a new stream starts at frame zero"
    );
    second.feed(100_000);
    second.keep_up(20);

    assert_eq!(second.losses.len(), 1);
    second.assert_frames_match();
}

/// Under sustained overload the analyser falls behind again and again, making
/// a little progress between stalls. Audio read between losses must keep its
/// place, and no frame may be stitched across any of them.
#[test]
fn keeps_audio_between_losses_in_its_place() {
    let mut stream = Stream::new(config());
    stream.keep_up(8);
    for _ in 0..4 {
        stream.feed(60_000);
        stream.poll();
        stream.feed(2_048);
        stream.poll();
    }
    stream.keep_up(30);

    assert!(stream.losses.len() >= 4, "losses {:?}", stream.losses);
    stream.assert_frames_match();
}

/// When audio from before a loss is still staged as the analyser reaches the
/// loss, the frames on either side must land in separate tiles.
#[test]
fn starts_a_new_tile_at_a_gap_even_mid_pass() {
    let mut stream = Stream::new(config());
    stream.keep_up(8);
    // Leave some audio half-analysed, then overrun behind it.
    stream.feed(1_024);
    stream.poll();
    stream.feed(100_000);
    stream.drain();

    assert_eq!(stream.losses.len(), 1, "the scenario should produce a gap");
    stream.assert_frames_match();
}

/// Frame numbering follows position, so repeated stalls cannot accumulate an
/// offset; at four-times overlap, where counting drifts fastest, every frame
/// still matches the audio that actually arrived.
#[test]
fn repeated_stalls_do_not_accumulate_drift() {
    let mut stream = Stream::new(SpectrumConfig {
        fft_size: 512,
        hop_size: 128,
        max_frames_per_tile: 8,
        ..config()
    });
    for _ in 0..6 {
        stream.feed(60_000);
        for _ in 0..8 {
            stream.feed(2_048);
            stream.drain();
        }
        stream.assert_frames_match();
    }
    assert_eq!(stream.losses.len(), 6);
}
