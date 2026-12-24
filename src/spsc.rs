//! The crate's single-producer, single-consumer queue, for handing values
//! across the audio-thread boundary (see [`ring`]).

mod ring;

pub(crate) use ring::{Consumer, Producer, Ring};

#[cfg(test)]
mod tests;
