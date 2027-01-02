//! Declared controls: each module type's typed table of what it accepts.
//!
//! A module declares its controls once, as a [`ControlTable`]. A control
//! thread resolves every key against it into a [`ControlIndex`] and coerces
//! every value into an [`RtValue`], so strings never reach the audio
//! thread, and a module only ever applies values of the kind it declared.
//!
//! Key validity is fixed when the table is built: a control with
//! `count > 1` declares `key.0` to `key.{count - 1}`, all valid for the life
//! of the module, whatever another control later makes audible.

use std::any::Any;
use std::borrow::Cow;
use std::sync::Arc;

use super::request::{ControlIndex, RtValue};
use crate::module_config::ConfigKind;
use crate::payload::Payload;
use crate::{ControlScale, ControlValue, NumberFormat};

mod bounds;
mod hints;
mod labels;
mod lookup;
mod part;
mod validate;
mod values;

pub(crate) use lookup::{choice, index_of, options};
pub(crate) use part::WholePart;
pub(super) use values::held_number;

use validate::{invalid, position};

/// What a declared control holds, and so which [`RtValue`] carries it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DeclKind {
    /// Any finite `f32` ([`RtValue::F32`]); `min` and `max` are the range
    /// editors offer, and the module clamps as it applies.
    Number { min: f32, max: f32 },
    /// A whole number from `min` to `max` ([`RtValue::I32`]), read by the
    /// typed config reader's rules: `3.0` is 3, `3.5` is refused.
    Integer { min: i32, max: i32 },
    /// A boolean ([`RtValue::Bool`]).
    Bool,
    /// One of `options`, by name, carried as its position ([`RtValue::U32`]).
    Choice(&'static [&'static str]),
    /// A heavy value carried as a payload ([`ControlDecl::payload`]): no
    /// scalar write reaches it, and its surface reads it back from what was
    /// last written, not from its cells.
    Payload,
}

/// How a payload control's writes become payloads.
#[derive(Clone, Copy)]
pub(crate) struct PayloadCodec {
    /// Builds, on a control thread, the payload its module keeps from a
    /// client's value, and the value reads report for it, or refuses it
    /// with the reason, so nothing reaches the module.
    pub(crate) prepare: fn(&ControlContext<'_>, &ControlValue) -> Prepared,
}

/// A payload write built: the payload, and the value reads report for it.
pub(crate) type Prepared = Result<(Payload, ControlValue), String>;

/// What a write is built with beside its value: which index of an indexed
/// control it writes, and what its module attached to its surface at build
/// (an asset control's sample rate and build lock, a zone's loop points),
/// for a codec whose payload depends on the instance.
#[derive(Clone, Copy)]
pub(crate) struct ControlContext<'a> {
    /// The index written within its control: `3` for `asset.3`, `0` for a
    /// plain control.
    pub(crate) position: u16,
    /// Each part its module attached, in order (see
    /// `DeclaredSurface::with_context`).
    pub(crate) parts: &'a [Arc<dyn Any + Send + Sync>],
}

impl ControlContext<'_> {
    /// No module context: a codec that needs none.
    #[cfg(test)]
    pub(crate) const NONE: ControlContext<'static> = ControlContext {
        position: 0,
        parts: &[],
    };

    /// The first part its module attached that is a `T`.
    pub(crate) fn module<T: 'static>(&self) -> Result<&T, String> {
        (self.parts.iter().find_map(|part| part.downcast_ref::<T>()))
            .ok_or_else(|| "this control is written only through its module's own surface".into())
    }
}

/// How a control's writes are read when its kind's rules cannot read them
/// alone: on a control thread, with its module's context, as a kit's `play`
/// reads a slot's key or name as the slot it names. A control read so lists
/// as text and reads back as empty text, and no schedule writes it, since a
/// schedule carries the value as its kind holds it. A development aliasing
/// one holds no context: a reader that needs its module's refuses each write
/// with the reason, and one that needs none (a note) reads as ever.
#[derive(Clone, Copy)]
pub(crate) struct ValueReader {
    pub(crate) read: fn(&ControlContext<'_>, &ControlValue) -> Result<RtValue, String>,
}

impl PartialEq for ValueReader {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::fn_addr_eq(self.read, other.read)
    }
}

impl std::fmt::Debug for ValueReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ValueReader(..)")
    }
}

impl PartialEq for PayloadCodec {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::fn_addr_eq(self.prepare, other.prepare)
    }
}

impl std::fmt::Debug for PayloadCodec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PayloadCodec(..)")
    }
}

/// The largest magnitude an integer control may declare: every whole number
/// up to 2^24 reads back exactly through a client's `f32`.
pub(crate) const MAX_EXACT_INTEGER: i32 = 1 << 24;

/// The whole numbers an integer control takes: its own range, or for one
/// that clamps, any a client's `f32` carries unambiguously (below 2^24 in
/// magnitude, where a neighbour or a fraction never rounds onto it), each
/// handed to its module as is to clamp, as a number is.
pub(crate) const fn integer_domain(min: i32, max: i32, clamp: Option<(f32, f32)>) -> (i32, i32) {
    match clamp {
        Some(_) => (-(MAX_EXACT_INTEGER - 1), MAX_EXACT_INTEGER - 1),
        None => (min, max),
    }
}

/// The most indices a table may declare: one per [`ControlIndex`].
pub(crate) const MAX_CONTROLS: usize = 1 << 16;

impl DeclKind {
    /// The config kind a value of this kind is read as, so a reload
    /// compares a declared control's config by value (`440` is `440.0`).
    pub(crate) fn config_kind(self) -> ConfigKind {
        match self {
            Self::Number { .. } => ConfigKind::Float,
            Self::Integer { min, max } => ConfigKind::Integer {
                min: i128::from(min),
                max: i128::from(max),
            },
            Self::Bool => ConfigKind::Bool,
            Self::Choice(_) => ConfigKind::Text,
            Self::Payload => ConfigKind::Json,
        }
    }
}

/// Who writes a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Writer {
    /// Written by requests: control threads and automation.
    Parameter,
    /// Written by requests alone: no schedule writes it yet (a control of
    /// a piece's own).
    Requests,
    /// Written only by the module's own `process()`, or by the one host
    /// thread that runs it (the agent's worker); read-only elsewhere.
    Telemetry,
}

/// One declared control, or `count` indexed ones (`key.0`, `key.1`, ...).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ControlDecl {
    pub(crate) key: Cow<'static, str>,
    /// Whether it declares `key.N` for every `N < count` (any count, one
    /// or none included) rather than plain `key`.
    pub(crate) indexed: bool,
    /// How many indices it takes: 1 for a plain control.
    pub(crate) count: u16,
    pub(crate) kind: DeclKind,
    /// Whether a write fires an event (a trigger, a note) rather than sets
    /// a state: two at one sample are two events, so its requests are
    /// never coalesced, and a module adopting its state never replays one.
    pub(crate) event: bool,
    /// Whether its writes may take the room kept for writes that end
    /// something sounding (a note off), so a flood of other writes never
    /// shuts them out (see [`Request::reserved`](super::Request)).
    pub(crate) reserved: bool,
    /// Whether it plays a note by hand (a key pressed, a drum hit), so a
    /// write made while the piece is paused is dropped: kept, all of them
    /// would sound at once as it resumes. One timed for later waits as any
    /// timed write does.
    pub(crate) only_while_playing: bool,
    /// For a number its module clamps to as it applies (`min`, `max`), so
    /// automation can see the value a write will hold before it applies.
    /// For an integer, its own range: it takes any whole number a client
    /// can write unambiguously ([`integer_domain`]) and its module clamps
    /// it into the range as it applies, as its config does.
    pub(crate) clamp: Option<(f32, f32)>,
    /// For a choice, other spellings it has always accepted, each with the
    /// option it means (`("saw", "sawtooth")`).
    pub(crate) spellings: &'static [(&'static str, &'static str)],
    /// The unit a number is in (`"Hz"`, `"s"`), or `""`.
    pub(crate) unit: &'static str,
    /// How editors map a number's range onto their travel (see
    /// [`hints`]); linear when `None`.
    pub(crate) scale: Option<ControlScale>,
    /// A number's keyboard step in its unit, when not the editor's own.
    pub(crate) step: Option<f32>,
    /// Decimal places a number shows, when not the editor's own.
    pub(crate) precision: Option<u8>,
    /// What a number stands for, when an editor can name it (a note).
    pub(crate) format: Option<NumberFormat>,
    /// The value a module starts from when its config leaves it out.
    pub(crate) default: RtValue,
    pub(crate) writer: Writer,
    pub(crate) description: Cow<'static, str>,
    /// For a payload, how its writes are built; without one it refuses
    /// every write.
    pub(crate) codec: Option<PayloadCodec>,
    /// For a control its module reads each write of (see [`ValueReader`]).
    pub(crate) reader: Option<ValueReader>,
    /// For a payload whose value names what its write loads (a sample
    /// file): validating a write checks the name alone, since whether it
    /// loads is known only by loading it, which the write does and reports.
    pub(crate) loads_on_write: bool,
    /// For an indexed control, the control whose value bounds which of its
    /// indices clients list: `key.N` is listed while `N` is below it. Every
    /// index is still read and written, unless the count is read-only: then
    /// none at or past it exists (see [`bounds`]).
    pub(crate) listed_below: Option<&'static str>,
    /// For a number its module truncates toward zero as it applies (a
    /// note, a count), so a ramp steps through whole values: held so
    /// before its module runs too.
    pub(crate) whole: bool,
    /// What a person reads for it, when tidying its key says it badly
    /// (see [`labels`]). An indexed control's label names each index:
    /// `"Level"` lists `level.2` as "Level 2".
    pub(crate) label: Option<&'static str>,
    /// For a choice, labels of its options (`("lowpass", "Low-pass")`).
    pub(crate) option_labels: &'static [(&'static str, &'static str)],
    /// The editor its module prefers for it (see [`crate::ControlWidget`]).
    pub(crate) widget: Option<crate::ControlWidget>,
    /// For a part of another control, how a write to it becomes a write of
    /// that control (see [`part`]). A part is never listed.
    pub(crate) part: Option<WholePart>,
    /// Whether its module reads it only as it is built (a sample
    /// instrument's `groups`). A development instance's starting value it
    /// refuses cannot then be set aside and taken later, so it refuses the
    /// instance, as a bad value in the module's own config refuses the
    /// piece.
    pub(crate) read_at_build: bool,
    /// Whether it drives what runs beside the sound, a script or an agent,
    /// or a development's key that does: a piece's direction never changes
    /// one.
    pub(crate) host: bool,
}

impl ControlDecl {
    /// A parameter written by requests, with no unit.
    pub(crate) const fn new(
        key: &'static str,
        kind: DeclKind,
        default: RtValue,
        description: &'static str,
    ) -> Self {
        Self {
            key: Cow::Borrowed(key),
            indexed: false,
            count: 1,
            kind,
            event: false,
            reserved: false,
            only_while_playing: false,
            clamp: None,
            spellings: &[],
            unit: "",
            scale: None,
            step: None,
            precision: None,
            format: None,
            default,
            writer: Writer::Parameter,
            description: Cow::Borrowed(description),
            codec: None,
            reader: None,
            loads_on_write: false,
            listed_below: None,
            whole: false,
            label: None,
            option_labels: &[],
            widget: None,
            part: None,
            read_at_build: false,
            host: false,
        }
    }

    /// A payload written by requests: each write is built by `codec`.
    pub(crate) const fn payload(
        key: &'static str,
        codec: PayloadCodec,
        description: &'static str,
    ) -> Self {
        let mut decl = Self::new(key, DeclKind::Payload, RtValue::Bool(false), description);
        decl.codec = Some(codec);
        decl
    }

    /// Declares `key.0` to `key.{count - 1}` instead of `key`.
    pub(crate) const fn indexed(mut self, count: u16) -> Self {
        self.indexed = true;
        self.count = count;
        self
    }

    /// Has its module read each write (see [`ValueReader`]).
    pub(crate) const fn read_by(mut self, reader: ValueReader) -> Self {
        self.reader = Some(reader);
        self
    }

    /// Has a write's value name what the write loads (see the field).
    pub(crate) const fn loads_on_write(mut self) -> Self {
        self.loads_on_write = true;
        self
    }

    /// Makes each write an event rather than a state (see the field).
    pub(crate) const fn event(mut self) -> Self {
        self.event = true;
        self
    }

    /// Lets its writes take the room kept for writes that end something
    /// sounding (see the field).
    pub(crate) const fn reserved(mut self) -> Self {
        self.reserved = true;
        self
    }

    /// Drops its writes made while the piece is paused (see the field).
    pub(crate) const fn only_while_playing(mut self) -> Self {
        self.only_while_playing = true;
        self
    }

    /// Accepts `spellings` of a choice's options too, by name, as written
    /// documents may hold them.
    pub(crate) const fn spellings(
        mut self,
        spellings: &'static [(&'static str, &'static str)],
    ) -> Self {
        self.spellings = spellings;
        self
    }

    /// Declares the range its module clamps a number to as it applies, or
    /// for an integer, its own range (see the field).
    pub(crate) const fn clamped(mut self, min: f32, max: f32) -> Self {
        self.clamp = Some((min, max));
        self
    }

    /// Lists only the indices below control `count`'s value (see the
    /// field).
    pub(crate) const fn listed_below(mut self, count: &'static str) -> Self {
        self.listed_below = Some(count);
        self
    }

    /// Holds a number truncated toward zero (see the field).
    pub(crate) const fn whole(mut self) -> Self {
        self.whole = true;
        self
    }

    /// Has its module read it only as it is built (see the field).
    pub(crate) const fn read_at_build(mut self) -> Self {
        self.read_at_build = true;
        self
    }

    /// Has it drive a script or an agent (see the field).
    pub(crate) const fn host(mut self) -> Self {
        self.host = true;
        self
    }

    /// Makes it telemetry: written only by the module's `process()`.
    pub(crate) const fn telemetry(mut self) -> Self {
        self.writer = Writer::Telemetry;
        self
    }
}

/// A module's declared controls, in [`ControlIndex`] order: each
/// declaration takes `count` consecutive indices.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ControlTable(Cow<'static, [ControlDecl]>);

impl ControlTable {
    /// A module type's fixed table.
    ///
    /// # Panics
    ///
    /// If the table is invalid (see [`invalid`]): a compile error when
    /// evaluated in a `const` or `static`.
    pub(crate) const fn of(decls: &'static [ControlDecl]) -> Self {
        if let Some(why) = invalid(decls) {
            panic!("{}", why);
        }
        Self(Cow::Borrowed(decls))
    }

    /// A table built for one instance (a development's exposed controls),
    /// or why it cannot be one.
    pub(crate) fn built(decls: Vec<ControlDecl>) -> Result<Self, &'static str> {
        match invalid(&decls) {
            Some(why) => Err(why),
            None => Ok(Self(Cow::Owned(decls))),
        }
    }

    /// How many indices the table declares.
    pub(crate) fn len(&self) -> usize {
        self.0.iter().map(|decl| usize::from(decl.count)).sum()
    }

    /// Every index's default, in index order: where a module's cells start
    /// before it applies its own values.
    pub(crate) fn defaults(&self) -> impl Iterator<Item = RtValue> + '_ {
        (self.0.iter()).flat_map(|decl| std::iter::repeat_n(decl.default, usize::from(decl.count)))
    }

    /// The declaration behind `index`, and the position within it.
    pub(crate) fn decl(&self, index: ControlIndex) -> Option<(&ControlDecl, u16)> {
        let mut first = 0usize;
        for decl in self.0.iter() {
            let offset = usize::from(index.0).checked_sub(first)?;
            if offset < usize::from(decl.count) {
                return Some((decl, offset as u16));
            }
            first += usize::from(decl.count);
        }
        None
    }

    /// The control `key` names (`level`, or `level.3` for an indexed one).
    pub(crate) fn resolve(&self, key: &str) -> Option<ControlIndex> {
        let mut first = 0usize;
        for decl in self.0.iter() {
            let position = if !decl.indexed {
                (key == decl.key).then_some(0)
            } else {
                key.strip_prefix(decl.key.as_ref())
                    .and_then(|rest| rest.strip_prefix('.'))
                    .and_then(|n| position(n.as_bytes()))
                    .filter(|n| *n < u32::from(decl.count))
                    .map(|n| n as u16)
            };
            if let Some(position) = position {
                return u16::try_from(first + usize::from(position))
                    .ok()
                    .map(ControlIndex);
            }
            first += usize::from(decl.count);
        }
        None
    }

    /// The key of `index`, as clients write it.
    pub(crate) fn key(&self, index: ControlIndex) -> Option<String> {
        let (decl, position) = self.decl(index)?;
        Some(if !decl.indexed {
            decl.key.to_string()
        } else {
            format!("{}.{}", decl.key, position)
        })
    }
}

#[cfg(test)]
mod surface_tests;
#[cfg(test)]
mod tests;
