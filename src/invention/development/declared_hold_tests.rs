//! A development exposing declared inner controls: a write holds every alias
//! against automation, a hold reaches through the development without
//! allocating, and an event key fires once as it was last written.

use serde_json::json;

use super::declared_tests::{outputs, pair, running};
use super::*;
use crate::alloc_counter::allocator_events;
use crate::control_request::take_automation;
use crate::invention::declared::add_offline;
use crate::invention::graph::{MasterObservers, SignalGraph};

#[test]
fn a_write_holds_every_alias_against_automation_until_its_next_event() {
    let (graph, surface) = running(json!({}));
    let level = surface.automation("level").unwrap();
    let frame = |graph: &Arc<Mutex<SignalGraph>>| {
        let mut graph = graph.lock().unwrap();
        let module = graph.modules["pair"].module_mut();
        take_automation(module);
        module.process(1);
        (module.output_block(0)[0], module.output_block(1)[0])
    };
    // An offline write is a user's: it holds both dials it reaches.
    surface.set_control("level", 0.5.into()).unwrap();
    level.write_number(0.75);
    assert_eq!(frame(&graph), (0.5, 0.5), "a ramp's write is held off");
    // Another key reaching one of its aliases is held off too.
    let inner = surface.automation("b_level").unwrap();
    inner.write_number(0.125);
    assert_eq!(frame(&graph), (0.5, 0.5));

    level.begin(0);
    level.write_number(0.75);
    assert_eq!(frame(&graph), (0.75, 0.75), "its next entry takes it back");
}

#[test]
fn a_hold_reaches_through_a_development_without_allocating() {
    use crate::control_request::{admits_hold, take_hold, Outcome, Rank, Source, Standing};
    let (graph, surface) = running(json!({}));
    let graph = graph.lock().unwrap();
    let module = graph.modules["pair"].module();
    let (table, _) = module.declared().unwrap();
    let (level, b_level) = (
        table.resolve("level").unwrap(),
        table.resolve("b_level").unwrap(),
    );
    let ((), allocs, frees) = allocator_events(|| take_hold(module, level, Standing::user(7)));
    assert_eq!((allocs, frees), (0, 0));
    // Another key reaching an alias is weighed against the hold there.
    let script = |due| Standing {
        rank: Rank::new(Source::Script, 0),
        due,
    };
    let (admitted, allocs, frees) = allocator_events(|| admits_hold(module, b_level, script(7)));
    assert_eq!((admitted, allocs, frees), (Err(Outcome::Overridden), 0, 0));
    assert_eq!(admits_hold(module, b_level, script(8)), Ok(()));
    // Its own word held within the tier, an alias by a higher tier: the
    // loss to the higher tier is the one reported.
    let priority = |priority| Standing {
        rank: Rank::new(Source::Script, priority),
        due: 9,
    };
    take_hold(module, b_level, priority(5));
    take_hold(module, level, Standing::user(9));
    assert_eq!(
        admits_hold(module, b_level, priority(0)),
        Err(Outcome::Overridden)
    );
    drop(graph);
    let level = surface.automation("level").unwrap();
    level.write_number(0.75);
    assert!(level.current() != Some(0.75), "held off");
}

#[test]
fn a_saved_event_never_fires_as_the_development_runs() {
    // As a plain module's build leaves an event key in its config alone,
    // the scalar beside it still applies.
    let (graph, _) = running(json!({ "pulse": true, "level": 0.5 }));
    assert_eq!(outputs(&graph), (0.5, 0.5), "nothing fired");
    assert_eq!(outputs(&graph), (0.5, 0.5), "nor later");
    let (graph, _) = running(json!({ "pulse": false }));
    assert_eq!(outputs(&graph), (0.25, 0.25));
    // The document still loads, whatever the key holds.
    let (graph, _) = running(json!({ "pulse": [1, 2] }));
    assert_eq!(outputs(&graph), (0.25, 0.25));
}

#[test]
fn an_event_written_twice_before_the_development_runs_fires_once_as_last_written() {
    let built = pair().build(48_000, &json!({})).unwrap();
    let surface = built.control_surface.unwrap();
    for _ in 0..2 {
        surface.set_control("pulse", true.into()).unwrap();
    }
    let graph = Arc::new(Mutex::new(SignalGraph::new(
        IndexMap::new(),
        Vec::new(),
        Vec::new(),
        MasterObservers::default(),
    )));
    let surfaces = Mutex::new(IndexMap::new());
    add_offline(&graph, &surfaces, "pair", built.module, Some(surface)).unwrap();
    assert_eq!(outputs(&graph), (1.25, 0.25));
}
