//! The tables one drain plays, a cursor each: what the cursors on clocks
//! and those on edges share, which is how tables are found.
//!
//! The graph looks for its tables again after its modules changed:
//! [`Tables::seek`] marks every one unfound, each is found or added,
//! [`Tables::prune`] ends the rest, freeing their room, and
//! [`Tables::order`] puts them in module order.

use super::{BeatHost, BeatTable};

/// A table played, and its cursor.
pub(super) struct Playing<C> {
    /// The table's id ([`BeatTable::id`]).
    pub(super) table: usize,
    /// Its module, in the installed order.
    pub(super) module: usize,
    /// Found again since the graph last looked for tables.
    found: bool,
    pub(super) cursor: C,
}

impl<C> Playing<C> {
    /// The table, while its module still has it.
    pub(super) fn table<'a>(&self, host: &'a impl BeatHost) -> Option<&'a dyn BeatTable> {
        host.table(self.module)
            .filter(|table| table.id() == self.table)
    }
}

/// See the module docs. Single-threaded (the audio thread), allocated once
/// on a control thread and never grown: nothing here allocates or frees
/// but [`Self::new`].
pub(super) struct Tables<C> {
    entries: Vec<Playing<C>>,
    limit: usize,
}

impl<C> Tables<C> {
    /// Room for `capacity` tables. Allocates: control thread.
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            entries: Vec::with_capacity(capacity),
            limit: capacity,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Playing<C>> {
        self.entries.iter()
    }

    pub(super) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Playing<C>> {
        self.entries.iter_mut()
    }

    /// Whether table `table` is among them.
    pub(super) fn has(&self, table: usize) -> bool {
        self.entries.iter().any(|playing| playing.table == table)
    }

    /// Starts looking for the graph's tables again.
    pub(super) fn seek(&mut self) {
        for playing in &mut self.entries {
            playing.found = false;
        }
    }

    /// Table `table`'s cursor, found again at `module`; none for a table
    /// not among them.
    pub(super) fn find(&mut self, table: usize, module: usize) -> Option<&mut C> {
        let mut entries = self.entries.iter_mut();
        let playing = entries.find(|playing| playing.table == table)?;
        (playing.module, playing.found) = (module, true);
        Some(&mut playing.cursor)
    }

    /// Adds table `table`, found at `module`. Returns whether it has room.
    pub(super) fn add(&mut self, table: usize, module: usize, cursor: C) -> bool {
        let room = self.entries.len() < self.limit;
        if room {
            self.entries.push(Playing {
                table,
                module,
                found: true,
                cursor,
            });
        }
        room
    }

    /// Ends the tables not found since [`Self::seek`], calling `ended` with
    /// each one's id.
    pub(super) fn prune(&mut self, mut ended: impl FnMut(usize)) {
        self.entries.retain(|playing| {
            if !playing.found {
                ended(playing.table);
            }
            playing.found
        });
    }

    /// Puts them in their modules' order, so entries of several tables
    /// firing at one sample write in module order (the last module's write
    /// lands), however and whenever each table was found.
    pub(super) fn order(&mut self) {
        self.entries.sort_unstable_by_key(|playing| playing.module);
    }
}
