use super::*;

fn request(beat: Option<LoggedBeat>) -> LoggedRequest {
    LoggedRequest {
        sample: 1,
        module_id: "vca".to_string(),
        key: "level".to_string(),
        value: LoggedValue::Number(0.5),
        due: None,
        beat,
    }
}

fn edit() -> LoggedEdit {
    LoggedEdit {
        when: LoggedWhen::Condition,
        outcome: LoggedEditOutcome::Landed {
            sample: 1,
            due: None,
        },
        removed: Vec::new(),
        built: Vec::new(),
        ranges: Vec::new(),
        piece: None,
        connections: Vec::new(),
        requests_before: 0,
    }
}

fn grid(repeat: bool) -> LoggedBeat {
    LoggedBeat::Grid {
        clock: "clock".to_string(),
        every: 1.0,
        offset: 0.0,
        repeat,
    }
}

#[test]
fn a_log_that_missed_nothing_is_exact() {
    let log = RequestLog {
        requests: vec![request(None), request(Some(grid(false)))],
        ..RequestLog::default()
    };
    assert!(log.is_exact());
}

#[test]
fn a_log_that_missed_anything_is_not_exact() {
    let whole = RequestLog::default;
    #[rustfmt::skip]
    let missed = [
        RequestLog { full: true, ..whole() },
        RequestLog { lost: 1, ..whole() },
        RequestLog { unlogged: 1, ..whole() },
        RequestLog { edits: 1, ..whole() },
        RequestLog { actors: 1, ..whole() },
        // A repeating grid reports its first application only.
        RequestLog { requests: vec![request(Some(grid(true)))], ..whole() },
    ];
    for log in missed {
        assert!(!log.is_exact(), "{log:?}");
    }
}

/// Once anything finds no room, nothing later is recorded, of any kind: the
/// log is exact up to its last entry.
#[test]
fn a_full_log_records_nothing_more() {
    let mut recorder = Recorder::default();
    for _ in 0..REQUEST_LOG_CAPACITY {
        recorder.applied(request(None));
    }
    assert!(!recorder.export().full, "it holds exactly this many");
    recorder.applied(request(None));
    recorder.timed_edit(edit());
    recorder.latched(2, "clock");
    let log = recorder.export();
    assert!(log.full && !log.is_exact());
    assert_eq!(log.requests.len(), REQUEST_LOG_CAPACITY);
    assert!(log.timed_edits.is_empty() && log.latches.is_empty());
}

#[test]
fn a_log_full_of_timed_edits_stops_too() {
    let mut recorder = Recorder::default();
    for _ in 0..=TIMED_EDIT_LOG_CAPACITY {
        recorder.timed_edit(edit());
    }
    recorder.applied(request(None));
    let log = recorder.export();
    assert!(log.full);
    assert_eq!(log.timed_edits.len(), TIMED_EDIT_LOG_CAPACITY);
    assert!(log.requests.is_empty());
}

#[test]
fn edits_and_latches_are_placed_among_the_requests() {
    let mut recorder = Recorder::default();
    recorder.timed_edit(edit());
    recorder.applied(request(None));
    recorder.applied(request(None));
    recorder.latched(2, "clock");
    recorder.timed_edit(edit());
    let log = recorder.export();
    let edits: Vec<_> = (log.timed_edits.iter())
        .map(|edit| edit.requests_before)
        .collect();
    assert_eq!(edits, [0, 2]);
    assert_eq!(log.latches[0].requests_before, 2);
    assert!(log.is_exact());
}
