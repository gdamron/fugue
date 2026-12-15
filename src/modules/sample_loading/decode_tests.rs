use std::io::Cursor;

use super::{decode, reservation, split, Decoded, FLAC_MAX_EXPANSION};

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

/// Each channel is held at exactly its length, with no slack.
fn assert_exact(channel: &[f32], capacity: usize, frames: usize) {
    assert_eq!(channel.len(), frames);
    assert_eq!(capacity, frames, "a channel holds no slack");
}

#[test]
fn a_stereo_wav_decodes_into_two_channels_of_exact_size() {
    let samples: Vec<i32> = (0..2000).map(|i| (i * 13 % 6000) - 3000).collect();
    let out = decoded("a.wav", wav(2, 16, false, &samples));
    let right = out
        .right
        .as_ref()
        .expect("a stereo file keeps its second channel");
    assert_exact(&out.left, out.left.capacity(), 1000);
    assert_exact(right, right.capacity(), 1000);
    assert_eq!(out.sample_rate, 44_100);
    for (frame, pair) in samples.chunks(2).enumerate() {
        assert_eq!(out.left[frame], pair[0] as f32 / 32768.0);
        assert_eq!(right[frame], pair[1] as f32 / 32768.0);
    }
}

#[test]
fn a_mono_wav_decodes_into_one_channel() {
    let samples: Vec<i32> = (0..500).map(|i| i * 7 - 1700).collect();
    let out = decoded("a.wav", wav(1, 16, false, &samples));
    assert!(out.right.is_none());
    assert_exact(&out.left, out.left.capacity(), 500);
}

#[test]
fn integer_and_float_wavs_keep_their_scaling() {
    let out = decoded("a.wav", wav(1, 24, false, &[8_388_607, -8_388_608, 1]));
    assert_eq!(
        out.left,
        [8_388_607.0 / 8_388_608.0, -1.0, 1.0 / 8_388_608.0]
    );
    let out = decoded("a.wav", wav(1, 32, true, &[250, -1500]));
    assert_eq!(
        out.left,
        [0.25, -1.5],
        "float samples pass through unclamped"
    );
}

#[test]
fn channels_past_the_second_are_not_kept() {
    let out = decoded("a.wav", wav(3, 16, false, &[1, 2, 3, 4, 5, 6]));
    assert_eq!(out.left, [1.0 / 32768.0, 4.0 / 32768.0]);
    assert_eq!(out.right.unwrap(), [2.0 / 32768.0, 5.0 / 32768.0]);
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

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_flac_decodes_into_channels_of_exact_size() {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;

    let samples: Vec<i32> = (0..4000).map(|i| (i * 31 % 20000) - 10000).collect();
    let config = flacenc::config::Encoder::default().into_verified().unwrap();
    let source = flacenc::source::MemSource::from_samples(&samples, 2, 16, 44_100);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size).unwrap();
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream.write(&mut sink).unwrap();

    let out = decoded("a.flac", sink.as_slice().to_vec());
    let right = out.right.as_ref().unwrap();
    assert_exact(&out.left, out.left.capacity(), 2000);
    assert_exact(right, right.capacity(), 2000);
    assert_eq!(out.left[7], samples[14] as f32 / 32768.0);
    assert_eq!(right[7], samples[15] as f32 / 32768.0);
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
