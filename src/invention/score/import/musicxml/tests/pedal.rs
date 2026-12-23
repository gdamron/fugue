use super::*;

/// A `<direction>` carrying one `<pedal>` element of the given type.
pub(super) fn pedal(kind: &str) -> String {
    format!(
        "<direction><direction-type><pedal type=\"{}\"/></direction-type></direction>",
        kind
    )
}

#[test]
fn pedal_span_becomes_gate_lane() {
    // Pedal down through measure 1, up at the measure 2 barline.
    let (score, report) = convert(&measure(
        1,
        4,
        &format!(
            r#"{p}{c}{c}{c}{c}
              </measure>
              <measure number="2">
              {u}{c}{c}{c}{c}"#,
            p = pedal("start"),
            u = pedal("stop"),
            c = note("C", 4, None, 1, "")
        ),
    ));
    assert_eq!(report.pedal_events, 2);
    assert_eq!(report.pedal_lanes, 1);
    assert_eq!(score.pedal.len(), 1);
    assert_eq!(shape(&score.pedal[0]), "0 H H H . . . .");
}

#[test]
fn pedal_change_retakes_mid_span() {
    let (score, report) = convert(&measure(
        1,
        4,
        &format!(
            r#"{p}{c}{c}{r}{c}{c}
              </measure>
              <measure number="2">
              {u}{c}{c}{c}{c}"#,
            p = pedal("start"),
            r = pedal("change"),
            u = pedal("stop"),
            c = note("C", 4, None, 1, "")
        ),
    ));
    assert_eq!(report.pedal_events, 3);
    // The retake ends the first span and strikes a new one at beat 3.
    assert_eq!(shape(&score.pedal[0]), "0 H 0 H . . . .");
}

#[test]
fn pedal_open_span_holds_to_end() {
    let (score, _) = convert(&measure(
        1,
        4,
        &format!(
            "{p}{c}{c}{c}{c}",
            p = pedal("start"),
            c = note("C", 4, None, 1, "")
        ),
    ));
    assert_eq!(shape(&score.pedal[0]), "0 H H H");
}

#[test]
fn stray_pedal_stop_warns() {
    let (score, report) = convert(&measure(
        1,
        2,
        &format!(
            "{u}{c}{c}",
            u = pedal("stop"),
            c = note("C", 4, None, 1, "")
        ),
    ));
    assert!(
        report.warnings.iter().any(|w| w.contains("pedal stop")),
        "{:?}",
        report.warnings
    );
    assert_eq!(shape(&score.pedal[0]), ". .");
}

#[test]
fn score_without_pedal_omits_field() {
    let (score, report) = convert(&measure(
        1,
        2,
        &format!("{c}{c}", c = note("C", 4, None, 1, "")),
    ));
    assert_eq!(report.pedal_events, 0);
    assert!(score.pedal.is_empty());
    let json = score.to_json().expect("serializes");
    assert!(!json.contains("\"pedal\""), "{}", json);
}

#[test]
fn pedal_lane_serializes_and_validates_as_score_v1() {
    let (score, _) = convert(&measure(
        1,
        2,
        &format!(
            "{p}{c}{c}",
            p = pedal("start"),
            c = note("C", 4, None, 1, "")
        ),
    ));
    let json = score.to_json().expect("serializes");
    let reparsed = Score::from_json(&json).expect("round-trips through validation");
    assert_eq!(shape(&reparsed.pedal[0]), shape(&score.pedal[0]));
}

#[test]
fn a_pedal_down_twice_is_a_retake_and_a_change_while_up_is_ignored() {
    let c = note("C", 4, None, 1, "");
    let (score, report) = convert(&measure(
        1,
        4,
        &format!(
            "{r}{c}{d}{c}{d}{c}{c}",
            r = pedal("change"),
            d = pedal("start")
        ),
    ));
    assert_eq!(shape(&score.pedal[0]), ". 0 0 H");
    let warned = |text: &str| report.warnings.iter().any(|w| w.contains(text));
    assert!(
        warned("pedal change with no pedal down"),
        "{:?}",
        report.warnings
    );
    assert!(warned("already down"), "{:?}", report.warnings);
}

#[test]
fn a_pedal_mark_between_notes_refines_the_grid() {
    // Pedal down an eighth into a half note, with no shorter note to give
    // the grid that eighth.
    let off_beat = "<backup><duration>3</duration></backup>".to_string() + &pedal("start");
    let content = note("C", 4, None, 4, "") + &off_beat;
    let (score, _) = convert(&measure(2, 2, &content));
    assert_eq!(score.rhythm_grid.as_deref(), Some("8th_note"));
    assert_eq!(shape(&score.cells[0]), "0 H H H");
    assert_eq!(shape(&score.pedal[0]), ". 0 H H");
}

#[test]
fn a_pedal_that_resumes_and_discontinues_is_down_and_up() {
    let c = note("C", 4, None, 1, "");
    let (down, up) = (pedal("resume"), pedal("discontinue"));
    let line = pedal("continue");
    let (score, report) = convert(&measure(1, 4, &format!("{c}{down}{c}{line}{c}{up}{c}")));
    assert_eq!(shape(&score.pedal[0]), ". 0 H .");
    assert_eq!(report.pedal_events, 2, "a drawn line is no event");
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_pedal_type_the_lane_does_not_model_is_skipped_with_a_warning() {
    let content = pedal("sostenuto") + &note("C", 4, None, 4, "");
    let (score, report) = convert(&measure(1, 4, &content));
    assert!(score.pedal.is_empty());
    assert_eq!(report.pedal_events, 0);
    let warning = &report.warnings[0];
    assert!(
        warning.contains("measure 1") && warning.contains("'sostenuto'"),
        "{warning}"
    );
}
