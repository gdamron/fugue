//! The notes a running invention plays, for views: a piano roll following
//! a sequencer, say.
//!
//! The audio thread taps every top-level module that plays notes (see
//! `graph::notes`) and sends each gate crossing through a ring. A control
//! thread drains it with [`RunningInvention::take_notes`], which pairs each
//! voice's starts and ends into [`NoteChange`]s: one as a note starts,
//! still held, and one as it ends. A voice plays one note at a time, so a
//! start on a voice still holding one ends that one first, and the notes of
//! a chord are listed on a voice each.
//!
//! Times are samples on the audio clock and, when the module has a clock
//! (its timeline context, see `crate::invention::timelines`), beats on that
//! clock counted across its resets: what its `elapsed` control reports, so
//! a view's playhead and its notes agree.
//!
//! [`RunningInvention::take_notes`]: crate::RunningInvention::take_notes

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

mod history;
mod played;

pub use history::{NoteHistory, NOTES_PER_MODULE};
pub(crate) use played::write_words;
pub use played::{PlayedNotes, NOTE_WORDS_LEN};

use super::graph::notes::chords::ChordTap;
use super::graph::notes::{NoteEdge, NoteOut, NoteTap, NoteTaps, TapVoice, NOTE_EDGE_CAPACITY};
use super::publish::TopologyMirror;
use super::timelines::Context;
use crate::audio_thread::ControlLock;
use crate::control_request::{EventCounter, EventCursor};
use crate::modules::divisi::MAX_VOICES;
use crate::rpc::ListedNote;
use crate::spsc::{Consumer, Ring};

/// A note starting, or ending, on one voice of a module.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteChange {
    /// The module playing it.
    pub module_id: String,
    /// Numbers the module's notes from 0, in the order they start, for as
    /// long as the invention runs: the start and the end of one note carry
    /// the same number.
    pub note: u64,
    /// The voice: 0 for a module's lone `gate`, `N` for its `gate.N`.
    pub voice: u32,
    /// MIDI pitch (60 is middle C), fractional when the frequency falls
    /// between notes.
    pub pitch: f32,
    /// How hard it was struck, 0 to 1: the module's `velocity` output as it
    /// started, or 1 without one.
    pub velocity: f32,
    /// The clock its beats count on; `None` without one. A note is on one
    /// clock from start to end: one held as its module moves to another
    /// clock ends, and starts again on the new one.
    pub clock: Option<String>,
    pub start: NoteTime,
    /// `None` while it is held.
    pub end: Option<NoteTime>,
}

impl NoteChange {
    /// The note as the note tools list it, its frames counted at
    /// `sample_rate` Hz from the start of the piece: the one shape a played
    /// note and a previewed one share.
    pub fn listed(&self, sample_rate: u32) -> ListedNote {
        let rate = f64::from(sample_rate);
        let seconds = |at: &NoteTime| round(at.frame as f64 / rate);
        let end = self.end.as_ref();
        ListedNote {
            module_id: self.module_id.clone(),
            voice: self.voice.to_string(),
            pitch: self.midi(),
            velocity: (f64::from(self.velocity.clamp(0.0, 1.0)) * 1e4).round() / 1e4,
            clock: self.clock.clone(),
            start_beats: self.start.beats.map(round),
            end_beats: end.and_then(|end| end.beats).map(round),
            start_seconds: seconds(&self.start),
            end_seconds: end.map(seconds),
        }
    }

    /// The MIDI note, rounded, as the note tools report it.
    pub(crate) fn midi(&self) -> u8 {
        self.pitch.round().clamp(0.0, 127.0) as u8
    }
}

/// Rounds a time to the millionth (of a second or a beat), which keeps
/// answers small and is far finer than a frame.
fn round(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// When a note starts or ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteTime {
    /// The sample, counted from zero as the invention started playing.
    pub frame: u64,
    /// The beat on the module's clock, counted across the clock's resets;
    /// `None` when the module has no clock.
    pub beats: Option<f64>,
}

/// Where a module's notes are now, for a view's playhead.
#[derive(Clone, Debug, PartialEq)]
pub struct Playhead {
    /// The clock its notes count beats on.
    pub clock: String,
    /// That clock's beats counted across its resets, as of the latest
    /// block: the measure [`NoteTime::beats`] uses.
    pub beats: f64,
}

/// What [`RunningInvention::take_notes`] drained.
///
/// [`RunningInvention::take_notes`]: crate::RunningInvention::take_notes
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NoteChanges {
    /// In the order they happened.
    pub notes: Vec<NoteChange>,
    /// Starts and ends the audio thread dropped since the last drain, its
    /// ring full: nonzero means some changes are missing. The notes held
    /// as they were dropped are forgotten, since their ends may be among
    /// them: no end will be reported for them.
    pub missed: u32,
}

/// The control side of the note feed: the ring the audio thread fills,
/// and the notes it is pairing.
pub(crate) struct NoteFeed {
    ring: Arc<Ring<NoteEdge>>,
    missed: Arc<EventCounter>,
    keys: Arc<NoteKeys>,
    pairing: ControlLock<Pairing>,
}

#[derive(Default)]
struct Pairing {
    missed: EventCursor,
    /// The note each voice holds, by module key and voice.
    held: HashMap<(u32, u16), NoteChange>,
    /// The next note number, by module key.
    next: Vec<u64>,
}

impl NoteFeed {
    /// A feed, and the end the audio thread sends to. Control thread.
    pub(crate) fn new() -> (Arc<Self>, NoteOut) {
        Self::with_keys(Arc::default())
    }

    /// As [`Self::new`], naming modules and clocks with `keys`, which may
    /// have named them for an earlier feed: a key keeps its id for as long
    /// as `keys` lives. Control thread.
    pub(crate) fn with_keys(keys: Arc<NoteKeys>) -> (Arc<Self>, NoteOut) {
        let ring = Ring::with_capacity(NOTE_EDGE_CAPACITY);
        let missed = Arc::new(EventCounter::new());
        let out = NoteOut::new(Arc::clone(&ring), Arc::clone(&missed));
        let feed = Self {
            ring,
            missed,
            keys,
            pairing: ControlLock::new(Pairing::default()),
        };
        (Arc::new(feed), out)
    }

    pub(crate) fn keys(&self) -> &Arc<NoteKeys> {
        &self.keys
    }

    /// Drains the ring and pairs what it held. Control thread.
    pub(crate) fn take(&self) -> NoteChanges {
        self.take_with(|| self.ring.pop())
    }

    /// As [`Self::take`], popping through `edges`, the reader
    /// [`Self::claim`] gave.
    pub(crate) fn take_from(&self, edges: &mut Consumer<NoteEdge>) -> NoteChanges {
        self.take_with(|| edges.pop())
    }

    fn take_with(&self, mut pop: impl FnMut() -> Option<NoteEdge>) -> NoteChanges {
        let mut pairing = self.pairing.lock().unwrap_or_else(|e| e.into_inner());
        let missed = pairing.missed.take(&self.missed);
        let mut notes = Vec::new();
        while let Some(edge) = pop() {
            pairing.pair(&edge, |key| self.keys.id(key), &mut notes);
        }
        NoteChanges { notes, missed }
    }

    /// The feed's one reader from here on, whose pops take no lock: for a
    /// drain that may run on an audio thread, unpaired (see
    /// [`PlayedNotes`]), or paired through [`Self::take_from`].
    /// [`Self::take`] panics while it lives. Control thread.
    pub(crate) fn claim(&self) -> Consumer<NoteEdge> {
        Consumer::claim(Arc::clone(&self.ring))
    }

    /// The edges a full ring dropped since `cursor` last looked.
    pub(crate) fn missed_since(&self, cursor: &mut EventCursor) -> u32 {
        cursor.take(&self.missed)
    }
}

impl Pairing {
    /// Pairs `edge` with what its voice holds, naming modules and clocks by
    /// `name`, and pushes the notes it starts or ends to `notes`.
    fn pair(
        &mut self,
        edge: &NoteEdge,
        name: impl Fn(u32) -> Option<String>,
        notes: &mut Vec<NoteChange>,
    ) {
        // Edges were dropped just before this one: a note held across them
        // may have ended unseen, and would otherwise hold until its voice
        // plays again, ended on whatever clock that is.
        if edge.after_loss {
            self.held.clear();
        }
        let at = NoteTime {
            frame: edge.frame,
            beats: edge.beats.is_finite().then_some(edge.beats),
        };
        // A voice plays one note at a time: whatever it held ends here.
        if let Some(mut ended) = self.held.remove(&(edge.key, edge.voice)) {
            ended.end = Some(at);
            notes.push(ended);
        }
        let pitch = 69.0 + 12.0 * (edge.frequency / 440.0).log2();
        if !edge.on || !pitch.is_finite() {
            return;
        }
        let Some(module_id) = name(edge.key) else {
            return;
        };
        let key = edge.key as usize;
        if self.next.len() <= key {
            self.next.resize(key + 1, 0);
        }
        let note = NoteChange {
            module_id,
            note: self.next[key],
            voice: u32::from(edge.voice),
            pitch,
            clock: edge.clock.and_then(&name),
            velocity: if edge.velocity.is_nan() {
                1.0
            } else {
                edge.velocity.clamp(0.0, 1.0)
            },
            start: at,
            end: None,
        };
        self.next[key] += 1;
        notes.push(note.clone());
        self.held.insert((edge.key, edge.voice), note);
    }
}

/// Gives each module id the feed has tapped, and each clock one counts on,
/// a number the audio thread sends in its place, for as long as the
/// invention runs.
#[derive(Default)]
pub(crate) struct NoteKeys {
    keys: ControlLock<Keys>,
    /// How many ids have a key, stored as `taps` gives the last of them
    /// one: read without the lock by a drain that may run on an audio
    /// thread.
    count: AtomicUsize,
}

#[derive(Default)]
struct Keys {
    ids: Vec<String>,
    by_id: HashMap<String, u32>,
}

impl NoteKeys {
    fn id(&self, key: u32) -> Option<String> {
        let keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
        keys.ids.get(key as usize).cloned()
    }

    /// Every id given a key so far, by key. Control thread: allocates.
    pub(crate) fn names(&self) -> Vec<String> {
        self.keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ids
            .clone()
    }

    /// How many ids have a key: keys only grow, so a reader holding fewer
    /// names than this asks for them again. Lock-free, for a drain that
    /// may run on an audio thread. Release and acquire pair the count with
    /// the ids `taps` wrote before it; readers of the ids take the lock
    /// anyway, so the pairing matters only to a drain on another thread.
    pub(crate) fn count(&self) -> usize {
        self.count.load(Ordering::Acquire)
    }

    /// Taps for every module of `mirror` that plays notes, by module index.
    /// Control thread: allocates.
    pub(crate) fn taps(&self, mirror: &TopologyMirror) -> NoteTaps {
        let mut keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
        let mut taps = Vec::new();
        for (module_idx, (id, module)) in mirror.modules.iter().enumerate() {
            let outputs = &module.ports.outputs;
            let (voices, chord) = voices(|name| outputs.iter().position(|port| port == name));
            if voices.is_empty() && chord.is_none() {
                continue;
            }
            let clock_idx = match mirror.timelines.get(module_idx) {
                Some(Context::Connected { clock, .. } | Context::Fallback { clock }) => {
                    Some(*clock)
                }
                _ => None,
            };
            let clock = clock_idx
                .and_then(|idx| Some((idx, mirror.modules.get_index(idx)?.0)))
                .map(|(idx, clock)| (idx, keys.key(clock)));
            let key = keys.key(id);
            taps.push(NoteTap::new(module_idx, key, clock, voices, chord));
        }
        self.count.store(keys.ids.len(), Ordering::Release);
        NoteTaps(taps)
    }
}

impl Keys {
    fn key(&mut self, id: &str) -> u32 {
        if let Some(&key) = self.by_id.get(id) {
            return key;
        }
        let key = self.ids.len() as u32;
        self.ids.push(id.to_string());
        self.by_id.insert(id.to_string(), key);
        key
    }
}

/// The voices a module with output ports found by `port` plays: a lone
/// `gate` with `frequency` (and `velocity`, if any) beside it, and each
/// numbered `gate.N` with its `frequency.N`. A lone `gate` with a `note_off`
/// beside it may hold several notes, and is returned apart.
fn voices(port: impl Fn(&str) -> Option<usize>) -> (Vec<TapVoice>, Option<ChordTap>) {
    let voice = |id: u16, suffix: &str| {
        Some(TapVoice {
            id,
            gate: port(&format!("gate{suffix}"))?,
            frequency: port(&format!("frequency{suffix}"))?,
            velocity: port(&format!("velocity{suffix}")),
            held: false,
        })
    };
    let numbered = (0..MAX_VOICES as u16).filter_map(|n| voice(n, &format!(".{n}")));
    let lone = voice(0, "");
    match (lone, port("note_off")) {
        (Some(gate), Some(note_off)) => (numbered.collect(), Some(ChordTap::new(gate, note_off))),
        _ => (lone.into_iter().chain(numbered).collect(), None),
    }
}

#[cfg(test)]
mod tests;
