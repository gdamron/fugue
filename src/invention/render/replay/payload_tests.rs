//! A live session that edits a step sequencer's `pattern` (a payload
//! control) beside scalar writes logs each pattern write as the text it
//! reads back, exports it, and replays it sample for sample, writing the
//! text again through the control's front door.

use crate::rpc::ControlWriteIntent;
use crate::{ControlValue, LoggedRequest, LoggedValue, RequestLog};

use super::test_support::{first_difference, offline, replayed, Session};

const DOC: &str = include_str!("../../../../examples/step_sequencer.json");

const RISING: &str = r#"[{"note":0},{"note":3},{"note":7},{"note":12,"gate_length":0.9}]"#;
const FALLING: &str = r#" [ {"note": 12}, {"note": null}, {"note": 5}, {"note": 0} ] "#;

/// A live session of [`DOC`]: a scalar write, a performed pattern write,
/// another scalar, an authored pattern write. Returns the exported log and
/// what played.
fn live_session() -> (RequestLog, Vec<f32>) {
    let mut session = Session::start(DOC);
    let write = |session: &Session, key: &str, value: ControlValue, intent| {
        let module = if key == "waveform" { "osc" } else { "seq" };
        let snapshot = session.running.snapshot();
        (snapshot.set_control_with_intent(module, key, value, intent)).unwrap();
    };
    let (perform, author) = (ControlWriteIntent::Perform, ControlWriteIntent::Author);
    session.play(100);
    write(&session, "waveform", "square".into(), perform);
    session.play(150);
    write(&session, "pattern", RISING.into(), perform);
    session.play(300);
    write(&session, "gate_length", 0.25.into(), author);
    session.play(200);
    write(&session, "pattern", FALLING.into(), author);
    session.play(600);
    session.finish()
}

#[test]
fn a_session_with_pattern_writes_logs_them_and_replays_sample_for_sample() {
    let (log, played) = live_session();
    assert!(log.is_exact(), "{log:?}");
    assert_eq!(log.unlogged, 0);
    let values: Vec<_> = log.requests.iter().map(|r| (&*r.key, &r.value)).collect();
    let text = |text: &str| LoggedValue::Text(text.into());
    // Each pattern as it reads back: canonical, whatever the spacing written.
    let rising = text(r#"[{"note":0},{"note":3},{"note":7},{"note":12,"gate_length":0.9}]"#);
    let falling = text(r#"[{"note":12},{"note":null},{"note":5},{"note":0}]"#);
    assert_eq!(
        values,
        [
            ("waveform", &LoggedValue::Index(1)),
            ("pattern", &rising),
            ("gate_length", &LoggedValue::Number(0.25)),
            ("pattern", &falling),
        ]
    );

    let replay = replayed(DOC, &log, &played);
    assert_eq!(first_difference(&played, &replay), None);

    // The pattern writes are what make it match.
    let mut scalars = log.clone();
    scalars.requests.retain(|r| r.key != "pattern");
    let without = replayed(DOC, &scalars, &played);
    assert!(first_difference(&played, &without).is_some());
}

/// A logged pattern its control now refuses counts refused, and the render
/// carries on.
#[test]
fn a_replayed_pattern_the_control_refuses_counts_refused() {
    let (mut log, played) = live_session();
    let pattern = log.requests.iter_mut().find(|r| r.key == "pattern");
    pattern.unwrap().value = LoggedValue::Text("[1, ".into());
    let (engine, _) = offline(DOC, Some(&log), &played);
    assert_eq!(engine.replay_refused(), 1);
}

/// Logs already exported must still read: each kind of value keeps its tag
/// and shape.
#[test]
fn each_kind_of_value_serializes_under_its_own_tag() {
    let entry = |value| LoggedRequest {
        sample: 64,
        module_id: "seq".into(),
        key: "k".into(),
        value,
        due: None,
        beat: None,
    };
    let json = |value| serde_json::to_string(&entry(value)).unwrap();
    let head = r#"{"sample":64,"module_id":"seq","key":"k","value":"#;
    assert_eq!(
        json(LoggedValue::Number(0.25)),
        format!(r#"{head}{{"type":"number","value":0.25}}}}"#)
    );
    assert_eq!(
        json(LoggedValue::Integer(-3)),
        format!(r#"{head}{{"type":"integer","value":-3}}}}"#)
    );
    assert_eq!(
        json(LoggedValue::Index(2)),
        format!(r#"{head}{{"type":"index","value":2}}}}"#)
    );
    assert_eq!(
        json(LoggedValue::Bool(true)),
        format!(r#"{head}{{"type":"bool","value":true}}}}"#)
    );
    let text = LoggedValue::Text(r#"[{"note":0}]"#.into());
    assert_eq!(
        json(text.clone()),
        format!(r#"{head}{{"type":"text","value":"[{{\"note\":0}}]"}}}}"#)
    );
    let back: LoggedRequest = serde_json::from_str(&json(text.clone())).unwrap();
    assert_eq!(back.value, text);
}
