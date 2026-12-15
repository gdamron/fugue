use std::io::Cursor;

use super::{decode, reservation, split, Decoded, FLAC_MAX_EXPANSION};
use crate::modules::sample_loading::store::{self, Channels, Frames};

/// A WAV file in memory holding `samples`, interleaved over `channels`.
fn wav(channels: u16, bits: u16, float: bool, samples: &[i32]) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels,
        sample_rate: 44_100,
        bits_per_sample: bits,
        sample_format: if float {
            hound::SampleFormat::Float
        } else {
            hound::SampleFormat::Int
        },
    };
    let mut bytes = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
    for &sample in samples {
        if float {
            writer.write_sample(sample as f32 / 1000.0).unwrap();
        } else {
            writer.write_sample(sample).unwrap();
        }
    }
    writer.finalize().unwrap();
    bytes.into_inner()
}

fn decoded(name: &str, bytes: Vec<u8>) -> Decoded {
    let size = Some(bytes.len() as u64);
    decode(name, Box::new(Cursor::new(bytes)), size).unwrap()
}

/// A file's channels held as 16-bit integers.
fn ints(frames: &Frames) -> &Channels<i16> {
    match frames {
        Frames::I16(channels) => channels,
        Frames::F32(_) => panic!("expected channels held as 16-bit integers"),
    }
}

/// A file's channels held as floats.
fn floats(frames: &Frames) -> &Channels<f32> {
    match frames {
        Frames::F32(channels) => channels,
        Frames::I16(_) => panic!("expected channels held as floats"),
    }
}

#[test]
fn a_16_bit_stereo_wav_is_held_as_its_integers() {
    let samples: Vec<i32> = (0..2000).map(|i| (i * 13 % 6000) - 3000).collect();
    let out = decoded("a.wav", wav(2, 16, false, &samples));
    let held = ints(&out.frames);
    let right = held
        .right
        .as_ref()
        .expect("a stereo file keeps its second channel");
    assert_eq!(out.sample_rate, 44_100);
    assert_eq!(held.left.len(), 1000);
    for (frame, pair) in samples.chunks(2).enumerate() {
        assert_eq!(i32::from(held.left[frame]), pair[0]);
        assert_eq!(i32::from(right[frame]), pair[1]);
        // Read back as the float a decode to floats makes.
        let expected = (pair[0] as f32 / 32768.0, pair[1] as f32 / 32768.0);
        assert_eq!(out.frames.frame(frame), expected);
    }
}

#[test]
fn a_mono_wav_is_held_once_and_reads_on_both_sides() {
    let samples: Vec<i32> = (0..500).map(|i| i * 7 - 1700).collect();
    let out = decoded("a.wav", wav(1, 16, false, &samples));
    assert!(ints(&out.frames).right.is_none());
    assert_eq!(out.frames.len(), 500);
    let value = samples[3] as f32 / 32768.0;
    assert_eq!(out.frames.frame(3), (value, value));
}

#[test]
fn an_8_bit_wav_is_held_widened_to_16_bits() {
    let out = decoded("a.wav", wav(1, 8, false, &[127, -128, 1]));
    assert_eq!(*ints(&out.frames).left, [127 << 8, -128 << 8, 1 << 8]);
    assert_eq!(out.frames.frame(0).0, 127.0 / 128.0);
    assert_eq!(out.frames.frame(1).0, -1.0);
}

#[test]
fn other_depths_are_held_as_floats_with_their_scaling() {
    let out = decoded("a.wav", wav(1, 24, false, &[8_388_607, -8_388_608, 1]));
    assert_eq!(
        *floats(&out.frames).left,
        [8_388_607.0 / 8_388_608.0, -1.0, 1.0 / 8_388_608.0]
    );
    let out = decoded("a.wav", wav(1, 32, true, &[250, -1500]));
    let held = floats(&out.frames);
    assert_eq!(
        *held.left,
        [0.25, -1.5],
        "float samples pass through unclamped"
    );
}

#[test]
fn channels_past_the_second_are_not_kept() {
    let out = decoded("a.wav", wav(3, 16, false, &[1, 2, 3, 4, 5, 6]));
    let held = ints(&out.frames);
    assert_eq!(*held.left, [1, 4]);
    assert_eq!(**held.right.as_ref().unwrap(), [2, 5]);
}

#[test]
fn a_file_without_a_sample_rate_is_refused() {
    let mut bytes = wav(1, 16, false, &[1, 2, 3]);
    bytes[24..28].copy_from_slice(&0u32.to_le_bytes());
    assert!(decode("a.wav", Box::new(Cursor::new(bytes)), None).is_err());
}

#[test]
fn held_integers_read_through_the_kernel_as_their_floats() {
    let left: Vec<i16> = (0..64).map(|i| (i * 977 % 60000 - 30000) as i16).collect();
    let right: Vec<i16> = left.iter().map(|v| v.wrapping_mul(3)).collect();
    let float = |v: &[i16]| {
        v.iter()
            .map(|&v| f32::from(v) / 32768.0)
            .collect::<Vec<_>>()
    };
    let held = Frames::I16(Channels::new(left.clone(), Some(right.clone())));
    let floats = Frames::F32(Channels::new(float(&left), Some(float(&right))));
    for step in 0..400 {
        let pos = step as f64 * 0.173 - 2.0;
        let (a, b) = (held.cubic(pos), floats.cubic(pos));
        assert_eq!(
            (a.0.to_bits(), a.1.to_bits()),
            (b.0.to_bits(), b.1.to_bits()),
            "at {pos}"
        );
    }
}

#[test]
fn a_corrupt_integer_past_16_bits_is_held_at_the_edge() {
    assert_eq!(store::to_i16(40_000, 16), i16::MAX);
    assert_eq!(store::to_i16(-40_000, 16), i16::MIN);
}

#[test]
fn a_trailing_partial_frame_reads_its_first_sample_on_both_sides() {
    let samples = [0.1f32, 0.2, 0.3].map(Ok::<f32, String>);
    let (left, right) = split(samples.into_iter(), 2, 2, 0).unwrap();
    assert_eq!(left, [0.1, 0.3]);
    assert_eq!(right.unwrap(), [0.2, 0.3]);
}

#[test]
fn a_header_claiming_more_frames_than_arrive_reserves_only_what_arrived() {
    let samples = (0..10).map(|i| Ok::<f32, String>(i as f32));
    let (left, right) = split(samples, 2, 1 << 40, 0).unwrap();
    assert_eq!(left.len(), 5);
    assert_eq!(left.capacity(), 5, "the claimed length is never reserved");
    assert_eq!(right.unwrap().capacity(), 5);
}

#[test]
fn a_header_length_the_input_can_hold_is_reserved_up_front() {
    // 1000 stereo 16-bit frames are 4000 bytes of audio after a 44-byte header.
    assert_eq!(reservation(1000, 2, 2, Some(4044), 1), 1000);
    assert_eq!(reservation(1000, 2, 2, Some(4000), 1), 1000);
    assert_eq!(
        reservation(1000, 2, 2, Some(500), FLAC_MAX_EXPANSION),
        1000,
        "a stream compressed eightfold still reserves"
    );
}

#[test]
fn a_header_length_the_input_cannot_hold_is_not_reserved() {
    assert_eq!(reservation(1 << 30, 1, 2, Some(44), 1), 0);
    assert_eq!(reservation(1000, 2, 2, Some(3999), 1), 0);
    assert_eq!(reservation(1000, 2, 2, Some(499), FLAC_MAX_EXPANSION), 0);
    assert_eq!(reservation(usize::MAX, 2, 4, Some(1 << 40), 1), 0);
    assert_eq!(
        reservation(1000, 2, 2, None, 1),
        0,
        "a stream of unknown size grows"
    );
}

#[test]
fn a_long_stereo_file_reserved_up_front_ends_at_exactly_its_length() {
    let frames = 3 * super::FIRST_RESERVATION + 17;
    let samples = (0..2 * frames).map(|i| Ok::<f32, String>(i as f32));
    let (left, right) = split(samples, 2, frames, frames).unwrap();
    let right = right.unwrap();
    assert_eq!((left.len(), left.capacity()), (frames, frames));
    assert_eq!((right.len(), right.capacity()), (frames, frames));
}

#[test]
fn a_long_file_with_a_truthful_header_ends_at_exactly_its_length() {
    let frames = 3 * super::FIRST_RESERVATION + 17;
    let samples = (0..frames).map(|i| Ok::<f32, String>(i as f32));
    let (left, _) = split(samples, 1, frames, 0).unwrap();
    assert_eq!(left.len(), frames);
    assert_eq!(left.capacity(), frames);
}

/// A stereo 16-bit FLAC of `samples`, interleaved.
fn flac(samples: &[i32]) -> Vec<u8> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;

    let config = flacenc::config::Encoder::default().into_verified().unwrap();
    let source = flacenc::source::MemSource::from_samples(samples, 2, 16, 44_100);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size).unwrap();
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream.write(&mut sink).unwrap();
    sink.as_slice().to_vec()
}

#[test]
fn a_16_bit_flac_is_held_as_its_integers() {
    let samples: Vec<i32> = (0..4000).map(|i| (i * 31 % 20000) - 10000).collect();
    let out = decoded("a.flac", flac(&samples));
    let held = ints(&out.frames);
    assert_eq!(held.left.len(), 2000);
    assert_eq!(i32::from(held.left[7]), samples[14]);
    assert_eq!(i32::from(held.right.as_ref().unwrap()[7]), samples[15]);
}

#[test]
fn a_flac_that_ends_before_its_header_says_is_refused() {
    let samples: Vec<i32> = (0..4000).map(|i| (i * 31 % 20000) - 10000).collect();
    let mut bytes = flac(&samples);
    // STREAMINFO's total samples end at byte 26 ("fLaC", a block header and
    // 18 bytes of block and frame sizes, rate, channels and depth first):
    // claim one frame more than every frame of the stream holds.
    assert_eq!(&bytes[22..26], 2000u32.to_be_bytes());
    bytes[22..26].copy_from_slice(&2001u32.to_be_bytes());
    let size = Some(bytes.len() as u64);
    let err = decode("a.flac", Box::new(Cursor::new(bytes)), size)
        .err()
        .expect("refused");
    assert!(
        err.contains("holds 2000 frames, but its header says 2001"),
        "{err}"
    );
}

#[test]
fn a_flac_that_runs_past_its_header_is_refused_before_it_grows() {
    let samples: Vec<i32> = (0..4000).map(|i| (i * 31 % 20000) - 10000).collect();
    let mut bytes = flac(&samples);
    bytes[22..26].copy_from_slice(&1999u32.to_be_bytes());
    let size = Some(bytes.len() as u64);
    let err = decode("a.flac", Box::new(Cursor::new(bytes)), size)
        .err()
        .expect("refused");
    assert!(
        err.contains("holds more than the 1999 frames its header says"),
        "{err}"
    );
}

#[test]
fn a_flac_length_past_32_bits_is_checked_in_full() {
    let samples: Vec<i32> = (0..4000).map(|i| (i * 31 % 20000) - 10000).collect();
    let mut bytes = flac(&samples);
    // The top 4 of the length's 36 bits share byte 21 with the bit depth.
    bytes[21] |= 0x01;
    let size = Some(bytes.len() as u64);
    let err = decode("a.flac", Box::new(Cursor::new(bytes)), size)
        .err()
        .expect("refused");
    let claimed = (1u64 << 32) + 2000;
    assert!(
        err.contains(&format!("header says {claimed}")) || err.contains("more than can be held"),
        "{err}"
    );
}

#[test]
fn a_file_or_bytes_give_the_decoder_their_size() {
    use crate::modules::sample_loading::{open_source, Opened};

    let bytes = wav(2, 16, false, &[1, 2, 3, 4]);
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), &bytes).unwrap();
    let opened = open_source(file.path().to_str().unwrap()).unwrap();
    assert_eq!(opened.size, Some(bytes.len() as u64));
    assert_eq!(Opened::bytes(bytes.clone()).size, Some(bytes.len() as u64));
}
