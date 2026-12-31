use std::time::Duration;

use super::*;
use crate::alloc_counter::allocator_events;
use crate::control_request::When;
use crate::invention::graph::MasterObservers;
use crate::invention::runtime::module_ports;
use crate::invention::state::{RuntimeConnectionInfo, RuntimeModuleInfo};
use crate::{Invention, InventionBuilder};

mod alloc;
mod asset_payloads;
mod authored_records;
mod carry;
mod carry_cost;
mod catalog;
mod catalog_choices;
mod catalog_configs;
mod catalog_inner_keep;
mod catalog_inner_keep_voiced;
mod catalog_string_voices;
mod catalog_voice_count;
mod catalog_voice_shrink;
mod catalog_voices;
mod chords_shrunk;
mod clock_steps;
mod declared;
mod declared_routes;
mod development_timed;
mod drops;
mod events_across_edits;
mod front_door_sources;
mod held_locks;
mod held_requests;
mod inputs;
mod instrument_note_off_room;
mod instrument_release;
mod lost_outcomes;
mod melody;
mod mixer;
mod module_writes;
mod null_backend;
mod one_setter;
mod orchestration;
mod overtaken_builds;
mod payload_controls;
mod payload_edits;
mod payload_tiers;
pub(crate) mod probe;
mod request_beat_grids;
mod request_beats;
mod request_conditions;
mod request_intake;
mod request_log;
mod request_order;
mod request_payloads;
mod request_races;
mod request_ramps;
mod request_tables;
mod request_tiers;
mod request_timing;
mod request_watch;
mod requests;
mod reserved_front_doors;
mod reserved_waits;
mod rig;
mod same_instant_swaps;
mod sample_instrument;
mod sample_kit;
mod sample_player;
mod schedule_payload;
mod schedule_rebind;
mod schedule_retarget;
mod scheduler_beats;
mod scheduler_edges;
mod shrink_cost;
mod split_callback_budget;
mod staged_writes;
mod step_pattern;
mod table_ramp_room;
mod taps;
mod timed_chain;
mod timed_edits;
mod timed_keep;
mod timed_ledger;
mod timed_publisher;
mod timed_rebind;
mod timed_status;
mod timed_swap;
mod timed_writes;
mod timelines;
mod unwind;
mod values_across_edits;
mod voice_count_held;
#[cfg(all(feature = "plugins", not(target_arch = "wasm32")))]
mod wasm_failure;
mod writes;

thread_local! {
    /// Run on the committing thread as a commit releases the publisher.
    static AFTER_COMMIT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `hook` as the next commit on this thread releases the publisher,
/// before its caller makes the commit's control writes.
pub(crate) fn on_commit(hook: impl FnOnce() + 'static) {
    AFTER_COMMIT.set(Some(Box::new(hook)));
}

pub(super) fn after_commit() {
    if let Some(hook) = AFTER_COMMIT.take() {
        hook();
    }
}

thread_local! {
    /// Run on a thread about to take its turn as an authored writer.
    static AT_TURN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    /// Run on a thread that has just taken its turn as an authored writer.
    static TURN_TAKEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `hook` as this thread is next about to take its turn as an authored
/// writer (see [`LiveGraph::authoring`]).
pub(crate) fn on_turn(hook: impl FnOnce() + 'static) {
    AT_TURN.set(Some(Box::new(hook)));
}

pub(super) fn at_turn() {
    if let Some(hook) = AT_TURN.take() {
        hook();
    }
}

/// Runs `hook` once this thread has next taken its turn as an authored
/// writer, before it makes its write.
fn on_turn_taken(hook: impl FnOnce() + 'static) {
    TURN_TAKEN.set(Some(Box::new(hook)));
}

pub(super) fn turn_taken() {
    if let Some(hook) = TURN_TAKEN.take() {
        hook();
    }
}

/// Whether an authored writer, or a commit, holds its turn on `live`.
pub(crate) fn turn_is_held(live: &LiveGraph) -> bool {
    let turn = live.authoring.try_lock();
    matches!(turn, Err(std::sync::TryLockError::WouldBlock))
}

use probe::{DropProbeFactory, DROP_PROBE};
use rig::{
    audio_block, level_wav, read, recorded_document, schedule, write, Rig, BASE, SAMPLE_RATE,
};

/// Queues `prepared` under `publisher` to land `when`, refused once `ttl`
/// samples pass, recording nothing of its own as it is adopted.
#[allow(clippy::result_large_err)] // as `Publisher::publish_timed`
fn queue_retaining_nothing(
    publisher: &mut Publisher,
    live: &LiveGraph,
    prepared: PreparedChange,
    when: When,
    ttl: Option<u64>,
) -> Result<RequestId, Refused> {
    let retain = Box::new(|_: &mut RuntimeState| {});
    publisher.publish_timed(prepared, when, ttl, retain, live.port(), |_| Ok(()))
}

/// Everything a refused or failed change must leave as it was.
#[allow(clippy::type_complexity)]
fn snapshot(
    rig: &Rig,
) -> (
    IndexMap<String, RuntimeModuleInfo>,
    Vec<RuntimeConnectionInfo>,
    Option<crate::Invention>,
    Vec<String>,
    Vec<String>,
    (u64, u64),
) {
    let state = rig.live.state.lock().unwrap();
    (
        state.modules.clone(),
        state.connections.clone(),
        state.document.clone(),
        rig.live
            .control_surfaces
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect(),
        rig.live
            .module_ports
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect(),
        rig.generation_and_applied(),
    )
}

#[test]
fn a_multi_edit_change_reaches_the_audio_thread_as_one_publication() {
    let mut rig = Rig::new(BASE);
    rig.render(1);
    let before = rig.generation_and_applied();
    let prepared = rig.mixed_change();
    rig.live.commit(prepared).unwrap();
    assert_eq!(rig.generation_and_applied(), (before.0 + 1, before.1));

    rig.render(1);
    assert_eq!(rig.generation_and_applied(), (before.0 + 1, before.1 + 1));
    // The whole change landed in that one block.
    assert_eq!(rig.module_ids(), ["osc1", "dac", "osc3"]);
    let routes_into = |id: &str| {
        let idx = rig.graph.modules.get_index_of(id).unwrap();
        rig.graph.topology.compiled_routes[idx].len()
    };
    assert_eq!(routes_into("dac"), 1);
    assert_eq!(routes_into("osc1"), 1);
}

#[test]
fn untouched_modules_keep_their_phase_across_a_publication() {
    let mut edited = Rig::new(BASE);
    let mut untouched = Rig::new(BASE);
    assert_eq!(edited.render(5), untouched.render(5));

    // Add an unconnected module: every audible module survives the swap.
    let lfo = edited.build("lfo", "oscillator", serde_json::json!({ "frequency": 2.0 }));
    edited
        .live
        .edit(|change| {
            change.upsert("lfo", lfo);
            Ok(())
        })
        .unwrap();

    // Same output sample for sample as a rig that never published: no
    // survivor was reset by the install.
    assert_eq!(edited.render(20), untouched.render(20));
    assert_eq!(edited.generation_and_applied(), (1, 1));
}

#[test]
fn a_change_prepared_before_another_publication_is_refused() {
    let mut rig = Rig::new(BASE);
    let mut stale = rig.live.begin();
    stale.upsert(
        "osc3",
        rig.build("osc3", "oscillator", serde_json::json!({})),
    );
    stale.remove("osc2");
    stale
        .connect(edge("osc3", "audio", "dac", "audio"))
        .unwrap();
    let stale = stale.prepare().unwrap();

    // Another writer publishes first.
    rig.live
        .add_module(SAMPLE_RATE, "osc4", "oscillator", &serde_json::json!({}))
        .unwrap();
    rig.render(1);
    let before = snapshot(&rig);

    let refused = rig.live.commit(stale);
    assert!(matches!(refused, Err(GraphCommandError::TopologyMoved)));
    rig.render(1);
    assert_eq!(snapshot(&rig), before);
    assert_eq!(rig.module_ids(), ["osc1", "osc2", "dac", "osc4"]);
    let mirror: Vec<String> = {
        let publisher = rig.live.publisher().lock().unwrap();
        publisher.mirror().modules.keys().cloned().collect()
    };
    assert_eq!(mirror, ["osc1", "osc2", "dac", "osc4"]);
}

#[test]
fn an_empty_change_prepared_before_another_publication_is_refused() {
    let rig = Rig::new(BASE);
    let stale = rig.live.begin().prepare().unwrap();
    assert!(stale.is_empty());
    rig.live.remove_module("osc2").unwrap();

    // The caller planned against a topology that has moved: an empty plan
    // is no more current than any other.
    assert!(matches!(
        rig.live.commit(stale),
        Err(GraphCommandError::TopologyMoved)
    ));
}

#[test]
fn concurrent_writers_all_land() {
    let mut rig = Rig::new(BASE);
    // As a runtime does: without a reclaimer thread, writers outpacing the
    // blocks would be refused (`QueueFull`) until a block catches up.
    rig.live.start_reclaimer().expect("a reclaimer thread");
    let writers: Vec<_> = (0..4)
        .map(|writer| {
            let live = rig.live.clone();
            std::thread::spawn(move || {
                for n in 0..5 {
                    let id = format!("w{writer}_{n}");
                    live.add_module(SAMPLE_RATE, &id, "oscillator", &serde_json::json!({}))
                        .unwrap();
                    live.connect(edge(&id, "audio", "dac", "audio")).unwrap();
                }
            })
        })
        .collect();
    while writers.iter().any(|writer| !writer.is_finished()) {
        rig.render(1);
    }
    for writer in writers {
        writer.join().unwrap();
    }
    // Edits queue rather than fold, and a block installs a bounded number,
    // so the ones still queued take a few more blocks.
    let (generation, _) = rig.generation_and_applied();
    let caught_up = (0..generation).any(|_| {
        rig.live.reclaim();
        rig.render(1);
        rig.generation_and_applied().1 == generation
    });
    assert!(caught_up, "each block installs an edit");

    assert_eq!(rig.graph.modules.len(), 23);
    let dac = rig.graph.modules.get_index_of("dac").unwrap();
    assert_eq!(rig.graph.topology.compiled_routes[dac].len(), 22);
    let publisher = rig.live.publisher().lock().unwrap();
    assert_eq!(publisher.mirror().modules.len(), 23);
    assert_eq!(rig.live.state.lock().unwrap().connections.len(), 22);
    assert_eq!(rig.live.module_ports.lock().unwrap().len(), 23);
}

#[test]
fn failed_preparation_leaves_everything_unchanged() {
    let mut rig = Rig::new(BASE);
    rig.render(1);
    let before = snapshot(&rig);

    let unknown = rig
        .live
        .add_module(SAMPLE_RATE, "x", "no_such_type", &serde_json::json!({}));
    assert!(matches!(
        unknown,
        Err(GraphCommandError::UnknownModuleType(_))
    ));
    let bad_config = rig.live.add_module(
        SAMPLE_RATE,
        "x",
        "lfo",
        &serde_json::json!({ "waveform": "bogus" }),
    );
    assert!(matches!(
        bad_config,
        Err(GraphCommandError::ModuleBuildFailed(_))
    ));
    let unresolved = rig.live.add_module(
        SAMPLE_RATE,
        "sched",
        "control_scheduler",
        &serde_json::json!({
            "schedule": [{ "at_step": 0, "module": "missing", "control": "frequency", "value": 1.0 }]
        }),
    );
    assert!(matches!(
        unresolved,
        Err(GraphCommandError::ModuleBuildFailed(_))
    ));
    let bad_port = rig.live.connect(edge("osc1", "nope", "dac", "audio"));
    assert!(matches!(bad_port, Err(GraphCommandError::InvalidPort(_))));
    let no_module = rig.live.connect(edge("ghost", "audio", "dac", "audio"));
    assert!(matches!(
        no_module,
        Err(GraphCommandError::UnknownModule(_))
    ));

    rig.render(1);
    assert_eq!(snapshot(&rig), before);
    assert_eq!(rig.module_ids(), ["osc1", "osc2", "dac"]);
}

#[test]
fn a_change_that_edits_nothing_publishes_nothing() {
    let mut rig = Rig::new(BASE);
    rig.live.remove_module("missing").unwrap();
    rig.live
        .disconnect(edge("osc1", "audio", "osc2", "frequency_mod"))
        .unwrap();
    let prepared = rig.live.begin().prepare().unwrap();
    assert!(prepared.is_empty());
    rig.live.commit(prepared).unwrap();
    rig.render(1);
    assert_eq!(rig.generation_and_applied(), (0, 0));
}

#[test]
fn a_swap_keeps_compatible_connections_only_when_asked() {
    let mut rig = Rig::new(BASE);
    let routes_into_dac = |rig: &Rig| {
        let dac = rig.graph.modules.get_index_of("dac").unwrap();
        rig.graph.topology.compiled_routes[dac].len()
    };
    let swap = |rig: &Rig, preserve| {
        rig.live
            .swap_module(
                SAMPLE_RATE,
                "osc1",
                "oscillator",
                &serde_json::json!({ "waveform": "square" }),
                preserve,
            )
            .unwrap()
    };
    let committed = swap(&rig, true);
    assert_eq!(committed.stopped, ["osc1"]);
    rig.render(1);
    assert_eq!(routes_into_dac(&rig), 2);

    swap(&rig, false);
    rig.render(1);
    assert_eq!(routes_into_dac(&rig), 1);
    assert!(matches!(
        rig.live.swap_module(
            SAMPLE_RATE,
            "missing",
            "oscillator",
            &serde_json::json!({}),
            true,
        ),
        Err(GraphCommandError::UnknownModule(_))
    ));
}

#[test]
fn a_started_reclaimer_frees_removed_modules_off_the_audio_thread() {
    let probes = DropProbeFactory::default();
    let mut rig = Rig::new(BASE);
    rig.registry.register(probes.clone());
    let probe = rig.build("probe", DROP_PROBE, serde_json::json!({}));
    rig.live
        .edit(|change| {
            change.upsert("probe", probe);
            change.connect(edge("osc1", "audio", "probe", "audio"))
        })
        .unwrap();
    rig.render(1);

    // The test thread stands in for the audio thread: installing the
    // removal frees nothing there, and no further change runs to free it.
    rig.live.remove_module("probe").unwrap();
    let ((), _, frees) = allocator_events(|| rig.graph.ensure_process_order());
    assert_eq!(frees, 0);
    assert!(probes.wait_for_drops(1, Duration::ZERO).is_empty());

    rig.live.start_reclaimer().expect("a reclaimer thread");
    let drops = probes.wait_for_drops(1, crate::test_support::WAIT_TIMEOUT);
    assert_eq!(drops.len(), 1, "the removed probe was not freed");
    assert_ne!(drops[0], std::thread::current().id());
}

#[test]
fn a_full_input_queue_refuses_writes_until_the_audio_thread_drains_it() {
    let mut rig = Rig::new(BASE);
    let write = |rig: &Rig| rig.live.write_input("osc1", "frequency_mod", 0.0);
    for _ in 0..publisher::INPUT_QUEUE_CAPACITY {
        write(&rig).unwrap();
    }
    assert!(matches!(write(&rig), Err(GraphCommandError::QueueFull)));
    rig.render(1);
    write(&rig).unwrap();
}
