//! What debug builds refuse: a retired value dropped on the audio thread,
//! and retiring past the room there is.

use std::panic::{catch_unwind, AssertUnwindSafe};

use super::super::{Payload, RetireQueue, Retirer, Shared};
use super::Retired;
use crate::audio_thread::{on_audio_thread, AudioThreadScope};

/// Drops `value` inside an audio-thread scope; returns the panic message.
fn drop_on_audio<T>(value: T) -> String {
    let panic = catch_unwind(AssertUnwindSafe(|| {
        let _scope = AudioThreadScope::enter();
        drop(value);
    }))
    .unwrap_err();
    assert!(!on_audio_thread(), "the scope did not restore on unwind");
    panic.downcast::<String>().map(|message| *message).unwrap()
}

#[test]
fn dropping_on_the_audio_thread_panics() {
    let message = drop_on_audio(Payload::new(1u32));
    assert_eq!(
        message,
        "a Payload was dropped on the audio thread: retire it instead"
    );
    assert!(drop_on_audio(Shared::new(1u32)).starts_with("a Shared value"));
    assert!(drop_on_audio(Retired::from(Box::new(1u32))).starts_with("a Retired value"));
    assert!(drop_on_audio(Payload::owned(Box::new(1u32))).starts_with("a Payload"));

    // Outside the scope they drop quietly.
    drop(Payload::new(1u32));
    drop(Shared::new(1u32));
    drop(Retired::from(Box::new(1u32)));
}

#[test]
fn converting_inside_the_scope_does_not_panic() {
    let payload = Payload::new(1u32);
    let other = Payload::new(1u32);
    let scope = AudioThreadScope::enter();
    let shared = payload.downcast::<u32>().unwrap();
    let payload = Payload::from(shared.clone());
    let retired = [Retired::from(shared), Retired::from(payload)];
    let Err(refused) = other.downcast::<u8>() else {
        panic!("downcast to the wrong type");
    };
    drop(scope);
    drop((retired, refused));
}

#[test]
#[should_panic(expected = "check has_room first")]
fn retiring_past_a_full_retirer_panics() {
    let queue = RetireQueue::with_capacity(1);
    let mut retirer = Retirer::new(queue, 1);
    retirer.retire(Box::new(1u32));
    retirer.retire(Box::new(2u32));
    assert!(!retirer.has_room(1));
    retirer.retire(Box::new(3u32));
}
