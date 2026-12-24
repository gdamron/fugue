//! Control writes that tell their caller what became of each: applied
//! within a few device blocks, pending past them and announced naming
//! their request once applied, never announced when a later write at the
//! same sample replaced them.

use super::*;
use crate::invention::manual_backend::{start_manual, ManualBackend, Pump};
use crate::invention::publish::Progress;
use crate::invention::runtime::acks::ack_wait;
use crate::modules::dac::BlockRenderFn;
use crate::modules::{AudioBackend, AudioDiagnosticsSnapshot};
use crate::rpc::{ControlRequestState, ControlTiming, ControlWhen, RequestSource};
use crate::{ControlWrite, ControlWriteIntent, RpcEventPayload};
use std::sync::Arc;
use std::time::Instant;

const DOCUMENT: &str = r#"{
    "version": "1.0.0",
    "modules": [
        { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
        { "id": "dac", "type": "dac" }
    ],
    "connections": [
        { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

fn runtime() -> InventionRuntime {
    let invention = Invention::from_json(DOCUMENT).unwrap();
    InventionBuilder::new(48_000).build(invention).unwrap().0
}

pub(super) fn frequency(value: f32, source: RequestSource) -> ControlWrite {
    ControlWrite {
        intent: ControlWriteIntent::Perform,
        source: Some(source),
        ..ControlWrite::new("osc", "frequency", value.into())
    }
}

/// Each `ControlChanged` announced, with the request it names.
fn announced(sink: &RecordingSink) -> Vec<(ControlValue, Option<String>)> {
    let events = sink.events.lock().unwrap();
    (events.iter())
        .filter_map(|event| match event {
            RpcEventPayload::ControlChanged { value, request, .. } => {
                Some((value.clone(), request.clone()))
            }
            _ => None,
        })
        .collect()
}

pub(super) fn on_manual() -> (RunningInvention, Pump, Arc<RecordingSink>) {
    let (running, pump) = start_manual(runtime());
    let sink = Arc::new(RecordingSink::default());
    running.set_event_sink(sink.clone());
    (running, pump, sink)
}

/// A [`ManualBackend`] that reports itself a device playing: its last block
/// never grows old, so whether a reply waits on it is not up to the clock.
struct PlayingBackend {
    manual: ManualBackend,
    diagnostics: Arc<AudioDiagnostics>,
}

impl AudioBackend for PlayingBackend {
    fn sample_rate(&self) -> u32 {
        self.manual.sample_rate()
    }

    fn start(&mut self, render: BlockRenderFn) -> Result<(), Box<dyn std::error::Error>> {
        self.manual.start(render)
    }

    fn stop(&mut self) {
        self.manual.stop();
    }

    fn diagnostics(&self) -> Option<Arc<AudioDiagnostics>> {
        Some(Arc::clone(&self.diagnostics))
    }
}

#[test]
fn a_reply_waits_for_a_playing_device_to_take_its_write() {
    let pump = Pump::default();
    let diagnostics = AudioDiagnostics::new();
    // An hour ahead, so it reads as just played throughout.
    diagnostics.record_callback_at(Instant::now() + Duration::from_secs(3600));
    let backend = PlayingBackend {
        manual: pump.backend(),
        diagnostics: Arc::new(diagnostics),
    };
    let running = runtime().start_with_backend(backend).unwrap();
    let sink = Arc::new(RecordingSink::default());
    running.set_event_sink(sink.clone());

    // The device plays a block while the reply waits, and the wait ends.
    let mut pauses = 0;
    let writes = [frequency(330.0, RequestSource::Agent)];
    let acks = running.write_controls_pausing(&writes, || {
        pauses += 1;
        pump.block();
    });

    assert_eq!(pauses, 1);
    assert!(acks.error.is_none());
    let [ack] = &acks.controls[..] else {
        panic!("one write, one ack: {:?}", acks.controls);
    };
    assert_eq!(ack.state, Some(ControlRequestState::Applied));
    assert_eq!(ack.value, Some(330.0.into()));
    assert_eq!(ack.requested, Some(330.0.into()));
    assert!(ack.request.is_some());
    assert_eq!(announced(&sink), [(330.0.into(), ack.request.clone())]);
}

#[test]
fn a_reply_waits_four_blocks_of_a_device_that_plays_within_bounds() {
    let waits = |last_callback_age_ms: Option<f64>, buffer_period_ms: f64| {
        let device = AudioDiagnosticsSnapshot {
            last_callback_age_ms,
            buffer_period_ms,
            ..AudioDiagnostics::new().snapshot()
        };
        ack_wait(Some(&device)).as_millis()
    };
    assert!(ack_wait(None).is_zero(), "no device");
    assert_eq!(waits(None, 10.0), 0, "no block asked for yet");
    assert_eq!(waits(Some(200.0), 10.0), 0, "stalled");
    assert_eq!(waits(Some(199.0), 10.0), 40);
    assert_eq!(waits(Some(1.0), 25.0), 100);
    assert_eq!(waits(Some(1.0), 1.0), 20, "at least");
    assert_eq!(waits(Some(1.0), 85.0), 200, "at most");
}

#[test]
fn a_write_no_device_has_taken_is_pending_and_announced_once_applied() {
    let (running, pump, sink) = on_manual();

    // No device plays on its own, so the reply does not wait.
    let acks = running.write_controls(&[frequency(330.0, RequestSource::User)]);
    let [ack] = &acks.controls[..] else {
        panic!("one write, one ack: {:?}", acks.controls);
    };
    assert_eq!(ack.state, Some(ControlRequestState::Pending));
    assert_eq!(ack.value, None);
    assert_eq!(ack.requested, Some(330.0.into()));
    assert!(announced(&sink).is_empty());

    pump.block();
    running.announce_applied();
    assert_eq!(announced(&sink), [(330.0.into(), ack.request.clone())]);
    // Announced once.
    running.announce_applied();
    assert_eq!(announced(&sink).len(), 1);
    // Its reply sent, nothing holds its outcome.
    assert_eq!(running.live.held(), 0);
}

#[test]
fn a_pending_write_a_later_one_replaces_at_its_sample_is_never_announced() {
    let (running, pump, sink) = on_manual();

    let acks = running.write_controls(&[
        frequency(330.0, RequestSource::User),
        frequency(440.0, RequestSource::Agent),
    ]);
    let states: Vec<_> = acks.controls.iter().map(|ack| ack.state).collect();
    assert_eq!(states, [Some(ControlRequestState::Pending); 2]);

    pump.block();
    running.announce_applied();
    // A user's and an agent's rank alike, so the later wins.
    assert_eq!(
        running.get_control("osc", "frequency").unwrap(),
        440.0.into()
    );
    let second = acks.controls[1].request.clone();
    assert_eq!(announced(&sink), [(440.0.into(), second)]);
}

#[test]
fn a_batch_with_a_write_the_rule_refuses_writes_nothing() {
    let (running, pump, _sink) = on_manual();

    let acks = running.write_controls(&[
        frequency(330.0, RequestSource::User),
        ControlWrite::new("gone", "frequency", 440.0.into()),
        frequency(550.0, RequestSource::User),
    ]);

    let error = acks.error.expect("refused");
    assert_eq!(error.code, crate::rpc::RpcErrorCode::InvalidControlWrite);
    let write = error.write.expect("names the write");
    assert_eq!((write.index, write.module_id.as_str()), (1, "gone"));
    assert_eq!(write.reason, crate::rpc::ControlWriteReason::UnknownModule);
    assert!(acks.controls.is_empty());
    pump.block();
    assert_eq!(
        running.get_control("osc", "frequency").unwrap(),
        220.0.into()
    );
}

#[test]
fn a_schedule_travelling_in_a_publication_is_pending_until_it_installs() {
    let document = r#"{
        "version": "1.0.0",
        "modules": [
            { "id": "clock", "type": "clock", "config": { "bpm": 97.0 } },
            { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
            { "id": "sched", "type": "control_scheduler", "config": { "schedule": [
                { "at_step": 2, "module": "osc", "control": "frequency", "value": 330.0 }
            ] } },
            { "id": "dac", "type": "dac" }
        ],
        "connections": [
            { "from": "clock", "from_port": "beat", "to": "sched", "to_port": "clock" },
            { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
        ]
    }"#;
    let invention = Invention::from_json(document).unwrap();
    let runtime = InventionBuilder::new(48_000).build(invention).unwrap().0;
    let (running, pump) = start_manual(runtime);
    let generation = running.live.generation();

    // Retargeted onto the clock's tempo, it is recompiled and published.
    let tempo = r#"[{ "at_step": 2, "module": "clock", "control": "bpm", "value": 211.0 }]"#;
    let acks = running.write_controls(&[ControlWrite::new("sched", "schedule", tempo.into())]);

    assert_eq!(running.live.generation(), generation + 1);
    let [ack] = &acks.controls[..] else {
        panic!("one write, one ack: {:?}", acks.controls);
    };
    assert_eq!(ack.state, Some(ControlRequestState::Pending));
    assert_eq!(ack.request, None);
    pump.block();
    assert!(running.live.installed(generation + 1));
}

#[test]
fn a_write_applied_before_an_edit_batch_is_announced_before_the_batchs() {
    let (mut running, pump, sink) = on_manual();
    let acks = running.write_controls(&[frequency(330.0, RequestSource::User)]);
    // Applied, and not yet announced, as the batch commits.
    pump.block();

    let edit = crate::rpc::StructuralEdit::SetControl {
        module_id: "osc".into(),
        key: "frequency".into(),
        value: 440.0.into(),
    };
    running.apply_edits(&[edit]).expect("the batch commits");

    let first = acks.controls[0].request.clone();
    assert_eq!(
        announced(&sink),
        [(330.0.into(), first), (440.0.into(), None)]
    );
}

#[test]
fn a_batch_wider_than_the_shared_outcomes_says_what_became_of_each() {
    // Each write settles before the next is made, all at one sample, so
    // the first, ranked highest, holds the control against the rest: made
    // now, or timed to a sample passed already.
    for when in [None, Some(ControlWhen::AtSample { sample: 0 })] {
        let backend = crate::modules::NullBackend::new(48_000);
        let running = runtime().start_with_backend(backend).unwrap();
        let timing = ControlTiming { when, ttl_ms: None };
        let write = |value: f32| ControlWrite {
            timing: timing.clone(),
            ..frequency(value, RequestSource::User)
        };
        let ranked = ControlWrite {
            priority: Some(1),
            ..write(330.0)
        };
        let wider = crate::invention::publish::OUTCOME_QUEUE_CAPACITY + 1;
        let rest = (0..wider).map(|step| write(400.0 + step as f32));
        let writes: Vec<_> = std::iter::once(ranked).chain(rest).collect();

        let acks = running.write_controls(&writes);

        assert!(acks.error.is_none());
        assert_eq!(acks.controls[0].state, Some(ControlRequestState::Applied));
        let lost = (acks.controls[1..].iter())
            .filter(|ack| ack.state != Some(ControlRequestState::Applied));
        assert_eq!(lost.count(), wider, "none of the rest applied: {timing:?}");
        assert_eq!(
            running.get_control("osc", "frequency").unwrap(),
            330.0.into()
        );
        running.stop();
    }
}

/// Queues an edit adding an lfo and retuning osc, landing 256 samples on.
pub(super) fn retune_waiting(running: &mut RunningInvention) {
    let lfo = crate::rpc::StructuralEdit::AddModule {
        name: None,
        id: "lfo".into(),
        module_type: "oscillator".into(),
        config: serde_json::json!({ "frequency": 3.0 }),
    };
    let retune = crate::rpc::StructuralEdit::SetControl {
        module_id: "osc".into(),
        key: "frequency".into(),
        value: 550.0.into(),
    };
    let when = crate::rpc::EditWhen::AfterSamples { samples: 256 };
    (running.apply_edits_at(&[lfo, retune], &when, None)).expect("the edit is queued");
}

/// `written`'s request id.
fn request_id(written: &Option<String>) -> crate::control_request::RequestId {
    crate::control_request::RequestId(written.as_deref().unwrap().parse().unwrap())
}

/// osc's frequency as the document records it.
fn recorded(running: &RunningInvention) -> Option<f64> {
    let document = running.document().unwrap();
    let osc = document.modules.iter().find(|module| module.id == "osc");
    osc.unwrap().config["frequency"].as_f64()
}

#[test]
fn a_write_kept_over_a_timed_edit_is_announced_as_it_applies_and_plays_on_past_it() {
    let (mut running, pump, sink) = on_manual();
    retune_waiting(&mut running);
    let authored = ControlWrite::new("osc", "frequency", 330.0.into());
    let acks = running.write_controls(&[authored]);
    let written = acks.controls[0].request.clone();

    pump.block();
    running.announce_applied();
    assert!(matches!(
        running.live.progress(request_id(&written)),
        Progress::Settled(crate::control_request::Outcome::Applied { .. })
    ));
    assert_eq!(announced(&sink), [(330.0.into(), written.clone())]);

    // The edit lands, its retune followed by the kept write's copy.
    pump.render(8);
    running.live.adopt_landed();
    running.announce_applied();
    assert_eq!(
        running.get_control("osc", "frequency").unwrap(),
        330.0.into()
    );
    assert_eq!(recorded(&running), Some(330.0));
    // Announced once, as the write applied; its copy is the edit's.
    assert_eq!(announced(&sink), [(330.0.into(), written)]);
}

/// A kept write a gesture replaces at its exact sample is superseded, as
/// its reply says, and its copy, which waits on it applying, breaks: as
/// the edit lands its own value plays and is recorded, as it would were
/// nothing kept. Nothing more is announced.
#[test]
fn a_kept_write_replaced_at_its_sample_is_superseded_and_not_reasserted() {
    let (mut running, pump, sink) = on_manual();
    retune_waiting(&mut running);
    let authored = ControlWrite::new("osc", "frequency", 330.0.into());
    let acks = running.write_controls(&[authored, frequency(440.0, RequestSource::User)]);
    let (written, gesture) = (
        acks.controls[0].request.clone(),
        acks.controls[1].request.clone(),
    );

    pump.block();
    running.announce_applied();
    let superseded = Progress::Settled(crate::control_request::Outcome::Superseded);
    assert_eq!(running.live.progress(request_id(&written)), superseded);
    assert_eq!(announced(&sink), [(440.0.into(), gesture.clone())]);

    pump.render(8);
    running.live.adopt_landed();
    running.announce_applied();
    assert_eq!(
        running.get_control("osc", "frequency").unwrap(),
        550.0.into()
    );
    assert_eq!(recorded(&running), Some(550.0));
    assert_eq!(announced(&sink), [(440.0.into(), gesture)]);
}

#[test]
fn a_kept_writes_copy_holds_no_outcome_once_its_reply_is_sent() {
    let (mut running, pump, _sink) = on_manual();
    retune_waiting(&mut running);
    let authored = ControlWrite::new("osc", "frequency", 330.0.into());
    running.write_controls(&[authored]);

    // Its copy, unawaited, settles as the edit lands, long after the reply.
    pump.render(8);
    running.announce_applied();
    assert_eq!(running.live.held(), 0);
}

#[test]
fn an_authored_write_pending_at_its_reply_moves_the_authored_epoch_once_it_applies() {
    let (running, pump, _sink) = on_manual();
    let epoch = running.authored_epoch();
    let authored = ControlWrite::new("osc", "frequency", 330.0.into());
    let acks = running.write_controls(&[authored]);
    assert_eq!(acks.controls[0].state, Some(ControlRequestState::Pending));
    assert_eq!(running.authored_epoch(), epoch);

    pump.block();
    assert_eq!(running.authored_epoch(), epoch + 1);
    pump.render(4);
    assert_eq!(running.authored_epoch(), epoch + 1);
    // A performed write is never recorded.
    running.write_controls(&[frequency(440.0, RequestSource::User)]);
    pump.render(2);
    assert_eq!(running.authored_epoch(), epoch + 1);
}

/// A document read with its epoch holds every write the epoch counts: the
/// one applied since the last read is recorded and counted together.
#[test]
fn a_document_read_with_its_epoch_holds_every_write_counted() {
    let (running, pump, _sink) = on_manual();
    let frequency_in = |document: Option<Invention>| {
        let document = document.unwrap();
        let osc = document.modules.iter().find(|spec| spec.id == "osc");
        osc.unwrap().config["frequency"].as_f64()
    };
    let (document, epoch) = running.document_with_epoch();
    assert_eq!(frequency_in(document), Some(220.0));

    let authored = ControlWrite::new("osc", "frequency", 330.0.into());
    running.write_controls(&[authored]);
    let (document, unmoved) = running.document_with_epoch();
    assert_eq!((frequency_in(document), unmoved), (Some(220.0), epoch));

    // Applied, and recorded only as the read takes it up.
    pump.block();
    let (document, moved) = running.document_with_epoch();
    assert_eq!((frequency_in(document), moved), (Some(330.0), epoch + 1));
}
