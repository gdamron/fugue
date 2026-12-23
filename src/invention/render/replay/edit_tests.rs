//! A live session with timed structural edits, exported and replayed
//! offline: each edit that landed lands again on the same sample, so the
//! render matches what played sample for sample, and one refused live is
//! left out and counts as no commit.

use crate::control_request::{RtValue, When};
use crate::invention::manual_backend::SAMPLE_RATE;
use crate::invention::publish::EditTime;
use crate::invention::render::test_support::loaded;
use crate::rpc::{EditWhen, StructuralEdit};
use crate::{LoggedEditOutcome, LoggedWhen, RequestLog};

use super::test_support::{first_difference, offline, replayed, Session};

const DOC: &str = include_str!("../../../../examples/step_sequencer.json");

/// Mid-block, so the landing splits a block.
const SWAP_AT: u64 = 20_011;

/// Far past the session, where its ttl has long run out.
const EXPIRES_AT: u64 = 200_003;

/// A live session of [`DOC`] on a manual backend: the oscillator swapped
/// for a square one mid-block, a write to the new instance after it, an
/// edit batch on the next bar adding a second oscillator in its place, and
/// a swap whose ttl runs out before it is due. Returns the exported log and
/// what played.
fn live_session() -> (RequestLog, Vec<f32>) {
    let mut session = Session::start(DOC);
    session.play(100);
    let square = serde_json::json!({ "waveform": "square" });
    let at = EditTime::AtSample(SWAP_AT);
    let swap = session.running.live.swap_module_at(
        SAMPLE_RATE,
        "osc",
        "oscillator",
        &square,
        true,
        at,
        None,
    );
    swap.unwrap();
    session.play(300);
    // Resolved against the oscillator the swap built.
    session.running.live.submit_logged(
        ("osc", "waveform"),
        RtValue::U32(2),
        When::AtSample(30_007),
        None,
    );
    session.play(200);
    let batch = [
        StructuralEdit::AddModule {
            name: None,
            id: "osc2".into(),
            module_type: "oscillator".into(),
            config: serde_json::json!({ "waveform": "triangle" }),
        },
        StructuralEdit::Disconnect {
            from: "osc".into(),
            from_port: "audio".into(),
            to: "vca".into(),
            to_port: "audio".into(),
        },
        connect(["seq", "frequency", "osc2", "frequency"]),
        connect(["osc2", "audio", "vca", "audio"]),
    ];
    let bar = EditWhen::NextBeat {
        every: 4.0,
        offset: 0.0,
        clock: None,
    };
    session.running.apply_edits_at(&batch, &bar, None).unwrap();
    session.play(1000);
    let sine = serde_json::json!({ "waveform": "sine" });
    let at = EditTime::AtSample(EXPIRES_AT);
    let late = session.running.live.swap_module_at(
        SAMPLE_RATE,
        "osc2",
        "oscillator",
        &sine,
        true,
        at,
        Some(64),
    );
    late.unwrap();
    session.play(1600);

    session.finish()
}

fn connect([from, from_port, to, to_port]: [&str; 4]) -> StructuralEdit {
    StructuralEdit::Connect {
        from: from.into(),
        from_port: from_port.into(),
        to: to.into(),
        to_port: to_port.into(),
    }
}

#[test]
fn a_replayed_session_lands_its_timed_edits_on_the_same_samples() {
    let (log, played) = live_session();
    assert!(log.is_exact(), "{log:#?}");
    assert_eq!(log.edits, 0, "a timed edit is not counted as a commit");
    let outcomes: Vec<_> = log.timed_edits.iter().map(|edit| &edit.outcome).collect();
    let [swap, bar, late] = outcomes[..] else {
        panic!("{outcomes:?}");
    };
    assert_eq!(
        *swap,
        LoggedEditOutcome::Landed {
            sample: SWAP_AT,
            due: None
        }
    );
    let LoggedEditOutcome::Landed { sample: bar_at, .. } = *bar else {
        panic!("{bar:?}");
    };
    assert!(matches!(log.timed_edits[1].when, LoggedWhen::Beat { .. }));
    assert_eq!(
        *late,
        LoggedEditOutcome::Refused {
            reason: "expired".into()
        }
    );
    assert_eq!(log.timed_edits[1].built[0].id, "osc2");

    let replayed = replayed(DOC, &log, &played);
    assert_eq!(
        first_difference(&played, &replayed),
        None,
        "the edit landed on {bar_at}"
    );
    // The edits are heard: without them the render parts at the swap.
    let (_, loaded) = offline(DOC, None, &played);
    assert_eq!(first_difference(&played, &loaded), Some(SWAP_AT as usize));
}

#[test]
fn a_log_whose_edits_are_out_of_order_or_do_not_build_is_refused() {
    let (log, _) = live_session();
    let refused = |log: &RequestLog| loaded(DOC).replay(log).unwrap_err().to_string();
    let mut unsorted = log.clone();
    unsorted.timed_edits.swap(0, 1);
    let error = refused(&unsorted);
    assert!(
        error.contains("timed edit 2 is out of time order"),
        "{error}"
    );
    let mut unknown = log;
    unknown.timed_edits[1].built[0].module_type = "no_such_type".into();
    let error = refused(&unknown);
    assert!(error.contains("timed edit 2 cannot build"), "{error}");
}
