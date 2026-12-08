//! A batch applied at once that only writes controls is checked without
//! building the edited invention, so what only a build could refuse is
//! refused only where a build still runs: a write naming audio, and a timed
//! batch.

use serde_json::json;

use super::real_modules::{silent_wav, start_doc, text};
use super::{doc, number, set, BASE};
use crate::invention::manual_backend::Pump;
use crate::invention::runtime::RunningInvention;
use crate::rpc::{EditWhen, RpcErrorCode};

/// BASE with a sample player whose authored sample has since gone, as when
/// the package it came from was removed after the invention loaded.
fn with_a_sample_gone(dir: &tempfile::TempDir) -> (RunningInvention, Pump) {
    let mut document = doc(BASE);
    document.modules.push(crate::ModuleSpec {
        id: "smp".into(),
        module_type: "sample_player".into(),
        name: None,
        config: json!({ "asset": silent_wav(dir, "old.wav") }),
    });
    let (running, pump) = start_doc(document);
    running.state.lock().unwrap().document_write_control(
        "smp",
        "asset",
        &text(&dir.path().join("gone.wav").to_string_lossy()),
    );
    (running, pump)
}

#[test]
fn a_write_naming_a_sample_that_does_not_load_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut document = doc(BASE);
    document.modules.push(crate::ModuleSpec {
        id: "smp".into(),
        module_type: "sample_player".into(),
        name: None,
        config: json!({ "asset": silent_wav(&dir, "kick.wav") }),
    });
    let (mut running, _pump) = start_doc(document);
    let error = running
        .apply_edits(&[set("smp", "asset", text("/no/such/sample.wav"))])
        .expect_err("only a build loads the sample");
    assert_eq!(error.code, RpcErrorCode::ModuleBuildFailed, "{error:?}");
}

#[test]
fn a_write_beside_a_module_that_no_longer_builds_commits() {
    let dir = tempfile::tempdir().unwrap();
    let (mut running, pump) = with_a_sample_gone(&dir);
    let report = running
        .apply_edits(&[set("osc1", "frequency", number(220.0))])
        .expect("the write leaves the sample player as it runs");
    assert!(report.controls_failed.is_empty(), "{report:?}");
    pump.block();
    assert_eq!(
        running.get_control("osc1", "frequency").unwrap(),
        number(220.0)
    );
}

#[test]
fn a_timed_write_beside_a_module_that_no_longer_builds_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (mut running, _pump) = with_a_sample_gone(&dir);
    let when = EditWhen::AfterSamples { samples: 64 };
    let error = running
        .apply_edits_at(&[set("osc1", "frequency", number(220.0))], &when, None)
        .expect_err("a timed batch is built whole");
    assert_eq!(error.code, RpcErrorCode::ModuleBuildFailed, "{error:?}");
}
