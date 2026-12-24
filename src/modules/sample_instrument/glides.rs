//! Zone levels in motion: a zone that sounds glides to a level written, one
//! that is silent takes it at once.

use super::SampleInstrument;

impl SampleInstrument {
    /// Whether a voice plays zone `zone`. A stolen note's crossfade tail
    /// keeps the level it had, so only active voices count.
    pub(super) fn sounds(&self, zone: usize) -> bool {
        self.voices
            .iter()
            .any(|voice| voice.active && voice.zone == zone)
    }

    /// Moves zone `zone`'s level to `level`: a glide while the zone
    /// sounds, at once while it is silent, as nothing heard would step.
    pub(super) fn set_level(&mut self, zone: usize, level: f32) {
        self.level_ramps[zone].set_target(level);
        if !self.sounds(zone) {
            self.settle_level(zone);
            return;
        }
        if self.gliding.contains(&zone) {
            return;
        }
        if self.gliding.len() == self.gliding.capacity() {
            self.drop_silent_glides();
        }
        // Once silent zones are dropped, each entry has a voice of its own,
        // so the list has room: a sounding zone never steps for want of it.
        if self.gliding.len() < self.gliding.capacity() {
            self.gliding.push(zone);
        } else {
            self.settle_level(zone);
        }
    }

    /// Lands every listed zone that no longer sounds on its target, and
    /// drops it: notes stolen between renders can leave such entries.
    fn drop_silent_glides(&mut self) {
        let mut i = 0;
        while i < self.gliding.len() {
            let zone = self.gliding[i];
            if self.sounds(zone) {
                i += 1;
            } else {
                self.settle_level(zone);
                self.gliding.swap_remove(i);
            }
        }
    }

    /// Ends zone `zone`'s glide at its target.
    pub(super) fn settle_level(&mut self, zone: usize) {
        let ramp = &mut self.level_ramps[zone];
        ramp.settle();
        self.levels[zone] = ramp.value();
    }

    /// The gliding zones' levels for the next frame. A zone that fell
    /// silent mid-glide lands on its target, so its next note starts there.
    #[inline]
    pub(super) fn next_levels(&mut self) {
        let mut i = 0;
        while i < self.gliding.len() {
            let zone = self.gliding[i];
            if self.sounds(zone) {
                self.levels[zone] = self.level_ramps[zone].next_value();
            } else {
                self.settle_level(zone);
            }
            if self.level_ramps[zone].is_gliding() {
                i += 1;
            } else {
                self.gliding.swap_remove(i);
            }
        }
    }
}
