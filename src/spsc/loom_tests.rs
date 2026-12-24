//! Every interleaving of a producer and a consumer on a small ring: the
//! source file compiled a second time against loom's atomics and cells,
//! which fail a model when a slot's read and write are not ordered.

// The source file is deliberately loaded a second time, and not every item
// it defines is exercised here.
#![allow(clippy::duplicate_mod, dead_code)]

use crate::sync::modeled as sync;

#[path = "ring.rs"]
mod ring;

use loom::sync::atomic::{AtomicUsize, Ordering};
use loom::sync::Arc;
use loom::thread;

use ring::{Consumer, Producer, Ring};

/// Pushes `1..=count` from another thread, stopping at the first refused,
/// and returns how many were taken.
fn spawn_pushes(mut producer: Producer<usize>, count: usize) -> thread::JoinHandle<usize> {
    thread::spawn(move || {
        (1..=count)
            .take_while(|&value| producer.push(value).is_ok())
            .count()
    })
}

/// A producer reuses a ring's one slot while its claimed consumer pops: the
/// slot is written again only once read, and what was taken arrives in order.
#[test]
fn a_claimed_consumer_takes_every_value_pushed_in_order() {
    loom::model(|| {
        let ring = Ring::with_capacity(1);
        let mut consumer = Consumer::claim(ring.clone());
        let pushes = spawn_pushes(Producer::claim(ring), 2);
        let mut received = Vec::from_iter(consumer.pop());
        let pushed = pushes.join().unwrap();
        received.extend(std::iter::from_fn(|| consumer.pop()));
        assert_eq!(received, (1..=pushed).collect::<Vec<_>>());
    });
}

/// The same through the locked pops a control thread makes.
#[test]
fn locked_pops_take_every_value_pushed_in_order() {
    loom::model(|| {
        let ring = Ring::with_capacity(1);
        let pushes = spawn_pushes(Producer::claim(ring.clone()), 2);
        let mut received = Vec::from_iter(ring.pop());
        let pushed = pushes.join().unwrap();
        received.extend(std::iter::from_fn(|| ring.pop()));
        assert_eq!(received, (1..=pushed).collect::<Vec<_>>());
    });
}

/// A consumer that takes over from one dropped on another thread starts
/// where it stopped, reading no slot twice.
#[test]
fn a_locked_pop_carries_on_from_a_dropped_consumer() {
    loom::model(|| {
        let ring = Ring::with_capacity(2);
        let mut producer = Producer::claim(ring.clone());
        producer.push(1).unwrap();
        producer.push(2).unwrap();
        let mut consumer = Consumer::claim(ring.clone());
        let released = Arc::new(AtomicUsize::new(0));
        let popper = {
            let released = released.clone();
            thread::spawn(move || {
                assert_eq!(consumer.pop(), Some(1));
                drop(consumer);
                // Orders nothing itself: the claim's release must.
                released.store(1, Ordering::Relaxed);
            })
        };
        if released.load(Ordering::Relaxed) == 1 {
            let mut next = Consumer::claim(ring.clone());
            assert_eq!(next.pop(), Some(2));
        }
        popper.join().unwrap();
    });
}

/// What is left in a ring is dropped once, whichever end goes last.
#[test]
fn the_last_handle_drops_what_is_left() {
    struct Counted(Arc<AtomicUsize>);
    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    loom::model(|| {
        let drops = Arc::new(AtomicUsize::new(0));
        let ring = Ring::with_capacity(2);
        let mut producer = Producer::claim(ring.clone());
        let pusher = {
            let drops = drops.clone();
            thread::spawn(move || {
                for _ in 0..2 {
                    assert!(producer.push(Counted(drops.clone())).is_ok());
                }
            })
        };
        drop(ring.pop());
        drop(ring);
        pusher.join().unwrap();
        assert_eq!(drops.load(Ordering::Relaxed), 2);
    });
}
