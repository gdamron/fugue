//! Settling a live graph whose backend never renders on its own.

use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, Weak};

use super::{publisher, LiveGraph, Publisher, Reclaimer};
use crate::invention::graph::MAX_INSTALLS_PER_BLOCK;
use crate::modules::dac::Settle;

/// Settles a live graph whose backend never renders on its own, so that
/// each settle takes up every change made before it:
///
/// - under the publisher, so every edit and request submitted so far is
///   in the queue, in the order they were submitted;
/// - then under the backend's render lock, it frees what earlier blocks
///   retired, leaving the retire ring room to install a waiting
///   publication and the request drain room for payloads, and renders a
///   zero-length block.
///
/// Lock order: publisher, then render. Nothing holding the render lock
/// takes the publisher.
#[derive(Clone)]
pub(crate) struct Settler {
    pub(super) publisher: Weak<Mutex<Publisher>>,
    pub(super) render: Settle,
    pub(super) reclaimer: Arc<Reclaimer>,
}

/// Zero-length blocks one settle renders at most: enough to install a full
/// queue of edits, a bounded number a block, and then take up the requests
/// behind the last of them.
const MAX_SETTLE_BLOCKS: usize = (publisher::REQUEST_QUEUE_CAPACITY + publisher::EDIT_RESERVE)
    .div_ceil(MAX_INSTALLS_PER_BLOCK)
    + 1;

/// Zero-length blocks one settle renders at most after that, so the
/// reserved requests queued, and those the request channel held for want
/// of room, are taken: each block takes a budget's worth.
const HELD_SETTLE_BLOCKS: usize = (publisher::QUEUE_SLOTS
    + crate::control_request::BACKLOG_CAPACITY)
    .div_ceil(publisher::REQUEST_QUEUE_CAPACITY);

impl Settler {
    /// Call it with no lock held, never from inside a render.
    ///
    /// Renders until every edit published so far has installed: a block
    /// installs a bounded number, so a burst of edits from several threads
    /// can take a few. One block that installs them all also takes up the
    /// requests queued, as many as its budget, and only a burst of reserved
    /// ones (note offs), which may take any slot, can outnumber it, the rest
    /// taken in the blocks after; after several, one more takes up the
    /// requests behind the last install. Then, while reserved requests wait
    /// in the queue or the channel holds them for want of room, it renders
    /// until they have all been taken.
    pub(crate) fn settle(&self) {
        // Most retirements are freed here, off both locks.
        self.reclaimer.reclaim();
        let Some(publisher) = self.publisher.upgrade() else {
            return;
        };
        let publisher = publisher.lock().unwrap();
        let published = publisher.generation();
        let block = || {
            self.render.settle(|| {
                self.reclaimer.reclaim();
            })
        };
        // A render that panics fails its graph, which refuses every later
        // submission: the publisher is released before the panic goes on,
        // so it is not poisoned and those submissions can be refused.
        let settled = catch_unwind(AssertUnwindSafe(|| {
            for blocks in 1..=MAX_SETTLE_BLOCKS {
                if !block() {
                    return;
                }
                if publisher.applied() >= published {
                    if blocks > 1 {
                        block();
                    }
                    for _ in 0..HELD_SETTLE_BLOCKS {
                        let held = !publisher.flush_held();
                        if !held && !publisher.reserved_waiting() || !block() {
                            return;
                        }
                    }
                    return;
                }
            }
        }));
        drop(publisher);
        if let Err(panic) = settled {
            resume_unwind(panic);
        }
    }
}

impl LiveGraph {
    /// Takes up every change made so far with a zero-length block, when the
    /// backend never renders on its own. Call it with no lock held.
    pub(super) fn settle(&self) {
        if let Some(settler) = &self.settler {
            settler.settle();
            // What the settle landed is adopted at once.
            drop(self.lock());
        }
    }
}
