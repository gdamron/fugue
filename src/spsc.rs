//! The crate's single-producer, single-consumer queue, for handing values
//! across the audio-thread boundary (see [`ring`]).

use crate::sync;

mod ring;

pub(crate) use ring::{Consumer, Producer, Ring};

#[cfg(test)]
mod loom_tests;
#[cfg(test)]
mod tests;
