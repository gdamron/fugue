use super::*;

fn sample() -> Lockfile {
    let mut lock = Lockfile::new();
    lock.add_root("fugue.demo.reverb");
    lock.upsert(
        "fugue.demo.reverb",
        LockedPackage {
            files: Default::default(),
            version: "1.2.3".into(),
            kind: "module".into(),
            source: LockSource::Registry {
                id: "fugue.demo.reverb".into(),
                version: "1.2.3".into(),
            },
            integrity: "sha256:abc".into(),
            path: PathBuf::from("/packs/fugue.demo.reverb/1.2.3"),
            dependencies: vec!["fugue.demo.util@0.4.0".into()],
        },
    );
    lock
}

#[test]
fn round_trips_through_bytes() {
    let lock = sample();
    let bytes = lock.to_bytes().unwrap();
    let parsed = Lockfile::from_slice(&bytes).unwrap();
    assert_eq!(lock, parsed);
}

#[test]
fn serializes_deterministically_with_trailing_newline() {
    let bytes = sample().to_bytes().unwrap();
    assert_eq!(*bytes.last().unwrap(), b'\n');
    // Stable across repeated serialization.
    assert_eq!(bytes, sample().to_bytes().unwrap());
}

#[test]
fn roots_are_written_sorted_and_once() {
    let lock = Lockfile {
        roots: ["b", "a", "b"].map(String::from).to_vec(),
        ..Default::default()
    };
    let written = Lockfile::from_slice(&lock.to_bytes().unwrap()).unwrap();
    assert_eq!(written.roots, ["a", "b"]);
}

#[test]
fn upgrades_v1_lockfile() {
    let v1 = br#"{
        "version": 1,
        "packages": {
            "fugue.demo.reverb": {
                "version": "1.2.3",
                "kind": "module",
                "source": "github:ilusiv/demo@v1.2.3",
                "path": "/packs/fugue.demo.reverb/1.2.3"
            }
        }
    }"#;
    let lock = Lockfile::from_slice(v1).unwrap();
    assert_eq!(lock.version, LOCKFILE_VERSION);
    let entry = &lock.packages["fugue.demo.reverb"];
    assert_eq!(entry.version, "1.2.3");
    assert_eq!(entry.integrity, "");
    assert_eq!(
        entry.source,
        LockSource::Git {
            repository: "ilusiv/demo".into(),
            reference: Some("v1.2.3".into()),
        }
    );
}

#[test]
fn parses_legacy_sources() {
    assert_eq!(
        LockSource::parse_legacy("local:/tmp/pkg"),
        LockSource::Local {
            path: "/tmp/pkg".into()
        }
    );
    assert_eq!(
        LockSource::parse_legacy("fugue.demo.util@0.4.0"),
        LockSource::Registry {
            id: "fugue.demo.util".into(),
            version: "0.4.0".into()
        }
    );
    assert_eq!(
        LockSource::parse_legacy("github:ilusiv/demo"),
        LockSource::Git {
            repository: "ilusiv/demo".into(),
            reference: None
        }
    );
}

#[test]
fn rejects_unknown_version() {
    let err = Lockfile::from_slice(br#"{"version": 99}"#).unwrap_err();
    assert!(err.to_string().contains("unsupported lockfile version"));
}
