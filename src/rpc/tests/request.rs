use super::*;
use crate::ControlValue;

#[test]
fn rpc_commands_round_trip_json() {
    let commands = vec![
        RpcCommand::LoadInvention {
            invention: Box::new(test_invention()),
            source_path: Some("/tmp/inv.json".to_string()),
            read_source: true,
            frozen: true,
            stop_on_end: true,
            end_source: Some("seq".to_string()),
        },
        RpcCommand::UnloadInvention,
        RpcCommand::PauseInvention,
        RpcCommand::ResumeInvention,
        RpcCommand::SetControl {
            module_id: "osc".to_string(),
            key: "frequency".to_string(),
            value: ControlValue::Number(440.0),
            intent: ControlWriteIntent::Author,
            source: None,
            priority: None,
            timing: Default::default(),
        },
        RpcCommand::SetControls {
            writes: vec![
                ControlWrite::new(
                    "osc".to_string(),
                    "frequency".to_string(),
                    ControlValue::Number(330.0),
                ),
                ControlWrite::new(
                    "mixer".to_string(),
                    "master".to_string(),
                    ControlValue::String("0.7".to_string()),
                ),
            ],
        },
        RpcCommand::AddModule {
            id: "osc".to_string(),
            module_type: "oscillator".to_string(),
            config: serde_json::json!({ "frequency": 440.0 }),
        },
        RpcCommand::RemoveModule {
            id: "osc".to_string(),
        },
        RpcCommand::Connect {
            from: "osc".to_string(),
            from_port: "audio".to_string(),
            to: "dac".to_string(),
            to_port: "audio".to_string(),
        },
        RpcCommand::Disconnect {
            from: "osc".to_string(),
            from_port: "audio".to_string(),
            to: "dac".to_string(),
            to_port: "audio".to_string(),
        },
        RpcCommand::SwapModule {
            id: "osc".to_string(),
            module_type: "lfo".to_string(),
            config: serde_json::json!({ "frequency": 2.0 }),
            preserve_connections: true,
            timing: Default::default(),
        },
        RpcCommand::SwapModule {
            id: "osc".to_string(),
            module_type: "lfo".to_string(),
            config: serde_json::json!({}),
            preserve_connections: true,
            timing: EditTiming {
                when: Some(EditWhen::NextBar {
                    beats_per_bar: Some(3.0),
                    clock: Some("clock".to_string()),
                }),
                ttl_ms: Some(2_000),
            },
        },
        RpcCommand::ReloadInvention {
            invention: Box::new(test_invention()),
            source_path: Some("/tmp/invention.json".to_string()),
            read_source: true,
            frozen: true,
            timing: EditTiming {
                when: Some(EditWhen::AtSample { sample: 48_000 }),
                ttl_ms: None,
            },
        },
        RpcCommand::GetRequest {
            id: "3-17".to_string(),
        },
        RpcCommand::InstallPackage(PackageInstallRequest {
            package: "demo".to_string(),
            version: Some("1.2.3".to_string()),
        }),
        RpcCommand::ListPackages {
            query: Default::default(),
        },
        RpcCommand::GetDevelopment {
            path: vec!["voice".to_string(), "env".to_string()],
        },
        RpcCommand::ListDevelopments {
            query: crate::pkg::content::ContentListQuery::default(),
        },
        RpcCommand::DescribeDevelopment {
            query: crate::pkg::content::ContentDetailQuery {
                schema_version: 1,
                reference: crate::pkg::content::ContentRef::Package {
                    package: "fugue.instruments.pad".into(),
                    version: "0.1.0".into(),
                },
            },
        },
        RpcCommand::ListExamples {
            query: crate::pkg::content::ContentListQuery::default(),
        },
        RpcCommand::DescribeExample {
            query: crate::pkg::content::ContentDetailQuery {
                schema_version: 1,
                reference: crate::pkg::content::ContentRef::Package {
                    package: "fugue.starter.example".into(),
                    version: "1.0.0".into(),
                },
            },
        },
        RpcCommand::LoadExample {
            query: crate::pkg::content::ContentDetailQuery {
                schema_version: 1,
                reference: crate::pkg::content::ContentRef::Package {
                    package: "fugue.starter.example".into(),
                    version: "1.0.0".into(),
                },
            },
            stop_on_end: true,
            end_source: Some("melody".into()),
        },
        RpcCommand::DescribeModuleTypes(ModuleTypeQuery::default()),
        RpcCommand::DescribeModule(DescribeModuleQuery {
            module_type: Some("mixer".into()),
            config: Some(serde_json::json!({"channel_count":8})),
            ..Default::default()
        }),
        RpcCommand::InspectInvention {
            query: InspectionQuery {
                selection: InspectionSelection::Module {
                    scope: String::new(),
                    id: "osc".into(),
                },
                cursor: None,
                limit: 50,
            },
        },
        RpcCommand::GetDiff {
            query: Default::default(),
        },
        RpcCommand::GetInvention {
            delivery: SnapshotDelivery::File,
        },
        RpcCommand::SaveInvention {
            path: "/tmp/saved.json".into(),
        },
        RpcCommand::ListPendingRequests {
            source: Some(PendingSource::Agent),
            detail: PendingDetail::Full,
        },
        RpcCommand::GetControl {
            module_id: "mel_1".into(),
            key: "cells.3".into(),
        },
    ];

    for command in commands {
        let request = RpcRequest::new(command.clone()).with_request_id("req-1");
        let json = serde_json::to_string(&request).unwrap();
        let decoded: RpcRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.schema_version, RPC_SCHEMA_VERSION);
        assert_eq!(decoded.payload, RpcRequestPayload::Command(command));
    }
}

#[test]
fn hello_request_round_trips() {
    let request = RpcRequest {
        schema_version: RPC_SCHEMA_VERSION,
        expected_revision: None,
        mutation: None,
        reply: MutationReply::Snapshot,
        request_id: Some("hello".to_string()),
        payload: RpcRequestPayload::Hello,
    };
    let json = serde_json::to_string(&request).unwrap();
    let decoded: RpcRequest = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded.payload, RpcRequestPayload::Hello);
}

#[test]
fn shutdown_command_round_trips() {
    let request = RpcRequest::new(RpcCommand::Shutdown).with_request_id("req-1");
    let json = serde_json::to_string(&request).unwrap();
    let decoded: RpcRequest = serde_json::from_str(&json).unwrap();
    assert_eq!(
        decoded.payload,
        RpcRequestPayload::Command(RpcCommand::Shutdown)
    );
}

#[test]
fn load_invention_defaults_stop_on_end_fields() {
    // Older clients omit the stop-on-end fields; they must default off.
    let json = serde_json::json!({
        "command": "load_invention",
        "invention": serde_json::to_value(test_invention()).unwrap(),
    });
    let command: RpcCommand = serde_json::from_value(json).unwrap();
    match command {
        RpcCommand::LoadInvention {
            frozen,
            stop_on_end,
            end_source,
            read_source,
            ..
        } => {
            assert!(
                !read_source,
                "a document is inline unless the client says it read it"
            );
            assert!(frozen, "frozen defaults on");
            assert!(!stop_on_end, "stop_on_end defaults off");
            assert_eq!(end_source, None);
        }
        other => panic!("expected LoadInvention, got {:?}", other),
    }
}

#[test]
fn control_writes_default_to_authoring_intent() {
    // Clients that predate write intents omit `intent`; their writes must keep
    // authoring (recorded, revision-advancing) exactly as before.
    let single: RpcCommand = serde_json::from_value(serde_json::json!({
        "command": "set_control",
        "module_id": "osc",
        "key": "frequency",
        "value": 440.0,
    }))
    .unwrap();
    assert!(matches!(
        single,
        RpcCommand::SetControl {
            intent: ControlWriteIntent::Author,
            ..
        }
    ));

    let batch: RpcCommand = serde_json::from_value(serde_json::json!({
        "command": "set_controls",
        "writes": [{ "module_id": "osc", "key": "frequency", "value": 330.0 }],
    }))
    .unwrap();
    let RpcCommand::SetControls { writes } = batch else {
        panic!("expected SetControls");
    };
    assert_eq!(writes[0].intent, ControlWriteIntent::Author);
}

#[test]
fn perform_intent_round_trips_on_the_wire() {
    let command = RpcCommand::SetControls {
        writes: vec![ControlWrite::performed(
            "osc",
            "frequency",
            ControlValue::Number(220.0),
        )],
    };
    let json = serde_json::to_value(&command).unwrap();
    assert_eq!(json["writes"][0]["intent"], "perform");
    assert_eq!(serde_json::from_value::<RpcCommand>(json).unwrap(), command);
}

#[test]
fn advances_revision_separates_authoring_from_performance() {
    let author = |intent| RpcCommand::SetControl {
        module_id: "osc".to_string(),
        key: "frequency".to_string(),
        value: ControlValue::Number(440.0),
        intent,
        source: None,
        priority: None,
        timing: Default::default(),
    };
    assert!(author(ControlWriteIntent::Author).advances_revision());
    assert!(!author(ControlWriteIntent::Perform).advances_revision());

    // A batch authors if any one of its writes does.
    let mixed = RpcCommand::SetControls {
        writes: vec![
            ControlWrite::performed("osc", "frequency", ControlValue::Number(1.0)),
            ControlWrite::new("mixer", "master", ControlValue::Number(0.5)),
        ],
    };
    assert!(mixed.advances_revision());
    let performed = RpcCommand::SetControls {
        writes: vec![ControlWrite::performed(
            "osc",
            "frequency",
            ControlValue::Number(1.0),
        )],
    };
    assert!(!performed.advances_revision());

    // Structure always authors; reads and lifecycle never do.
    assert!(RpcCommand::RemoveModule {
        id: "osc".to_string()
    }
    .advances_revision());
    assert!(RpcCommand::ReloadInvention {
        invention: Box::new(test_invention()),
        source_path: None,
        read_source: false,
        frozen: true,
        timing: Default::default(),
    }
    .advances_revision());
    assert!(!RpcCommand::ListPackages {
        query: Default::default(),
    }
    .advances_revision());
    assert!(!RpcCommand::SaveInvention {
        path: "/tmp/x.json".to_string()
    }
    .advances_revision());
    assert!(!RpcCommand::Shutdown.advances_revision());
}

#[test]
fn unconditional_requests_omit_expected_revision_on_the_wire() {
    let json = serde_json::to_value(RpcRequest::new(RpcCommand::UnloadInvention)).unwrap();
    assert!(json.get("expected_revision").is_none());

    // And a legacy request without the field parses as unconditional.
    let parsed: RpcRequest = serde_json::from_value(serde_json::json!({
        "schema_version": RPC_SCHEMA_VERSION,
        "kind": "command",
        "command": "unload_invention",
    }))
    .unwrap();
    assert_eq!(parsed.expected_revision, None);
}

#[test]
fn preconditioned_request_round_trips() {
    let request = RpcRequest::new(RpcCommand::UnloadInvention).expecting(revision("session-a", 4));
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["expected_revision"]["session_id"], "session-a");
    assert_eq!(json["expected_revision"]["revision"], 4);
    assert_eq!(serde_json::from_value::<RpcRequest>(json).unwrap(), request);
}

#[test]
fn export_request_log_is_a_read_answered_with_the_log() {
    let json = serde_json::json!({ "command": "export_request_log" });
    let command: RpcCommand = serde_json::from_value(json).unwrap();
    assert_eq!(command, RpcCommand::ExportRequestLog { delivery: None });
    assert!(!command.advances_revision());
    assert_eq!(command.replay_policy(), ReplayPolicy::Resend);

    let log = crate::RequestLog {
        requests: vec![crate::LoggedRequest {
            sample: 64,
            module_id: "osc".into(),
            key: "frequency".into(),
            value: crate::LoggedValue::Number(220.0),
            due: None,
            beat: None,
        }],
        ..Default::default()
    };
    let response = RpcResponse::ok(None, RpcResponsePayload::RequestLog { log });
    let json = serde_json::to_string(&response).unwrap();
    assert_eq!(
        serde_json::from_str::<RpcResponse>(&json).unwrap(),
        response
    );
}

#[test]
fn flush_session_is_a_fenced_read_answered_with_durability() {
    let json = serde_json::json!({ "command": "flush_session", "session_id": "s-1" });
    let command: RpcCommand = serde_json::from_value(json).unwrap();
    assert_eq!(
        command,
        RpcCommand::FlushSession {
            session_id: "s-1".into()
        }
    );
    assert!(!command.advances_revision());
    assert!(!command.requires_ticket());
    assert!(!command.replies_with_snapshot());
    assert!(command.written_controls().is_empty());
    // Safe to resend: a replacement daemon refuses the session it names.
    assert_eq!(command.replay_policy(), ReplayPolicy::Resend);
    // The session it fences on is required.
    assert!(serde_json::from_value::<RpcCommand>(
        serde_json::json!({ "command": "flush_session" })
    )
    .is_err());

    let saved = SessionDurability {
        state: SessionSaveState::Saved,
        saved_revision: Some(RuntimeRevision {
            session_id: "s-1".into(),
            revision: 7,
        }),
        behind_ms: None,
        error: None,
    };
    let response = RpcResponse::ok(None, RpcResponsePayload::SessionFlushed(saved));
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["kind"], "session_flushed");
    assert_eq!(json["state"], "saved");
    assert!(
        json.get("behind_ms").is_none(),
        "absent fields stay off the wire"
    );
    assert_eq!(
        serde_json::from_value::<RpcResponse>(json).unwrap(),
        response
    );

    let failed = RpcError::new(RpcErrorCode::SessionPersistFailed, "disk full");
    assert_eq!(
        serde_json::to_value(&failed).unwrap()["code"],
        "session_persist_failed"
    );
}

#[test]
fn runtime_status_carries_session_durability_only_when_set() {
    let mut status = crate::RuntimeStatus {
        running: true,
        paused: false,
        sample_rate: 48_000,
        module_count: 1,
        connection_count: 0,
        diagnostics: None,
        session: None,
        render: None,
    };
    // A status without it reads exactly as before.
    let json = serde_json::to_value(&status).unwrap();
    assert!(json.get("session").is_none());
    assert_eq!(
        serde_json::from_value::<crate::RuntimeStatus>(json).unwrap(),
        status
    );

    status.session = Some(SessionDurability {
        state: SessionSaveState::Failing,
        saved_revision: None,
        behind_ms: Some(1_500),
        error: Some("permission denied".into()),
    });
    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(json["session"]["state"], "failing");
    assert_eq!(json["session"]["behind_ms"], 1_500);
    assert_eq!(
        serde_json::from_value::<crate::RuntimeStatus>(json).unwrap(),
        status
    );
}

#[test]
fn a_control_write_names_its_source_and_priority_only_when_set() {
    let plain = ControlWrite::new("osc", "frequency", ControlValue::Number(330.0));
    let json = serde_json::to_value(&plain).unwrap();
    assert!(json.get("source").is_none() && json.get("priority").is_none());

    let tagged = ControlWrite {
        source: Some(RequestSource::Agent),
        priority: Some(-2),
        ..plain
    };
    let json = serde_json::to_value(&tagged).unwrap();
    assert_eq!(json["source"], "agent");
    assert_eq!(json["priority"], -2);
    let decoded: ControlWrite = serde_json::from_value(json).unwrap();
    assert_eq!(decoded, tagged);
}

#[test]
fn get_development_reads_by_path_on_the_wire_and_moves_no_revision() {
    let command = RpcCommand::GetDevelopment {
        path: vec!["voice".into(), "env".into()],
    };
    assert!(!command.advances_revision());
    let wire = serde_json::json!({ "command": "get_development", "path": ["voice", "env"] });
    assert_eq!(serde_json::to_value(&command).unwrap(), wire);
    let parsed: RpcCommand = serde_json::from_value(wire).unwrap();
    assert_eq!(parsed, command);
}

#[test]
fn get_control_and_its_answer_round_trip_and_an_older_peer_states_its_refusal() {
    let json = r#"{"command":"get_control","module_id":"mel_1","key":"cells.3"}"#;
    let command: RpcCommand = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_string(&command).unwrap(), json);
    let answer = RpcResponsePayload::Control {
        module_id: "mel_1".into(),
        key: "cells.3".into(),
        value: crate::ControlValue::String("[null]".into()),
    };
    let wire = serde_json::to_value(&answer).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({"kind":"control","module_id":"mel_1","key":"cells.3","value":"[null]"})
    );
    assert_eq!(
        serde_json::from_value::<RpcResponsePayload>(wire).unwrap(),
        answer
    );
    // A daemon that predates a command fails to decode it, and answers that
    // failure as an error naming the command, rather than going quiet.
    let known = serde_json::to_string(&RpcRequest::new(command)).unwrap();
    let unknown = known.replace("get_control", "read_everything");
    let error = serde_json::from_str::<RpcRequest>(&unknown).unwrap_err();
    assert!(error.to_string().contains("read_everything"), "{error}");
}
