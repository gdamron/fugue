use super::*;
use crate::{Invention, ModuleSpec};

mod control_revision;
mod control_timing;
mod discovery;
mod edits;
mod error;
mod event;
mod focus;
mod graph_change;
mod package;
mod pending;
mod pins;
mod recovery;
mod request;
mod response;
mod revision_call;
mod scope;
mod snapshot;
mod spectrogram;
mod summary;
mod timed;

fn test_invention() -> Invention {
    Invention {
        version: "1.0.0".to_string(),
        minimum_core_version: None,
        layout: Default::default(),
        main_clock: None,
        shown_controls: Vec::new(),
        directions: Vec::new(),
        picture: None,
        keywords: Vec::new(),
        title: Some("rpc-test".to_string()),
        description: None,
        developments: Vec::new(),
        assets: std::collections::BTreeMap::new(),
        modules: vec![ModuleSpec {
            id: "dac".to_string(),
            module_type: "dac".to_string(),
            name: None,
            config: serde_json::Value::Null,
        }],
        connections: Vec::new(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        controls: Vec::new(),
        source_path: None,
    }
}

fn revision(session: &str, revision: u64) -> RuntimeRevision {
    RuntimeRevision {
        session_id: session.to_string(),
        revision,
    }
}

#[test]
fn schema_version_rejects_incompatible_clients() {
    let error = validate_schema_version(RPC_SCHEMA_VERSION + 1).unwrap_err();
    assert_eq!(error.code, RpcErrorCode::IncompatibleSchemaVersion);
    assert!(error.message.contains("incompatible RPC schema version"));
}

#[cfg(feature = "rpc-schema")]
#[test]
fn runtime_rpc_schema_generates() {
    let schema = schema::runtime_rpc_schema();
    let json = serde_json::to_value(schema).unwrap();
    assert!(json.is_object());
}
