use super::*;

/// A grace-note element, no duration (it occupies no grid time).
fn grace_note(pitch: &str, octave: i32) -> String {
    format!(
        "<note><grace/><pitch><step>{}</step><octave>{}</octave></pitch><voice>1</voice></note>",
        pitch, octave
    )
}

fn grace_offsets(step: &Step) -> Vec<i8> {
    step.grace.iter().collect()
}

#[test]
fn captures_grace_notes_without_consuming_grid_time() {
    let (score, report) = convert(&measure(
        1,
        2,
        &format!(
            "{}{}{}",
            grace_note("B", 4),
            note("C", 4, None, 1, ""),
            note("D", 4, None, 1, "")
        ),
    ));
    assert_eq!(report.grace_notes, 1);
    assert_eq!(report.grace_notes_skipped, 0);
    // The grid is untouched; the grace rides on the step it decorates.
    assert_eq!(shape(&score.cells[0]), "0 2");
    assert_eq!(grace_offsets(&score.cells[0][0]), vec![11]); // B4 = midi 71
    assert!(score.cells[0][1].grace.is_empty());
}

#[test]
fn double_grace_chain_keeps_played_order() {
    let (score, report) = convert(&measure(
        1,
        2,
        &format!(
            "{}{}{}{}",
            grace_note("A", 4),
            grace_note("B", 4),
            note("C", 5, None, 1, ""),
            note("D", 5, None, 1, "")
        ),
    ));
    assert_eq!(report.grace_notes, 2);
    assert_eq!(grace_offsets(&score.cells[0][0]), vec![9, 11]);
}

#[test]
fn grace_before_rest_warns_and_skips() {
    let (score, report) = convert(&measure(
        1,
        2,
        &format!(
            r#"{}
              <note><rest/><duration>1</duration><voice>1</voice></note>
              {}"#,
            grace_note("B", 4),
            note("C", 4, None, 1, "")
        ),
    ));
    assert_eq!(report.grace_notes, 0);
    assert_eq!(report.grace_notes_skipped, 1);
    assert!(report.warnings.iter().any(|w| w.contains("precede a rest")));
    assert!(score.cells[0][1].grace.is_empty());
}

#[test]
fn grace_at_part_end_warns_and_skips() {
    let (_, report) = convert(&measure(
        1,
        2,
        &format!(
            "{}{}{}",
            note("C", 4, None, 1, ""),
            note("D", 4, None, 1, ""),
            grace_note("B", 4)
        ),
    ));
    assert_eq!(report.grace_notes, 0);
    assert_eq!(report.grace_notes_skipped, 1);
    assert!(report
        .warnings
        .iter()
        .any(|w| w.contains("no principal note")));
}

#[test]
fn cue_notes_are_still_skipped() {
    let (score, report) = convert(&measure(
        1,
        2,
        &format!(
            r#"<note><cue/><pitch><step>B</step><octave>4</octave></pitch>
              <duration>1</duration><voice>1</voice></note>
              {}{}"#,
            note("C", 4, None, 1, ""),
            note("D", 4, None, 1, "")
        ),
    ));
    assert_eq!(report.grace_notes, 0);
    assert_eq!(report.grace_notes_skipped, 1);
    assert_eq!(shape(&score.cells[0]), "0 2");
}

#[test]
fn grace_attaches_across_a_barline() {
    let (score, report) = convert(&measure(
        1,
        1,
        &format!(
            r#"{}
              {}
              </measure>
              <measure number="2">
              {}"#,
            note("C", 4, None, 1, ""),
            grace_note("B", 4),
            note("D", 4, None, 1, "")
        ),
    ));
    assert_eq!(report.grace_notes, 1);
    assert_eq!(grace_offsets(&score.cells[0][1]), vec![11]);
}

#[test]
fn grace_into_a_tie_continuation_is_skipped() {
    let (score, report) = convert(&measure(
        1,
        1,
        &format!(
            r#"{}
              </measure>
              <measure number="2">
              {}
              {}"#,
            note("C", 4, None, 1, r#"<tie type="start"/>"#),
            grace_note("B", 4),
            note("C", 4, None, 1, r#"<tie type="stop"/>"#)
        ),
    ));
    assert_eq!(report.grace_notes, 0);
    assert_eq!(report.grace_notes_skipped, 1);
    assert!(report
        .warnings
        .iter()
        .any(|w| w.contains("tie continuation")));
    assert_eq!(shape(&score.cells[0]), "0 H");
    assert!(score.cells[0][0].grace.is_empty());
}

#[test]
fn long_grace_chain_truncates_with_warning() {
    let (score, report) = convert(&measure(
        1,
        2,
        &format!(
            "{}{}{}{}{}{}{}",
            grace_note("C", 4),
            grace_note("D", 4),
            grace_note("E", 4),
            grace_note("F", 4),
            grace_note("G", 4),
            note("A", 4, None, 1, ""),
            note("B", 4, None, 1, "")
        ),
    ));
    assert_eq!(report.grace_notes, 4);
    assert_eq!(report.grace_notes_skipped, 1);
    assert!(report.warnings.iter().any(|w| w.contains("truncated")));
    assert_eq!(score.cells[0][0].grace.len(), 4);
}
