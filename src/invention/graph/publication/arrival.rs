//! How a publication fills each entry of its module map, and what of the
//! module the entry replaces carries on in it.

/// Where the instance of one entry of a publication's module map comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The running graph: the entry holds a vacant placeholder until the
    /// audio thread moves the running instance in.
    Survivor,
    /// Built for the edit.
    Built,
    /// Built to take over the running instance it replaces with the same
    /// controls (see `GraphChange::upsert_carried`).
    Carried,
    /// Built to take over the inner modules its change left as they were of
    /// the running instance it replaces (see `GraphChange::upsert_kept`).
    Kept,
}

/// One entry of a publication's module map: where its instance comes from,
/// and whether that took over from the instance it replaces.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Arrival {
    origin: Origin,
    inherited: bool,
}

impl Arrival {
    pub(crate) fn new(origin: Origin) -> Self {
        Self {
            origin,
            inherited: false,
        }
    }

    /// Notes that the entry's instance took over from the running one it
    /// replaces (see [`crate::Module::take_over`]).
    pub(super) fn inherit(&mut self) {
        self.inherited = true;
    }

    /// Whether it took over from the running instance it replaces.
    pub(super) fn inherited(self) -> bool {
        self.inherited
    }

    /// Whether the running instance plays on.
    pub(crate) fn survives(self) -> bool {
        self.origin == Origin::Survivor
    }

    /// Whether nothing of a running instance plays on in it.
    pub(crate) fn is_fresh(self) -> bool {
        !self.survives() && !self.inherited
    }

    /// Whether it replaced a running instance and goes on with that one's
    /// inputs, releases and onsets, so the notes it plays hold.
    pub(super) fn keeps_inputs(self) -> bool {
        self.inherited && matches!(self.origin, Origin::Carried | Origin::Kept)
    }

    /// Whether what was waiting for the running instance it replaced goes
    /// on to it. For one that kept only inner modules it is refused, as for
    /// any rebuild.
    pub(super) fn takes_requests(self) -> bool {
        self.inherited && self.origin == Origin::Carried
    }
}
