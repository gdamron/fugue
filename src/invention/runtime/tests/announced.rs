//! The control changes a running invention announces to its event sink, and
//! which of them its document records.

use super::*;
use crate::invention::manual_backend::{start_manual, Pump};
use crate::{ControlWrite, ControlWriteIntent};

fn start() -> (RunningInvention, Pump, Arc<RecordingSink>) {
    let (running, pump) = start_manual(build(SINE));
    let sink = Arc::new(RecordingSink::default());
    running.set_event_sink(sink.clone());
    (running, pump, sink)
}

/// A change of osc's `key`, as [`RecordingSink::control_changes`] lists it.
fn change(key: &str, value: ControlValue) -> (String, String, ControlValue) {
    ("osc".to_string(), key.to_string(), value)
}

#[test]
fn a_control_write_is_announced_with_the_value_applied() {
    let (running, pump, sink) = start();

    // Written as text, announced as the number the control holds.
    (running.set_control("osc", "frequency", ControlValue::String("660".into()))).unwrap();
    // Applied before the next write, which would otherwise supersede it at
    // its sample, unannounced.
    pump.block();
    // A telemetry-only write is not announced.
    running
        .snapshot()
        .set_control_transient("osc", "frequency", 770.0.into())
        .unwrap();
    // A batch is announced write by write.
    let square = ControlValue::String("square".into());
    running
        .set_controls(&[
            ControlWrite::new("osc", "frequency", 880.0.into()),
            ControlWrite::new("osc", "waveform", square.clone()),
        ])
        .unwrap();
    pump.block();
    running.announce_applied();

    assert_eq!(
        sink.control_changes(),
        [
            change("frequency", 660.0.into()),
            change("frequency", 880.0.into()),
            change("waveform", square),
        ]
    );
}

#[test]
fn performed_control_writes_are_announced_but_never_authored() {
    let (running, pump, sink) = start();
    let authored = || {
        let document = running.document().unwrap();
        let osc = document.modules.iter().find(|spec| spec.id == "osc");
        osc.unwrap().config["frequency"].as_f64()
    };

    // A gesture (a scheduler, a script, a live knob) leaves the authored
    // starting value as it is.
    let performed = ControlValue::String("660".into());
    running
        .snapshot()
        .set_control_with_intent("osc", "frequency", performed, ControlWriteIntent::Perform)
        .unwrap();
    pump.block();
    assert_eq!(
        running.get_control("osc", "frequency").unwrap(),
        660.0.into()
    );
    assert_eq!(authored(), Some(440.0));

    // An authoring write sets a new one, as the audio thread applies it.
    (running.set_controls(&[ControlWrite::new("osc", "frequency", 550.0.into())])).unwrap();
    pump.block();
    assert_eq!(authored(), Some(550.0));
    running.announce_applied();

    assert_eq!(
        sink.control_changes(),
        [
            change("frequency", 660.0.into()),
            change("frequency", 550.0.into()),
        ]
    );
}
