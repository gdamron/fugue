use super::*;
use crate::ControlValue;

fn ticket(id: &str, issued_at: RuntimeRevision) -> MutationTicket {
    MutationTicket {
        id: id.to_string(),
        issued_at,
    }
}

fn reload() -> RpcCommand {
    RpcCommand::ReloadInvention {
        invention: Box::new(test_invention()),
        source_path: None,
        read_source: false,
        frozen: false,
        timing: Default::default(),
    }
}

fn add(id: &str) -> RpcCommand {
    RpcCommand::AddModule {
        id: id.to_string(),
        module_type: "oscillator".to_string(),
        config: serde_json::Value::Null,
    }
}

fn perform() -> RpcCommand {
    RpcCommand::SetControl {
        module_id: "osc".to_string(),
        key: "frequency".to_string(),
        value: ControlValue::Number(220.0),
        intent: ControlWriteIntent::Perform,
        source: None,
        priority: None,
        timing: Default::default(),
    }
}

/// Stands in for the daemon: admit, run (advancing the revision as a
/// committed authoring command does, whatever `response` says), record.
fn run(
    ledger: &mut MutationLedger,
    revisions: &mut RevisionTracker,
    ticket: &MutationTicket,
    command: &RpcCommand,
    response: RpcResponsePayload,
) -> Result<RpcResponsePayload, RpcError> {
    match ledger.admit(ticket, command, revisions)? {
        Admission::Replay(payload) => Ok(*payload),
        Admission::Execute(pending) => {
            revisions.advance();
            ledger.record(pending, &response, revisions.current());
            Ok(response)
        }
    }
}

fn replayed(admission: Admission) -> RpcResponsePayload {
    match admission {
        Admission::Replay(payload) => *payload,
        Admission::Execute(_) => panic!("expected a replay, the command would run"),
    }
}

fn error_code(result: Result<RpcResponsePayload, RpcError>) -> RpcErrorCode {
    result.expect_err("expected a refusal").code
}

#[test]
fn a_retry_of_a_committed_command_replays_without_running_again() {
    let mut ledger = MutationLedger::default();
    let mut revisions = RevisionTracker::new("s1");
    let t = ticket("a-1", revisions.current());

    let first = run(
        &mut ledger,
        &mut revisions,
        &t,
        &reload(),
        RpcResponsePayload::Ack,
    );
    assert_eq!(first.unwrap(), RpcResponsePayload::Ack);
    assert_eq!(revisions.current(), revision("s1", 1));

    // The response was lost; the client resends with the same ticket.
    let retry = replayed(ledger.admit(&t, &reload(), &revisions).unwrap());
    match retry {
        RpcResponsePayload::MutationCommitted {
            mutation_id,
            committed_at: committed,
        } => {
            assert_eq!(mutation_id, "a-1");
            assert_eq!(committed, revision("s1", 1));
        }
        other => panic!("expected a committed replay, got {other:?}"),
    }
    assert_eq!(ledger.len(), 1);
}

#[test]
fn a_retry_of_a_rejected_command_replays_the_rejection() {
    let mut ledger = MutationLedger::default();
    let mut revisions = RevisionTracker::new("s1");
    let t = ticket("a-1", revisions.current());
    let refusal = RpcResponsePayload::Error(RpcError::new(
        RpcErrorCode::UnknownModuleType,
        "no such module type",
    ));

    run(&mut ledger, &mut revisions, &t, &add("x"), refusal.clone()).unwrap();
    let retry = replayed(ledger.admit(&t, &add("x"), &revisions).unwrap());
    assert_eq!(retry, refusal);
}

#[test]
fn a_reused_id_with_a_different_command_is_refused() {
    let mut ledger = MutationLedger::default();
    let mut revisions = RevisionTracker::new("s1");
    let t = ticket("a-1", revisions.current());
    run(
        &mut ledger,
        &mut revisions,
        &t,
        &add("x"),
        RpcResponsePayload::Ack,
    )
    .unwrap();

    let reused = ledger.admit(&t, &add("y"), &revisions);
    assert_eq!(
        reused.expect_err("different content").code,
        RpcErrorCode::InvalidRequest
    );
}

#[test]
fn a_ticket_from_a_replaced_daemon_is_fenced_off() {
    let ledger = MutationLedger::default();
    let replacement = RevisionTracker::new("s2");
    let t = ticket("a-1", revision("s1", 0));

    let error = ledger.admit(&t, &reload(), &replacement).unwrap_err();
    assert_eq!(error.code, RpcErrorCode::RevisionConflict);
    let conflict = error.conflict.expect("structured conflict");
    assert_eq!(conflict.reason, ConflictReason::SessionReplaced);
    assert_eq!(conflict.current, revision("s2", 0));
}

#[test]
fn malformed_tickets_are_refused() {
    let ledger = MutationLedger::default();
    let revisions = RevisionTracker::new("s1");
    let refuse = |t: &MutationTicket, command: &RpcCommand| {
        ledger.admit(t, command, &revisions).unwrap_err().code
    };

    assert_eq!(
        refuse(&ticket("", revision("s1", 0)), &reload()),
        RpcErrorCode::InvalidRequest
    );
    let long = "x".repeat(MAX_MUTATION_ID_BYTES + 1);
    assert_eq!(
        refuse(&ticket(&long, revision("s1", 0)), &reload()),
        RpcErrorCode::InvalidRequest
    );
    // Issued at a revision the daemon has not reached.
    assert_eq!(
        refuse(&ticket("a-1", revision("s1", 5)), &reload()),
        RpcErrorCode::InvalidRequest
    );
    // Performance writes and reads are not ticketed.
    assert_eq!(
        refuse(&ticket("a-1", revision("s1", 0)), &perform()),
        RpcErrorCode::InvalidRequest
    );
    assert_eq!(
        refuse(
            &ticket("a-1", revision("s1", 0)),
            &RpcCommand::ListPackages {
                query: Default::default(),
            }
        ),
        RpcErrorCode::InvalidRequest
    );
}

#[test]
fn an_evicted_outcome_expires_instead_of_running_twice() {
    let mut ledger = MutationLedger::with_capacity(2);
    let mut revisions = RevisionTracker::new("s1");
    let first = ticket("a-1", revisions.current());
    run(
        &mut ledger,
        &mut revisions,
        &first,
        &add("a"),
        RpcResponsePayload::Ack,
    )
    .unwrap();
    for id in ["a-2", "a-3"] {
        let t = ticket(id, revisions.current());
        run(
            &mut ledger,
            &mut revisions,
            &t,
            &add(id),
            RpcResponsePayload::Ack,
        )
        .unwrap();
    }
    assert_eq!(ledger.len(), 2, "the ledger stays bounded");

    // "a-1" was forgotten; its retry must not run again.
    assert_eq!(
        error_code(run(
            &mut ledger,
            &mut revisions,
            &first,
            &add("a"),
            RpcResponsePayload::Ack
        )),
        RpcErrorCode::MutationExpired
    );
    assert_eq!(revisions.current(), revision("s1", 3), "nothing ran");

    // A ticket minted now is past the horizon, so it still runs.
    let fresh = ticket("a-4", revisions.current());
    assert!(matches!(
        ledger.admit(&fresh, &add("d"), &revisions).unwrap(),
        Admission::Execute(_)
    ));
}

#[test]
fn a_never_seen_ticket_after_the_horizon_runs() {
    // The original request was lost before the daemon read it; enough later
    // edits ran to evict older outcomes, but not any issued after this ticket.
    let mut ledger = MutationLedger::with_capacity(1);
    let mut revisions = RevisionTracker::new("s1");
    let old = ticket("other-1", revisions.current());
    run(
        &mut ledger,
        &mut revisions,
        &old,
        &add("a"),
        RpcResponsePayload::Ack,
    )
    .unwrap();
    let lost = ticket("mine-1", revisions.current());
    let later = ticket("other-2", revisions.current());
    run(
        &mut ledger,
        &mut revisions,
        &later,
        &add("b"),
        RpcResponsePayload::Ack,
    )
    .unwrap();

    // Horizon is revision 0 ("other-1" ran there); "mine-1" was issued at 1.
    assert!(matches!(
        ledger.admit(&lost, &reload(), &revisions).unwrap(),
        Admission::Execute(_)
    ));
}

#[test]
fn refusals_that_changed_nothing_do_not_expire_fresh_tickets() {
    // A host that leaves the revision alone for refusals that changed nothing.
    // Evicting those must not move the horizon up to the current revision, or
    // every ticket minted there would be refused as expired.
    let mut ledger = MutationLedger::with_capacity(2);
    let mut revisions = RevisionTracker::new("s1");
    let committed = ticket("c-1", revisions.current());
    run(
        &mut ledger,
        &mut revisions,
        &committed,
        &add("a"),
        RpcResponsePayload::Ack,
    )
    .unwrap();
    for id in ["r-1", "r-2", "r-3"] {
        let t = ticket(id, revisions.current());
        let Admission::Execute(pending) = ledger.admit(&t, &add(id), &revisions).unwrap() else {
            panic!("a new ticket should run");
        };
        let refusal = RpcResponsePayload::Error(RpcError::new(
            RpcErrorCode::UnknownModuleType,
            "no such module type",
        ));
        ledger.record(pending, &refusal, revisions.current());
    }

    // The committed edit was forgotten and still expires rather than rerun.
    assert_eq!(
        error_code(run(
            &mut ledger,
            &mut revisions,
            &committed,
            &add("a"),
            RpcResponsePayload::Ack
        )),
        RpcErrorCode::MutationExpired
    );
    // A ticket minted at the current revision still runs.
    let fresh = ticket("f-1", revisions.current());
    assert!(matches!(
        ledger.admit(&fresh, &add("f"), &revisions).unwrap(),
        Admission::Execute(_)
    ));
}

#[test]
fn recorded_rejections_are_bounded() {
    let mut ledger = MutationLedger::default();
    let mut revisions = RevisionTracker::new("s1");
    let t = ticket("a-1", revisions.current());
    let long = RpcResponsePayload::Error(RpcError::new(
        RpcErrorCode::ModuleBuildFailed,
        "é".repeat(MAX_RECORDED_MESSAGE_BYTES),
    ));
    run(&mut ledger, &mut revisions, &t, &add("x"), long).unwrap();

    match replayed(ledger.admit(&t, &add("x"), &revisions).unwrap()) {
        RpcResponsePayload::Error(error) => {
            assert_eq!(error.code, RpcErrorCode::ModuleBuildFailed);
            assert!(error.message.len() <= MAX_RECORDED_MESSAGE_BYTES);
        }
        other => panic!("expected a rejected replay, got {other:?}"),
    }
}

#[test]
fn replay_policy_separates_reads_authoring_and_gestures() {
    use ReplayPolicy::*;
    let command = |c: RpcCommand| RpcRequestPayload::Command(c).replay_policy();

    assert_eq!(RpcRequestPayload::GetSnapshot.replay_policy(), Resend);
    assert_eq!(RpcRequestPayload::Hello.replay_policy(), Resend);
    assert_eq!(
        command(RpcCommand::ListPackages {
            query: Default::default(),
        }),
        Resend
    );
    assert_eq!(
        command(RpcCommand::SaveInvention {
            path: "/tmp/x.json".into()
        }),
        Resend
    );

    assert_eq!(command(reload()), ResendWithTicket);
    assert_eq!(command(add("x")), ResendWithTicket);
    assert_eq!(
        command(RpcCommand::SetControl {
            module_id: "osc".into(),
            key: "frequency".into(),
            value: ControlValue::Number(1.0),
            intent: ControlWriteIntent::Author,
            source: None,
            priority: None,
            timing: Default::default(),
        }),
        ResendWithTicket
    );

    assert_eq!(command(perform()), Never);
    assert_eq!(
        command(RpcCommand::SetControls {
            writes: vec![ControlWrite::performed(
                "osc",
                "gate",
                ControlValue::Bool(true)
            )],
        }),
        Never
    );
    assert_eq!(command(RpcCommand::Shutdown), Never);
    assert_eq!(
        RpcRequestPayload::Subscribe { topics: Vec::new() }.replay_policy(),
        Never
    );
}

#[test]
fn tickets_travel_on_the_wire_only_when_present() {
    let plain = serde_json::to_value(RpcRequest::new(reload())).unwrap();
    assert!(plain.get("mutation").is_none());

    let request = RpcRequest::new(reload()).with_mutation(ticket("a-1", revision("s1", 3)));
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["mutation"]["id"], "a-1");
    assert_eq!(json["mutation"]["issued_at"]["revision"], 3);
    let parsed: RpcRequest = serde_json::from_value(json).unwrap();
    assert_eq!(parsed, request);
}

#[test]
fn committed_replays_are_compact_on_the_wire() {
    let response = RpcResponse::ok(
        Some("7".into()),
        RpcResponsePayload::MutationCommitted {
            mutation_id: "a-1".into(),
            committed_at: revision("s1", 4),
        },
    );
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["kind"], "mutation_committed");
    assert_eq!(json["mutation_id"], "a-1");
    assert_eq!(json["committed_at"]["revision"], 4);
    let parsed: RpcResponse = serde_json::from_value(json).unwrap();
    assert_eq!(parsed, response);
}

/// An authored write of `perform()`'s control, at a sample.
fn author() -> RpcCommand {
    let mut command = perform();
    if let RpcCommand::SetControl { intent, timing, .. } = &mut command {
        *intent = ControlWriteIntent::Author;
        timing.when = Some(ControlWhen::AtSample { sample: 48_000 });
    }
    command
}

/// A receipt for `author()`, its write `state` as it replied, naming its
/// request when it was submitted as one.
fn receipt(state: ControlRequestState, requested: bool) -> RpcResponsePayload {
    let control = AppliedControl {
        request: requested.then(|| "s1.1.7".to_string()),
        state: Some(state),
        requested: Some(ControlValue::Number(220.0)),
        clamped: false,
        landing: Some(RequestLanding {
            sample: Some(48_000),
            ..RequestLanding::default()
        }),
        ..AppliedControl::read_back("osc", "frequency", None)
    };
    RpcResponsePayload::Receipt(MutationReceipt {
        status: crate::RuntimeStatus {
            running: true,
            paused: false,
            sample_rate: 48_000,
            module_count: 1,
            connection_count: 0,
            diagnostics: None,
            session: None,
            render: None,
        },
        controls: vec![control],
        warnings: Vec::new(),
    })
}

#[test]
fn a_retry_of_a_requested_write_replays_its_receipt() {
    // Its request, what became of it by the reply and where it lands are
    // what re-reading state cannot tell; one applied as it was made names
    // no request and replays compactly, as any commit does.
    use ControlRequestState::*;
    for (state, requested) in [
        (Pending, true),
        (Expired, true),
        (Applied, true),
        (Applied, false),
    ] {
        let mut ledger = MutationLedger::default();
        let mut revisions = RevisionTracker::new("s1");
        let t = ticket("w-1", revisions.current());
        let original = receipt(state, requested);
        run(&mut ledger, &mut revisions, &t, &author(), original.clone()).unwrap();
        let retry = replayed(ledger.admit(&t, &author(), &revisions).unwrap());
        if requested {
            assert_eq!(retry, original, "{state:?}");
        } else {
            let compact = matches!(retry, RpcResponsePayload::MutationCommitted { .. });
            assert!(compact, "{retry:?}");
        }
    }
}
