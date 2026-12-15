//! Struck string: one felt hammer and the one to three strings of a note it
//! strikes together, their shared bridge and their damper. One voice, made
//! to be wired into instruments: voices come from a development's
//! `voice_count`, the pedal from a `sustain` module, a body from what is
//! wired after it.
//!
//! Two kinds of setting. What the hammer and the stringing are
//! (`velocity`, `hardness`, `weight`, `position`, `stiffness`,
//! `string_count`, `detune`) is read at each strike, and a ringing note
//! keeps what it was struck with. How the strings lose energy (`decay`,
//! `brightness`, `mute`, `release`, `level`) moves while they ring.

// The module that plays them follows.
#[allow(dead_code)]
mod controls;
#[allow(dead_code)]
mod voicing;
