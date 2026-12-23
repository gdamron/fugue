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

/// A 4/4 measure of `divisions` holding `content`.
fn divided(divisions: i64, content: &str) -> String {
    format!(
        r#"<measure number="7"><attributes><divisions>{divisions}</divisions></attributes>
        {content}</measure>"#
    )
}

#[test]
fn divisions_above_what_musicxml_advises_import() {
    let quarter = note("C", 4, None, 20_160, "");
    let triplet = note("D", 4, None, 6_720, "").repeat(3);
    let (score, _) = convert(&measure(20_160, 2, &(quarter + &triplet)));
    assert_eq!(score.rhythm_grid.as_deref(), Some("8th_triplet"));
    assert_eq!(shape(&score.cells[0]), "0 H H 2 2 2");
}

#[test]
fn times_too_large_or_too_fine_to_add_exactly_are_refused_with_their_measure() {
    let c = note("C", 4, None, 1, "");
    let forward = |duration: i64| format!("<forward><duration>{duration}</duration></forward>");
    // Each is within the limit, but only an impossibly fine grid holds both,
    // in one part or across two.
    let coprime = [16_381, 16_369].map(|divisions| divided(divisions, &c));
    let across = parts(&[("P1", coprime[0].clone()), ("P2", coprime[1].clone())]);
    for (xml, expected) in [
        (
            doc(&divided(i64::MAX, &c)),
            "<divisions> is above 4294967295",
        ),
        (doc(&divided(16_383, &forward(i64::MAX))), "runs past"),
        (doc(&divided(1, &forward(60_000).repeat(2))), "runs past"),
        (doc(&coprime.concat()), "no rhythm grid"),
        (across, "no rhythm grid"),
    ] {
        let err = convert_musicxml(&xml).unwrap_err();
        assert!(err.starts_with("measure 7: "), "{err}");
        assert!(err.contains(expected), "{err}");
    }
    let signature = divided(1, "").replace(
        "</divisions>",
        "</divisions><time><beats>4294967295</beats><beat-type>1</beat-type></time>",
    );
    let err = convert_musicxml(&doc(&signature)).unwrap_err();
    assert!(err.starts_with("measure 7: the piece runs past"), "{err}");
}

#[test]
fn a_score_of_more_steps_than_one_may_hold_is_refused() {
    // One note a tick long in a 5/4 measure of twenty million ticks.
    let tick = note("C", 4, None, 1, "");
    let err = convert_musicxml(&doc(&measure(4_000_000, 5, &tick))).unwrap_err();
    assert!(
        err.contains("into 20000000 steps") && err.contains("(1)"),
        "{err}"
    );

    // Within the limit in one lane, past it once notes that overlap need three.
    let overlapping = (tick + "<backup><duration>1</duration></backup>").repeat(3);
    let err = convert_musicxml(&doc(&measure(2_000_000, 4, &overlapping))).unwrap_err();
    assert!(
        err.contains("into 8000000 steps") && err.contains("(3)"),
        "{err}"
    );
}

#[test]
fn forty_bars_of_mixed_tuplets_import() {
    // An eighth triplet, a 16th quintuplet and septuplet, and a 32nd, in
    // each of 8 lanes.
    let lengths = [280, 168, 120, 105];
    let notes: String = (lengths.iter())
        .map(|length| note("C", 4, None, *length, ""))
        .collect();
    let back = lengths.iter().sum::<i32>();
    let lanes = (notes + &format!("<backup><duration>{back}</duration></backup>")).repeat(8);
    let (score, report) = convert(&measure(840, 160, &lanes));
    assert_eq!(score.cells.len(), 8);
    assert_eq!(report.steps_per_cell * 8, 1_075_200);
}

#[test]
fn a_document_of_rests_is_refused() {
    let rest = "<note><rest/><duration>2</duration></note>";
    let err = convert_musicxml(&doc(&measure(1, 2, rest))).unwrap_err();
    assert_eq!(err, "MusicXML document has no pitched notes");
}
