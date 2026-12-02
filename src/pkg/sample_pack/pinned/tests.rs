use super::*;
use crate::pkg::sample_pack::parse_str;
use serde_json::{json, Value};

const KICK: &[u8] = b"RIFF kick";
const ANY_SHA: &str = "4f1b0d8a8d6a3d3c1cbbd1a5e6c2b6a4e3fb7a0f8e7ae3c43b1c4d1ad27e0d8b";

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    crate::hex::lower_hex(&Sha256::digest(bytes))
}

fn pack(files: serde_json::Value) -> SamplePackManifest {
    parse_str(&json!({"license": "CC0-1.0", "sample_rate": [48000], "files": files}).to_string())
        .expect("a valid entry")
}

fn file(path: &str, bytes: &[u8]) -> serde_json::Value {
    json!({"path": path, "sha256": sha(bytes), "size": bytes.len()})
}

#[test]
fn a_pack_with_every_file_pinned_passes() {
    let manifest = pack(json!([
        file("samples/kick.wav", KICK),
        file("samples/Snare_2.wav", b"x")
    ]));
    assert!(pinned(&manifest));
    assert_eq!(check(&manifest, "samples.json"), Ok(()));
    assert_eq!(check_bytes(&manifest.files[0], KICK), Ok(()));
}

#[test]
fn a_file_without_a_hash_or_size_is_unpinned() {
    for unpinned in [
        json!({"path": "samples/kick.wav", "size": 9}),
        json!({"path": "samples/kick.wav", "sha256": sha(KICK)}),
    ] {
        let manifest = pack(json!([unpinned]));
        assert!(!pinned(&manifest));
        assert_eq!(
            check(&manifest, "samples.json"),
            Err(PinError::Unpinned {
                path: "samples/kick.wav".into()
            })
        );
    }
}

#[test]
fn a_malformed_hash_fails_validation() {
    let entry = json!({"license": "CC0-1.0", "sample_rate": [48000], "files": [
        {"path": "a.wav", "sha256": ANY_SHA.to_uppercase(), "size": 1}
    ]});
    let error = parse_str(&entry.to_string()).expect_err("uppercase hex");
    assert!(error.to_string().contains("`a.wav`: sha256"), "{error}");
}

#[test]
fn paths_a_fetch_may_not_write_are_refused() {
    for path in [
        ".hidden.wav",
        "samples/.git/config",
        "samples/kick wav.wav",
        "samples/kick%2e.wav",
        "samples/kick:1.wav",
        "samples/kïck.wav",
        "C:/kick.wav",
    ] {
        let manifest = pack(json!([file(path, KICK)]));
        assert_eq!(
            check(&manifest, "samples.json"),
            Err(PinError::UnsafePath { path: path.into() }),
            "{path}"
        );
    }
    let long = format!("samples/{}.wav", "a".repeat(252));
    let manifest = pack(json!([file(&long, KICK)]));
    assert!(matches!(
        check(&manifest, "samples.json"),
        Err(PinError::UnsafePath { .. })
    ));
}

#[test]
fn the_package_s_own_files_are_reserved() {
    for path in [
        "fugue.pkg.json",
        "Package.json",
        "samples.json",
        "SAMPLES.JSON",
    ] {
        let manifest = pack(json!([file(path, KICK)]));
        assert_eq!(
            check(&manifest, "samples.json"),
            Err(PinError::ReservedPath { path: path.into() }),
            "{path}"
        );
    }
    let manifest = pack(json!([file("samples.json", KICK)]));
    assert_eq!(check(&manifest, "index/samples.json"), Ok(()));
}

#[test]
fn paths_that_fold_together_collide() {
    let manifest = pack(json!([
        file("samples/Kick.wav", KICK),
        file("samples/kick.WAV", b"y")
    ]));
    assert_eq!(
        check(&manifest, "samples.json"),
        Err(PinError::Collision {
            path: "samples/Kick.wav".into(),
            other: "samples/kick.WAV".into()
        })
    );
    let manifest = pack(json!([
        file("samples/kick", KICK),
        file("Samples/kick/one.wav", b"y")
    ]));
    let error = check(&manifest, "samples.json").expect_err("a file is another's folder");
    assert!(matches!(error, PinError::Collision { .. }), "{error}");
    assert!(error.to_string().contains("samples/kick"), "{error}");
    // One folder spelled two ways would merge on a case-insensitive
    // filesystem, and its files would hash differently there.
    let manifest = pack(json!([
        file("samples/a.wav", KICK),
        file("Samples/b.wav", b"y")
    ]));
    assert_eq!(
        check(&manifest, "samples.json"),
        Err(PinError::Collision {
            path: "samples".into(),
            other: "Samples".into()
        })
    );
    let manifest = pack(json!([
        file("kit/Low/a.wav", KICK),
        file("kit/low/b.wav", b"y")
    ]));
    assert!(matches!(
        check(&manifest, "samples.json"),
        Err(PinError::Collision { .. })
    ));
}

#[test]
fn a_trailing_period_is_not_a_safe_path() {
    for path in ["samples/kick.wav.", "samples./kick.wav", "fugue.pkg.json."] {
        assert!(!is_safe_path(path), "{path}");
        let manifest = pack(json!([file(path, KICK)]));
        assert_eq!(
            check(&manifest, "samples.json"),
            Err(PinError::UnsafePath { path: path.into() })
        );
    }
}

#[test]
fn a_windows_device_name_is_not_a_safe_path() {
    for path in [
        "samples/con.wav",
        "NUL",
        "aux.wav",
        "kit/COM1.wav",
        "lpt9/a.wav",
        "prn.tar.wav",
    ] {
        assert!(!is_safe_path(path), "{path}");
    }
    for path in ["samples/console.wav", "com10.wav", "nulls/a.wav", "lpt.wav"] {
        assert!(is_safe_path(path), "{path}");
    }
}

#[test]
fn a_sample_may_not_sit_under_or_be_a_folder_of_the_package_s_own_files() {
    let refused = |files: Value, entry: &str, path: &str| {
        let error = check(&pack(files), entry).expect_err("a clash with the package's own files");
        assert_eq!(error, PinError::ReservedPath { path: path.into() });
        assert!(error.to_string().contains("package's own files"), "{error}");
    };
    refused(
        json!([file("fugue.pkg.json/tone.wav", KICK)]),
        "samples.json",
        "fugue.pkg.json/tone.wav",
    );
    refused(
        json!([file("Package.json/tone.wav", KICK)]),
        "samples.json",
        "Package.json/tone.wav",
    );
    refused(json!([file("index", KICK)]), "index/samples.json", "index");
    // The entry's folder spelled another way is two spellings of one folder.
    let error = check(
        &pack(json!([file("index/tone.wav", KICK)])),
        "Index/samples.json",
    )
    .expect_err("one folder spelled two ways");
    assert!(matches!(error, PinError::Collision { .. }), "{error}");
    assert_eq!(
        check(
            &pack(json!([file("index/tone.wav", KICK)])),
            "index/samples.json"
        ),
        Ok(())
    );
}

#[test]
fn too_many_or_too_large_files_are_refused() {
    let big = json!({"path": "a.wav", "sha256": ANY_SHA, "size": MAX_PACKAGE_BYTES});
    let manifest = pack(json!([big, file("b.wav", KICK)]));
    assert_eq!(
        check(&manifest, "samples.json"),
        Err(PinError::TooLarge {
            bytes: MAX_PACKAGE_BYTES + KICK.len() as u64
        })
    );
    let files: Vec<_> = (0..=MAX_FILES)
        .map(|n| file(&format!("s/{n}.wav"), KICK))
        .collect();
    let manifest = pack(json!(files));
    assert_eq!(
        check(&manifest, "samples.json"),
        Err(PinError::TooManyFiles {
            count: MAX_FILES + 1
        })
    );
}

#[test]
fn fetched_bytes_must_match_the_listed_size_and_hash() {
    let manifest = pack(json!([file("samples/kick.wav", KICK)]));
    let listed = &manifest.files[0];
    let error = check_bytes(listed, b"RIFF kic").expect_err("short");
    assert_eq!(
        error,
        PinError::SizeMismatch {
            path: "samples/kick.wav".into(),
            expected: 9,
            actual: 8
        }
    );
    let error = check_bytes(listed, b"RIFF kicK").expect_err("changed");
    assert!(matches!(error, PinError::HashMismatch { .. }));
    let text = error.to_string();
    assert!(
        text.starts_with("`samples/kick.wav` has SHA-256 "),
        "{text}"
    );
    assert!(text.ends_with(&sha(KICK)), "{text}");
}
