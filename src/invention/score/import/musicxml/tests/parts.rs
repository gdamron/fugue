use super::pedal::pedal;
use super::*;

/// A document of `parts`, as `(id, measures)`.
fn parts(parts: &[(&str, String)]) -> String {
    let parts: String = parts
        .iter()
        .map(|(id, measures)| format!(r#"<part id="{id}">{measures}</part>"#))
        .collect();
    format!("<score-partwise>{parts}</score-partwise>")
}

#[test]
fn parts_share_one_grid_and_keep_their_own_lanes_and_pedal() {
    let high = note("C", 5, None, 1, "");
    let low = note("C", 3, None, 1, "");
    let xml = parts(&[
        ("P1", measure(1, 2, &high.repeat(2))),
        ("P2", measure(2, 2, &(pedal("start") + &low.repeat(3)))),
    ]);
    let (score, report) = convert_musicxml(&xml).unwrap();

    assert_eq!(score.rhythm_grid.as_deref(), Some("8th_note"));
    let cells: Vec<_> = score.cells.iter().map(|cell| shape(cell)).collect();
    assert_eq!(cells, ["12 H 12 H", "-12 -12 -12 ."]);
    let lanes = [("part P1 voice 1", 1), ("part P2 voice 1", 1)];
    assert_eq!(report.lanes, lanes.map(|(label, n)| (label.to_string(), n)));
    assert_eq!(score.pedal.len(), 1);
    assert_eq!(shape(&score.pedal[0]), "0 H H H");
}

#[test]
fn parts_of_different_lengths_are_refused() {
    let c = note("C", 4, None, 1, "");
    let xml = parts(&[("P1", measure(1, 2, &c)), ("P2", measure(1, 3, &c))]);
    let err = convert_musicxml(&xml).unwrap_err();
    assert_eq!(err, "parts 'P1' and 'P2' disagree on measure lengths");
}

#[test]
fn forward_leaves_a_rest() {
    let forward = "<forward><duration>1</duration></forward>";
    let (score, _) = convert(&measure(
        1,
        2,
        &(forward.to_string() + &note("C", 4, None, 1, "")),
    ));
    assert_eq!(shape(&score.cells[0]), ". 0");
}

#[test]
fn what_cannot_be_placed_is_refused_with_its_measure() {
    let half_sharp = note("C", 4, None, 1, "").replace("<octave>", "<alter>0.5</alter><octave>");
    for (content, expected) in [
        (
            "<backup><duration>1</duration></backup>".to_string(),
            "measure 1: <backup> moved the cursor before the barline",
        ),
        (
            half_sharp,
            "measure 1: microtonal <alter> 0.5 is not representable",
        ),
        (
            note("C", 4, None, 1, "<chord/>"),
            "measure 1: <chord/> note without a preceding note",
        ),
        (
            "<note><rest/></note>".to_string(),
            "measure 1: <note> is missing <duration>",
        ),
    ] {
        let err = convert_musicxml(&doc(&measure(1, 2, &content))).unwrap_err();
        assert_eq!(err, expected);
    }
}

#[test]
fn a_document_of_rests_is_refused() {
    let rest = "<note><rest/><duration>2</duration></note>";
    let err = convert_musicxml(&doc(&measure(1, 2, rest))).unwrap_err();
    assert_eq!(err, "MusicXML document has no pitched notes");
}
