//! How notes start and end on a sample instrument's voice pool, and how
//! the damper pedal holds them.
//!
//! The `pedal` input is a piano's damper pedal: while it is above 0 a key
//! that comes up leaves its note held (it keeps sounding, on its sustain
//! loop if it has one), and when the pedal comes up every note whose key
//! is up releases over the release in force. A note whose key is still
//! down when the pedal comes up keeps sounding until its key comes up. A
//! key struck again while the pedal holds its note retriggers that note's
//! voice, as any re-strike does, and leaves the other held notes ringing.
//! A pedal pressed after a note's key came up does not catch it again.
//! The `note_off` control is a key coming up, so the pedal holds it too
//! (see [`SampleInstrument::note_off_control`]);
//! `note_on` is a key struck, whatever the pedal does. With `pedal`
//! unpatched, nothing is ever held by it.

use super::voice::{note_from_freq, resolve_zone, Voice};
use super::{SampleInstrument, PEDAL_IN};

/// How far a stand-in note is scaled at most, either way: 24 dB, past the
/// ten times between a recorded piano's softest and loudest takes of a key.
const STAND_IN_RANGE: f32 = 16.0;

impl SampleInstrument {
    /// Starts a note, returning the voice it took.
    pub(super) fn note_on(&mut self, freq: f32, velocity: f32) -> Option<usize> {
        if !freq.is_finite() || freq <= 0.0 {
            return None;
        }
        let note = note_from_freq(freq);
        let zone_index = resolve_zone(&self.zones, note, velocity, false)?;
        let velocity = velocity * self.stand_in(note, velocity, zone_index);
        let ratio = f64::from(freq) / f64::from(self.zones[zone_index].root_freq);

        // A zone silent since a write plays its next note at the level
        // written, not partway along a glide.
        if !self.sounds(zone_index) {
            self.settle_level(zone_index);
        }
        let slot = self.claim_voice(note, zone_index);
        // Taking over a sounding voice would cut its waveform mid-cycle;
        // hand the old note to the crossfade slot so it rings out instead.
        if self.voices[slot].active {
            let voice = &self.voices[slot];
            let amp = voice.velocity * self.levels[voice.zone] * voice.release_gain();
            self.voices[slot].begin_steal_fade(amp, self.declick_step);
        }
        self.voices[slot].start(
            note,
            zone_index,
            &self.zones[zone_index],
            ratio,
            velocity,
            self.next_started,
        );
        self.next_started = self.next_started.wrapping_add(1);
        Some(slot)
    }

    /// With a group named, how much louder the full instrument plays a note
    /// than `zone`, which plays it here: the zone the full instrument would
    /// play's loudness times level over `zone`'s, when both state their
    /// loudness, else 1. Held within [`STAND_IN_RANGE`] of 1, so a
    /// mistyped loudness cannot make a blast.
    fn stand_in(&self, note: u8, velocity: f32, zone: usize) -> f32 {
        if !self.grouped {
            return 1.0;
        }
        let Some(full) = resolve_zone(&self.zones, note, velocity, true) else {
            return 1.0;
        };
        let (full_loudness, loudness) = (self.zones[full].loudness, self.zones[zone].loudness);
        if full == zone || full_loudness <= 0.0 || loudness <= 0.0 {
            return 1.0;
        }
        let (level, full_level) = (self.levels[zone], self.levels[full]);
        // Silent as the full instrument plays it, silent here too.
        if full_level <= 0.0 {
            return 0.0;
        }
        let ratio = full_loudness * full_level / (loudness * level);
        match ratio.is_finite() {
            true => ratio.clamp(1.0 / STAND_IN_RANGE, STAND_IN_RANGE),
            false => 1.0,
        }
    }

    /// Picks the voice for a note-on. Keyed by note and zone: a note
    /// already sounding on the same zone retriggers its own voice, so
    /// distinct notes sharing a sparse zone never choke each other, and a
    /// note struck at another dynamic leaves the first ringing on its own
    /// recording. Otherwise an idle voice, then steal-oldest, preferring
    /// voices already releasing, then notes the pedal holds, over notes
    /// whose keys are down.
    fn claim_voice(&self, note: u8, zone: usize) -> usize {
        let mut idle = None;
        let mut oldest_releasing: Option<(usize, u64)> = None;
        let mut oldest_pedaled: Option<(usize, u64)> = None;
        let mut oldest: Option<(usize, u64)> = None;
        let older = |voice: &Voice, than: Option<(usize, u64)>| {
            than.map(|(_, s)| voice.started < s).unwrap_or(true)
        };
        for (index, voice) in self.voices.iter().enumerate() {
            if !voice.active {
                idle.get_or_insert(index);
                continue;
            }
            if voice.note == note && voice.zone == zone {
                return index;
            }
            if !voice.held && older(voice, oldest_releasing) {
                oldest_releasing = Some((index, voice.started));
            }
            if voice.held && voice.pedaled && older(voice, oldest_pedaled) {
                oldest_pedaled = Some((index, voice.started));
            }
            if older(voice, oldest) {
                oldest = Some((index, voice.started));
            }
        }
        idle.or(oldest_releasing.map(|(index, _)| index))
            .or(oldest_pedaled.map(|(index, _)| index))
            .or(oldest.map(|(index, _)| index))
            .unwrap_or(0)
    }

    /// A key comes up: the voices keyed by `note` whose keys are down,
    /// one per zone, as a key struck at two dynamics sounds on two,
    /// release, or with `hold` stay held for the pedal. With
    /// `fallback_newest` (the gate-input path, where a falling edge always
    /// means "the note that just ended") an unmatched note lets go of the
    /// most recently started voice whose key is down instead; the explicit
    /// `note_off` control stays strictly keyed, so releasing a note the
    /// pool already stole is a no-op rather than cutting an unrelated held
    /// note.
    pub(super) fn note_off(
        &mut self,
        note: u8,
        (step, curved): (f32, bool),
        fallback_newest: bool,
        hold: bool,
    ) {
        let mut matched = false;
        for voice in self.voices.iter_mut() {
            if voice.key_down() && voice.note == note {
                voice.key_up(hold, step, curved);
                matched = true;
            }
        }
        if !matched && fallback_newest {
            let mut newest: Option<(usize, u64)> = None;
            for (index, voice) in self.voices.iter().enumerate() {
                if voice.key_down() && newest.map(|(_, s)| voice.started > s).unwrap_or(true) {
                    newest = Some((index, voice.started));
                }
            }
            if let Some((index, _)) = newest {
                self.voices[index].key_up(hold, step, curved);
                matched = true;
            }
        }
        self.pedal_holds |= matched && hold;
    }

    /// The `note_off` control: a key coming up, held if the pedal was
    /// down on the last sample the instrument rendered. A control lands
    /// before its block's inputs are read, so a pedal pressed on the very
    /// sample a note off lands on comes too late to catch it, as a damper
    /// already falling is not caught. Unpatched, the pedal holds nothing.
    /// A released note's fade is set as the block starts (see `process`).
    pub(super) fn note_off_control(&mut self, note: u8) {
        let hold = self.pedal_down;
        self.note_off(note, (0.0, false), false, hold);
        if !hold {
            self.releasing = true;
        }
    }

    /// Reads the pedal for frame `i`, returning whether it is down: as it
    /// comes up, every note it held releases over `release`.
    #[inline]
    pub(super) fn follow_pedal(&mut self, i: usize, (step, curved): (f32, bool)) -> bool {
        let down = self
            .inputs
            .patched(PEDAL_IN, i)
            .is_some_and(|down| down > 0.0);
        self.pedal_down = down;
        if self.pedal_holds && !down {
            self.pedal_holds = false;
            for voice in self.voices.iter_mut() {
                if voice.active && voice.held && voice.pedaled {
                    voice.release(step, curved);
                }
            }
        }
        down
    }
}
