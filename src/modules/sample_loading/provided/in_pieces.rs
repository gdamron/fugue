//! A provided file passed from one engine to another as decoded audio, a
//! piece at a time.
//!
//! The engine that decoded a file describes it ([`describe`]) and gives out
//! its channels in pieces ([`read`]). Another engine, in a WebAssembly
//! instance of its own, takes them through an [`Intake`] and then holds the
//! file exactly as if it had decoded the bytes itself: the same frames, held
//! the same way, at the same rate, under the same fingerprint.
//!
//! Nothing on the taking side decodes, and each step does a bounded amount
//! of work: [`Intake::begin`] allocates the channels without writing them,
//! [`Intake::fill`] copies one piece into its place, and [`Intake::finish`]
//! records the file without moving it. A host whose only thread also renders
//! (an AudioWorklet's) can so take a file between renders, in pieces small
//! enough not to delay one.

use std::mem::MaybeUninit;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{
    held, keep, named, parts, pinned, unresolved, withdraw, within_limit, Fingerprint, Held,
};
use crate::modules::sample_loading::store::{Channels, Frames};
use crate::pkg::PackageAudioRef;

/// A held file as the engine holding it describes it to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Description {
    /// The source the file resolves to (`id@=version:path`).
    pub(crate) source: String,
    /// The file's own rate.
    pub(crate) sample_rate: u32,
    /// How many frames each channel holds.
    pub(crate) frames: usize,
    /// How many channels are held: one or two.
    pub(crate) channels: usize,
    pub(crate) format: Format,
    /// What is kept of the file's bytes, as text only another engine reads
    /// (see [`Fingerprint`]).
    pub(crate) fingerprint: String,
}

/// The type a file's frames are held as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Format {
    I16,
    F32,
}

impl std::fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{:016x}", self.len, self.hash)
    }
}

impl std::str::FromStr for Fingerprint {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        (text.split_once(':'))
            .and_then(|(len, hash)| {
                Some(Self {
                    len: len.parse().ok()?,
                    hash: u64::from_str_radix(hash, 16).ok()?,
                })
            })
            .ok_or_else(|| format!("'{text}' is not a provided sample's fingerprint"))
    }
}

/// The file `path` of package `id` at `version` as held here, with its
/// source; refused in the words of a ref that does not resolve when it was
/// not provided to this engine.
fn find(id: &str, version: &str, path: &str) -> Result<(String, Held), String> {
    let (_, source) = named(id, version, path)?;
    match held(&source) {
        Some(held) => Ok((source, held)),
        None => Err(PackageAudioRef::parse(&source).map_or(source, |named| unresolved(&named))),
    }
}

/// Describes the file `path` of package `id` at `version` this engine
/// holds, for another engine to take.
pub(crate) fn describe(id: &str, version: &str, path: &str) -> Result<Description, String> {
    let (source, held) = find(id, version, path)?;
    let (format, stereo) = match &*held.frames {
        Frames::I16(channels) => (Format::I16, channels.right.is_some()),
        Frames::F32(channels) => (Format::F32, channels.right.is_some()),
    };
    Ok(Description {
        source,
        sample_rate: held.sample_rate,
        frames: held.frames.len(),
        channels: 1 + usize::from(stereo),
        format,
        fingerprint: held.fingerprint.to_string(),
    })
}

/// Part of one channel of a held file.
pub(crate) enum Piece<'a> {
    I16(&'a [i16]),
    F32(&'a [f32]),
}

/// Gives `give` up to `frames` frames of `channel` of the file `path` of
/// package `id` at `version`, from frame `offset`: fewer where the file
/// ends first, none past its end.
pub(crate) fn read<R>(
    (id, version, path): (&str, &str, &str),
    channel: usize,
    (offset, frames): (usize, usize),
    give: impl FnOnce(Piece<'_>) -> R,
) -> Result<R, String> {
    fn part<T>(held: &Channels<T>, channel: usize, offset: usize, frames: usize) -> Option<&[T]> {
        let all = match channel {
            0 => &held.left,
            1 => held.right.as_ref()?,
            _ => return None,
        };
        let end = offset.saturating_add(frames).min(all.len());
        Some(&all[offset.min(end)..end])
    }
    let (source, held) = find(id, version, path)?;
    let piece = match &*held.frames {
        Frames::I16(held) => part(held, channel, offset, frames).map(Piece::I16),
        Frames::F32(held) => part(held, channel, offset, frames).map(Piece::F32),
    };
    piece
        .map(give)
        .ok_or_else(|| format!("sample {source} has no channel {channel}"))
}

/// Makes room for about `bytes` of files about to be taken, so the memory
/// grows once here instead of as each arrives: a block of that size is
/// allocated and freed, which the browser engine's allocator keeps for what
/// is allocated next. Only a hint: where the allocator gives the block
/// back, or it cannot be had, taking a file allocates as it would have.
pub(crate) fn reserve(bytes: usize) {
    let mut block = Vec::<u8>::new();
    let _ = block.try_reserve_exact(bytes);
}

/// The channels of a file being taken, each with room for all its frames.
type Taken<T> = (Vec<T>, Option<Vec<T>>);

/// The channels being taken, as the type they are held as.
pub(crate) enum Taking {
    I16(Taken<i16>),
    F32(Taken<f32>),
}

/// A type a file's frames are held as.
pub(crate) trait Kept: Copy + Sized {
    /// The type's name in a description's `format`.
    const NAME: &'static str;

    /// The channels being taken, when they are of this type.
    fn taken(taking: &mut Taking) -> Option<&mut Taken<Self>>;
}

impl Kept for i16 {
    const NAME: &'static str = "i16";

    fn taken(taking: &mut Taking) -> Option<&mut Taken<Self>> {
        match taking {
            Taking::I16(taken) => Some(taken),
            Taking::F32(_) => None,
        }
    }
}

impl Kept for f32 {
    const NAME: &'static str = "f32";

    fn taken(taking: &mut Taking) -> Option<&mut Taken<Self>> {
        match taking {
            Taking::F32(taken) => Some(taken),
            Taking::I16(_) => None,
        }
    }
}

/// A file being taken: what was described, and its channels so far.
struct Unfinished {
    source: String,
    id: String,
    version: semver::Version,
    path: String,
    sample_rate: u32,
    frames: usize,
    fingerprint: Fingerprint,
    taking: Taking,
}

/// One engine's end of a file passed to it: one file at a time, begun,
/// filled a piece at a time and finished.
#[derive(Default)]
pub(crate) struct Intake {
    unfinished: Option<Unfinished>,
}

impl Intake {
    /// Starts taking the file `description` names, dropping a file begun
    /// and not finished. Returns `false`, with nothing to take, when the
    /// file is already held here with the same bytes; other bytes for a
    /// file already held are refused as providing them is. Each channel is
    /// allocated whole and left unwritten.
    pub(crate) fn begin(&mut self, description: &Description) -> Result<bool, String> {
        self.unfinished = None;
        let Some((id, version, path)) = parts(&description.source) else {
            return Err(format!(
                "'{}' does not name a provided sample (id@=version:path)",
                description.source
            ));
        };
        let source = &pinned(&id, &version, &path);
        let fingerprint: Fingerprint = description.fingerprint.parse()?;
        within_limit(source, fingerprint.len)?;
        if let Some(held) = held(source) {
            return (held.fingerprint.unchanged(fingerprint, source)).map(|()| false);
        }
        let Description {
            frames, channels, ..
        } = *description;
        if frames == 0 || !(1..=2).contains(&channels) {
            return Err(format!(
                "sample {source} is described as {frames} frames in {channels} channels; a held \
                 sample has frames, in one channel or two"
            ));
        }
        if description.sample_rate == 0 {
            return Err(format!(
                "sample {source} is described at 0 Hz; a held sample has a sample rate"
            ));
        }
        fn room<T>(source: &str, frames: usize, stereo: bool) -> Result<Taken<T>, String> {
            let channel = || {
                let mut channel = Vec::new();
                match channel.try_reserve_exact(frames) {
                    Ok(()) => Ok(channel),
                    Err(_) => Err(format!(
                        "sample {source} does not fit in memory: {frames} frames a channel"
                    )),
                }
            };
            Ok((channel()?, stereo.then(channel).transpose()?))
        }
        let taking = match description.format {
            Format::I16 => Taking::I16(room(source, frames, channels == 2)?),
            Format::F32 => Taking::F32(room(source, frames, channels == 2)?),
        };
        self.unfinished = Some(Unfinished {
            source: source.clone(),
            id,
            version,
            path,
            sample_rate: description.sample_rate,
            frames,
            fingerprint,
            taking,
        });
        Ok(true)
    }

    /// Appends `len` frames to `channel` of the file being taken, which
    /// `copy` writes straight into their place, returning them: nothing is
    /// buffered between. Refused, with nothing appended, when no file is
    /// being taken, it is held as another type than `T`, it has no such
    /// channel, or the frames would pass its described length.
    pub(crate) fn fill<T: Kept>(
        &mut self,
        channel: usize,
        len: usize,
        copy: impl for<'a> FnOnce(&'a mut [MaybeUninit<T>]) -> &'a mut [T],
    ) -> Result<(), String> {
        let Some(unfinished) = &mut self.unfinished else {
            return Err("no sample is being taken: begin one first".to_string());
        };
        let source = &unfinished.source;
        let Some((left, right)) = T::taken(&mut unfinished.taking) else {
            return Err(format!("sample {source} is not held as {}", T::NAME));
        };
        let into = match channel {
            0 => Some(left),
            1 => right.as_mut(),
            _ => None,
        }
        .ok_or_else(|| format!("sample {source} has no channel {channel}"))?;
        let room = unfinished.frames - into.len();
        if len > room {
            return Err(format!(
                "sample {source} has {room} frames of channel {channel} left to take, not {len}"
            ));
        }
        let spare = &mut into.spare_capacity_mut()[..len];
        let place = spare.as_ptr().cast::<T>();
        let written = copy(spare);
        if written.as_ptr() != place || written.len() != len {
            return Err(format!("sample {source} was not given its {len} frames"));
        }
        // SAFETY: `begin` reserved every frame described and `len` more
        // fit (checked above), and `copy` returned the `len` elements past
        // the channel's end as initialized values (same place, same length).
        unsafe { into.set_len(into.len() + len) };
        Ok(())
    }

    /// Records the file being taken as provided, once every channel is
    /// full, and readies it to load at `sample_rate`, as providing its
    /// bytes would have: nothing is decoded and no frame moves. Returns the
    /// source it resolves to. Refused, with nothing recorded and the file
    /// still being taken, while a channel is short.
    pub(crate) fn finish(&mut self, sample_rate: u32) -> Result<String, String> {
        let Some(unfinished) = self.unfinished.take() else {
            return Err("no sample is being taken: begin one first".to_string());
        };
        fn full<T>((left, right): &Taken<T>, frames: usize) -> bool {
            left.len() == frames && right.as_ref().is_none_or(|right| right.len() == frames)
        }
        let frames = unfinished.frames;
        let all_here = match &unfinished.taking {
            Taking::I16(taken) => full(taken, frames),
            Taking::F32(taken) => full(taken, frames),
        };
        if !all_here {
            let refusal = format!(
                "sample {} is not all here: each channel takes {frames} frames",
                unfinished.source
            );
            self.unfinished = Some(unfinished);
            return Err(refusal);
        }
        let Unfinished {
            source,
            id,
            version,
            path,
            sample_rate: file_rate,
            fingerprint,
            taking,
            ..
        } = unfinished;
        // Each channel is as long as its allocation, so boxing it moves
        // nothing.
        let frames = match taking {
            Taking::I16((left, right)) => Frames::I16(Channels::new(left, right)),
            Taking::F32((left, right)) => Frames::F32(Channels::new(left, right)),
        };
        let held = Held {
            frames: Arc::new(frames),
            sample_rate: file_rate,
            fingerprint,
        };
        let new = keep(&id, version, &path, &source, held)?;
        match crate::modules::sample_loading::load_cached_sample(&source, sample_rate) {
            Ok(_) => Ok(source),
            Err(err) => {
                if new {
                    withdraw(&source);
                }
                Err(format!("sample {source} did not load: {err}"))
            }
        }
    }
}

#[cfg(test)]
#[path = "in_pieces_tests.rs"]
mod tests;
