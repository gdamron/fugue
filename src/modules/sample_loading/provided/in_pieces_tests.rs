use super::*;
use crate::modules::sample_loading::provided::{record, resolve};
use crate::modules::sample_loading::{load_cached_sample, provide_package_sample};

/// A WAV of `frames` frames, `bits` deep, each sample different.
fn wav(frames: usize, channels: u16, bits: u16) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels,
        sample_rate: 44_100,
        bits_per_sample: bits,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut cursor, spec).unwrap();
    for sample in 0..frames * usize::from(channels) {
        writer
            .write_sample(sample as i32 * 37 % 20_000 - 10_000)
            .unwrap();
    }
    writer.finalize().unwrap();
    cursor.into_inner()
}

// Each test names its own packages: the provided files are process-wide.
// One process stands in for two engines here, so a file decoded as one
// package is taken as another.

/// Decodes `bytes` as `a.wav` of package `id`, and describes it as the same
/// file of `id.taken`, for an [`Intake`] to take.
fn decoded(id: &str, bytes: Vec<u8>) -> Description {
    provide_package_sample(id, "1.0.0", "a.wav", bytes, 48_000).unwrap();
    let description = describe(id, "1.0.0", "a.wav").unwrap();
    Description {
        source: format!("{id}.taken@=1.0.0:a.wav"),
        ..description
    }
}

/// Fills `channel` of the file `intake` is taking with `frames` frames of
/// package `id`'s `a.wav` from `offset`, as a host passes a piece.
fn pass(intake: &mut Intake, id: &str, channel: usize, offset: usize, frames: usize) {
    let filled = read(
        (id, "1.0.0", "a.wav"),
        channel,
        (offset, frames),
        |piece| match piece {
            Piece::I16(piece) => intake.fill(channel, piece.len(), |spare| {
                spare.write_copy_of_slice(piece)
            }),
            Piece::F32(piece) => intake.fill(channel, piece.len(), |spare| {
                spare.write_copy_of_slice(piece)
            }),
        },
    );
    filled.unwrap().unwrap();
}

/// Takes all of `described` from package `id`, `piece` frames at a time.
fn take(intake: &mut Intake, id: &str, described: &Description, piece: usize) -> String {
    assert!(intake.begin(described).unwrap());
    for channel in 0..described.channels {
        for offset in (0..described.frames).step_by(piece) {
            pass(intake, id, channel, offset, piece);
        }
    }
    intake.finish(48_000).unwrap()
}

#[test]
fn a_file_taken_in_pieces_is_held_as_the_one_decoded_in_place() {
    let files = [
        ("stereo", 2, 16, Format::I16),
        ("mono", 1, 16, Format::I16),
        ("deep", 2, 24, Format::F32),
    ];
    for (name, channels, bits, format) in files {
        let id = format!("test.pieces.{name}");
        let described = decoded(&id, wav(2_500, channels, bits));
        assert_eq!(described.format, format);
        let mut intake = Intake::default();
        assert!(intake.begin(&described).unwrap());
        for channel in 0..usize::from(channels) {
            // The last piece is short, and one past the end is empty.
            (0..4).for_each(|piece| pass(&mut intake, &id, channel, piece * 1_000, 1_000));
        }
        let place = match &intake.unfinished.as_ref().unwrap().taking {
            Taking::I16((left, _)) => left.as_ptr() as usize,
            Taking::F32((left, _)) => left.as_ptr() as usize,
        };
        let taken = intake.finish(48_000).unwrap();
        assert_eq!(taken, described.source);
        assert_eq!(
            describe(&format!("{id}.taken"), "1.0.0", "a.wav"),
            Ok(described)
        );
        // Held where it was filled: finishing moved no frame.
        let kept = match &*held(&taken).unwrap().frames {
            Frames::I16(channels) => channels.left.as_ptr() as usize,
            Frames::F32(channels) => channels.left.as_ptr() as usize,
        };
        assert_eq!(kept, place, "{name}");
        // It resolves and loads as the decoded file does, at any rate.
        let named = PackageAudioRef::parse(&format!("{id}.taken@^1:a.wav")).unwrap();
        assert_eq!(resolve(&named), Some(taken.clone()));
        for rate in [48_000, 44_100] {
            let decoded = load_cached_sample(&format!("{id}@=1.0.0:a.wav"), rate).unwrap();
            let taken = load_cached_sample(&taken, rate).unwrap();
            assert_eq!(taken.len(), decoded.len(), "{name}");
            for frame in 0..decoded.len() {
                assert_eq!(
                    taken.frame_at(frame),
                    decoded.frame_at(frame),
                    "{name} {frame}"
                );
                let pos = frame as f64 * 0.7;
                assert_eq!(
                    taken.sample_at(pos),
                    decoded.sample_at(pos),
                    "{name} {frame}"
                );
            }
        }
    }
}

#[test]
fn a_description_is_the_json_a_host_passes() {
    let described = decoded("test.pieces.json", wav(100, 2, 16));
    let json = serde_json::to_value(&described).unwrap();
    let fingerprint = json["fingerprint"].as_str().unwrap().to_string();
    assert_eq!(
        json,
        serde_json::json!({
            "source": "test.pieces.json.taken@=1.0.0:a.wav", "sample_rate": 44_100,
            "frames": 100, "channels": 2, "format": "i16", "fingerprint": fingerprint,
        })
    );
    assert_eq!(
        serde_json::from_value::<Description>(json).unwrap(),
        described
    );
    let not_provided = describe("test.pieces.json", "1.0.0", "b.wav").unwrap_err();
    assert!(
        not_provided.contains("was not provided to this engine"),
        "{not_provided}"
    );
    let no_channel = read(("test.pieces.json", "1.0.0", "a.wav"), 2, (0, 1), |_| ()).unwrap_err();
    assert!(no_channel.contains("has no channel 2"), "{no_channel}");
}

#[test]
fn the_fingerprint_rules_of_providing_hold() {
    let id = "test.pieces.rules";
    let bytes = wav(64, 1, 16);
    let described = decoded(id, bytes.clone());
    let mut intake = Intake::default();
    let taken = take(&mut intake, id, &described, 24);
    // The same file again is nothing to take, from another engine or as bytes.
    assert_eq!(intake.begin(&described), Ok(false));
    assert!(intake.unfinished.is_none());
    let (source, new) = record(&format!("{id}.taken"), "1.0.0", "a.wav", bytes).unwrap();
    assert_eq!((source, new), (taken, false));
    // Other bytes are refused either way, in the same words.
    let other = Description {
        fingerprint: "63:00000000000000aa".to_string(),
        ..described.clone()
    };
    let refused = intake.begin(&other).unwrap_err();
    let as_bytes = record(&format!("{id}.taken"), "1.0.0", "a.wav", wav(63, 1, 16)).unwrap_err();
    assert!(
        refused.contains("already provided with other bytes"),
        "{refused}"
    );
    assert_eq!(refused, as_bytes);
}

#[test]
fn a_fill_that_is_not_the_files_is_refused_and_a_short_file_is_not_recorded() {
    let id = "test.pieces.refused";
    let described = decoded(id, wav(100, 1, 16));
    let mut intake = Intake::default();
    let none = intake.fill::<i16>(0, 0, |spare| spare.write_copy_of_slice(&[]));
    assert!(none.unwrap_err().contains("no sample is being taken"));
    assert!(intake
        .finish(48_000)
        .unwrap_err()
        .contains("no sample is being taken"));

    assert!(intake.begin(&described).unwrap());
    pass(&mut intake, id, 0, 0, 60);
    let mut refused = |channel, len: usize, float: bool| {
        let (ints, floats) = (vec![0_i16; len], vec![0_f32; len]);
        let filled = match float {
            true => intake.fill(channel, len, |spare| spare.write_copy_of_slice(&floats)),
            false => intake.fill(channel, len, |spare| spare.write_copy_of_slice(&ints)),
        };
        filled.unwrap_err()
    };
    assert!(refused(0, 41, false).contains("40 frames of channel 0 left"));
    assert!(refused(1, 40, false).contains("has no channel 1"));
    assert!(refused(0, 40, true).contains("not held as f32"));
    // A copy that does not fill the piece appends nothing.
    assert!(intake.fill::<i16>(0, 40, |_| &mut []).is_err());
    let short = intake.finish(48_000).unwrap_err();
    assert!(short.contains("not all here"), "{short}");
    assert!(held(&described.source).is_none());
    // Nothing was appended by a refusal, and the file is still being taken.
    pass(&mut intake, id, 0, 60, 40);
    assert_eq!(intake.finish(48_000), Ok(described.source));
}

#[test]
fn a_second_begin_drops_the_file_not_finished() {
    let (first, second) = ("test.pieces.first", "test.pieces.second");
    let dropped = decoded(first, wav(50, 1, 16));
    let kept = decoded(second, wav(80, 1, 16));
    let mut intake = Intake::default();
    assert!(intake.begin(&dropped).unwrap());
    pass(&mut intake, first, 0, 0, 50);
    assert_eq!(take(&mut intake, second, &kept, 80), kept.source);
    assert!(held(&dropped.source).is_none());
    assert!(intake.finish(48_000).is_err());
}

#[test]
fn a_description_that_names_no_file_to_hold_is_refused() {
    let described = decoded("test.pieces.described", wav(8, 1, 16));
    let mut intake = Intake::default();
    let refused = |description: Description| Intake::default().begin(&description).unwrap_err();
    let unpinned = "test.pieces.described.taken@^1:a.wav".to_string();
    for source in ["a.wav".to_string(), unpinned] {
        let refusal = refused(Description {
            source,
            ..described.clone()
        });
        assert!(
            refusal.contains("does not name a provided sample"),
            "{refusal}"
        );
    }
    for fingerprint in ["", "8", "x:0", "8:zz"] {
        let fingerprint = fingerprint.to_string();
        let refusal = refused(Description {
            fingerprint,
            ..described.clone()
        });
        assert!(
            refusal.contains("is not a provided sample's fingerprint"),
            "{refusal}"
        );
    }
    let large = format!("{}:0", super::super::MAX_PROVIDED_BYTES + 1);
    let refusal = refused(Description {
        fingerprint: large,
        ..described.clone()
    });
    assert!(
        refusal.contains("a provided sample may be at most"),
        "{refusal}"
    );
    for (frames, channels) in [(0, 1), (8, 0), (8, 3)] {
        let refusal = refused(Description {
            frames,
            channels,
            ..described.clone()
        });
        assert!(refusal.contains("in one channel or two"), "{refusal}");
    }
    let refusal = refused(Description {
        sample_rate: 0,
        ..described.clone()
    });
    assert!(refusal.contains("is described at 0 Hz"), "{refusal}");
    let refusal = refused(Description {
        frames: usize::MAX / 2,
        ..described.clone()
    });
    assert!(refusal.contains("does not fit in memory"), "{refusal}");
    // Nothing was begun by a refusal, and room that cannot be had is no error.
    assert!(intake.finish(48_000).is_err());
    reserve(1 << 20);
    reserve(usize::MAX);
}
