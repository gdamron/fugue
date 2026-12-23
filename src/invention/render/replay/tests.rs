//! A live session with control requests at samples and at beats, exported
//! and replayed offline, matches what the live session sent the DAC, sample
//! for sample.

use crate::control_request::{BeatSpec, BeatTime, ControlIndex, RtValue, When};
use crate::invention::render::test_support::loaded;
use crate::rpc::ControlWriteIntent;
use crate::{LoggedBeat, RequestLog};

use super::test_support::{first_difference, offline, replayed, Session};

const DOC: &str = include_str!("../../../../examples/step_sequencer.json");

/// A live session of [`DOC`] on a manual backend: a perform and an author
/// write now, writes at samples inside blocks (a tempo change and a reset
/// among them), writes on the clock's beats, and one that applies late.
/// Returns the exported log and what played.
fn live_session() -> (RequestLog, Vec<f32>) {
    let mut session = Session::start(DOC);
    let clock = {
        let publisher = session.running.live.publisher().lock().unwrap();
        let clock = publisher.control_target("clock", ControlIndex(0));
        clock.unwrap().module_idx as u32
    };
    let beats = |spec| {
        When::Beat(BeatTime {
            clock,
            spec,
            ramp: None,
        })
    };

    session.play(100);
    let perform = ControlWriteIntent::Perform;
    let author = ControlWriteIntent::Author;
    session
        .running
        .snapshot()
        .set_control_with_intent("osc", "waveform", "square".into(), perform)
        .unwrap();
    session.play(50);
    session
        .running
        .snapshot()
        .set_control_with_intent("seq", "gate_length", 0.25.into(), author)
        .unwrap();
    session.running.live.submit_logged(
        ("seq", "root_note"),
        RtValue::I32(55),
        When::AtSample(20_011),
        None,
    );
    session.running.live.submit_logged(
        ("clock", "bpm"),
        RtValue::F32(97.0),
        When::AtSample(30_007),
        None,
    );
    session.play(250);
    let after = LoggedBeat::After {
        clock: "clock".into(),
        beats: 2.0,
    };
    session.running.live.submit_logged(
        ("osc", "waveform"),
        RtValue::U32(0),
        beats(BeatSpec::After(2.0)),
        Some(after),
    );
    let grid = LoggedBeat::Grid {
        clock: "clock".into(),
        every: 4.0,
        offset: 1.0,
        repeat: false,
    };
    let spec = BeatSpec::Grid {
        every: 4.0,
        offset: 1.0,
        repeat: false,
    };
    session.running.live.submit_logged(
        ("seq", "root_note"),
        RtValue::I32(43),
        beats(spec),
        Some(grid),
    );
    session.running.live.submit_logged(
        ("clock", "reset"),
        RtValue::Bool(true),
        When::AtSample(80_003),
        None,
    );
    session.play(1000);
    // A tempo change on the clock's own beat: it latches the clock, so the
    // new tempo runs from that beat's sample.
    let on_beat = LoggedBeat::Grid {
        clock: "clock".into(),
        every: 2.0,
        offset: 0.0,
        repeat: false,
    };
    let spec = BeatSpec::Grid {
        every: 2.0,
        offset: 0.0,
        repeat: false,
    };
    session.running.live.submit_logged(
        ("clock", "bpm"),
        RtValue::F32(141.0),
        beats(spec),
        Some(on_beat),
    );
    session.play(1500);
    // Due long ago: applies late, at the next block start.
    session.running.live.submit_logged(
        ("seq", "gate_length"),
        RtValue::F32(0.9),
        When::AtSample(100),
        None,
    );
    session.play(600);

    session.finish()
}

#[test]
fn a_replayed_session_matches_what_played_sample_for_sample() {
    let (log, played) = live_session();
    assert!(log.is_exact(), "{log:?}");
    let samples: Vec<u64> = log.requests.iter().map(|r| r.sample).collect();
    assert_eq!(log.requests.len(), 9, "{samples:?}");
    assert!(
        samples.is_sorted(),
        "apply order is time order: {samples:?}"
    );
    assert!(samples.contains(&20_011) && samples.contains(&30_007));
    assert!(samples.contains(&80_003));
    let beat_timed = log.requests.iter().filter(|r| r.beat.is_some());
    assert_eq!(beat_timed.count(), 3);
    assert_eq!(
        log.requests.iter().filter(|r| r.due == Some(100)).count(),
        1
    );

    let peak = played.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
    assert!(peak > 0.1, "the session plays: peak {peak}");

    let replayed = replayed(DOC, &log, &played);
    assert_eq!(first_difference(&played, &replayed), None);
}

#[test]
fn a_render_without_the_log_or_one_sample_off_does_not_match() {
    let (log, played) = live_session();
    let first = log.requests[0].sample as usize;
    let (_, unreplayed) = offline(DOC, None, &played);
    let without = first_difference(&played, &unreplayed);
    assert!(without.is_some_and(|at| at >= first), "{without:?}");

    // Every request one sample late: the render must tell.
    let mut late = log.clone();
    for request in &mut late.requests {
        request.sample += 1;
    }
    let late = replayed(DOC, &late, &played);
    assert!(first_difference(&played, &late).is_some());
}

#[test]
fn a_log_naming_no_declared_control_here_is_refused() {
    let (mut log, _) = live_session();
    log.requests[0].key = "no_such_control".into();
    let error = loaded(DOC).replay(&log).unwrap_err().to_string();
    assert!(error.contains("no_such_control"), "{error}");
}

#[test]
fn a_log_played_at_another_rate_or_block_size_or_out_of_order_is_refused() {
    let (log, _) = live_session();
    let refused = |log: &RequestLog| loaded(DOC).replay(log).unwrap_err().to_string();
    let other_rate = RequestLog {
        sample_rate: 44_100,
        ..log.clone()
    };
    assert!(refused(&other_rate).contains("44100 Hz"));
    let other_block = RequestLog {
        block_size: 128,
        ..log.clone()
    };
    assert!(refused(&other_block).contains("blocks of 128"));
    let mut unsorted = log;
    unsorted.requests.swap(2, 3);
    assert!(refused(&unsorted).contains("out of time order"));
}

#[test]
fn a_log_whose_beat_names_no_clock_here_is_refused() {
    let (mut log, _) = live_session();
    let on_beat = log.requests.iter_mut().find(|r| r.beat.is_some()).unwrap();
    on_beat.beat = Some(LoggedBeat::After {
        clock: "osc".into(),
        beats: 1.0,
    });
    on_beat.due = None;
    let error = loaded(DOC).replay(&log).unwrap_err().to_string();
    assert!(error.contains("'osc' is not a clock"), "{error}");
}
