//! What a module says so the development instance holding it can rest:
//! not be processed while nothing it plays can be heard.
//!
//! An instance rests only when both halves of the rule hold:
//!
//! 1. every output it exposes is certain to stay silent
//!    ([`Module::silent_while`](crate::Module::silent_while)); and
//! 2. every inner module it would skip can be skipped without changing what
//!    is heard later ([`Module::skip`](crate::Module::skip)): it is
//!    [`Skip::Still`], [`Skip::Exact`] or [`Skip::Settles`].
//!
//! A module that rings down (a resonator's body, a delay's repeats or a
//! reverb's tail, never quite silent by themselves) also says so
//! ([`Module::rings_down`](crate::Module::rings_down)) and describes the
//! tail it holds ([`Tail`]), so that its holder can retire a tail nobody can
//! hear: clear it, and then rest by the rule.
//!
//! A module that declares nothing keeps its holder awake, so a type is safe
//! until it declares. Both answers are asked on the audio thread after a
//! block the module processed: they must not allocate, lock or free.
//!
//! A mask holds one bit per input port, bit `i` for port `i`; ports past
//! 63 cannot be named, and a module naming none of them says so by
//! declaring nothing.

/// Input ports by bit, bit `i` for input port `i`.
pub type Ports = u64;

/// What a module says about being skipped while its holder rests: the
/// rule's second half.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// Skipping it could change what is heard later. The default.
    Never,
    /// While each input in the mask holds the value it has now, processing
    /// it leaves its state as it is: what it plays then depends only on
    /// what its inputs carry. An envelope at rest with its gate low
    /// (`Still(gate)`); a vca, which keeps no state (`Still(0)`).
    Still(Ports),
    /// While each input in the mask holds the value it has now,
    /// [`Module::advance`](crate::Module::advance) moves it on by any
    /// number of frames exactly as processing them would, whatever its
    /// other inputs carry. An oscillator at a steady pitch.
    Exact(Ports),
    /// Processed for this many frames on its running inputs after it was
    /// skipped, from whatever state it was left in, it plays as if it had
    /// never been skipped, to well under -80 dBFS. A filter fed by a
    /// running oscillator. Its inputs' bounds over the rest (see
    /// [`InputBounds`]) may set the frames.
    Settles(u32),
}

/// The range an input port of a module can carry while its holder rests,
/// for a module whose answer to [`Module::skip`](crate::Module::skip)
/// depends on it (how long a filter takes to settle depends on how low its
/// cutoff can go).
pub trait InputBounds {
    /// The lowest and highest values input port `port` can carry, or `None`
    /// when they are not known. An unconnected port carries 0.
    fn bounds(&self, port: usize) -> Option<(f32, f32)>;
}

/// [`InputBounds`] that knows nothing: every port's range is unknown.
pub struct Unbounded;

impl InputBounds for Unbounded {
    fn bounds(&self, _port: usize) -> Option<(f32, f32)> {
        None
    }
}

/// What a module that rings down says about the tail it holds (see
/// [`Module::tail`](crate::Module::tail)): a ringing body or an echo never
/// reaches silence by itself, or only long after anyone can hear it. Once
/// nothing has fed it and it has stayed far enough under its own peak for
/// long enough, its holder may retire the tail: clear the module
/// ([`Module::retire`](crate::Module::retire)) so the holder can rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tail {
    /// Its loudest through the last block, as a fraction of its own peak
    /// since it last woke: what it plays and what it holds (a ringing
    /// body's state, a delay line's whole length), each against its own
    /// peak, whichever is nearer. Infinite while it has not sounded since
    /// it last woke, so it never retires.
    pub level: f32,
    /// The peak of what it played since it last woke, at its outputs: the
    /// holder's outputs must be as far under it as `level` is under 1.
    pub peak: f32,
    /// Whether anything fed it in the last block: a strike, or sound at an
    /// input it rings from.
    pub fed: bool,
    /// How many frames it must stay quiet before it retires: the longer of
    /// 50 ms and the longest a sound takes to pass through it.
    pub hold: u64,
    /// How it answers once cleared, when clearing it now would leave it at
    /// rest and change nothing heard but the tail itself. `None` when a
    /// clear would change what it plays later (a noise it draws while it
    /// rings), or when something in it still moves (a glide).
    pub cleared: Option<Cleared>,
}

/// How a module answers [`Module::skip`](crate::Module::skip) and
/// [`Module::silent_while`](crate::Module::silent_while) (for every
/// output) once its tail is retired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cleared {
    pub skip: Skip,
    pub silent_while: Option<Ports>,
}
