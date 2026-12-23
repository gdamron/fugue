use super::*;

/// Velocities of a cell's steps: `Some` only on note onsets that carry one.
fn velocities(steps: &[Step]) -> Vec<Option<f32>> {
    steps.iter().map(|step| step.velocity).collect()
}

fn dynamic(mark: &str) -> String {
    format!(
        "<direction><direction-type><dynamics><{}/></dynamics></direction-type></direction>",
        mark
    )
}

fn wedge(kind: &str) -> String {
    format!(
        r#"<direction><direction-type><wedge type="{}"/></direction-type></direction>"#,
        kind
    )
}

#[test]
fn dynamic_marks_set_step_velocity_at_onsets() {
    let (score, report) = convert(&measure(
        1,
        2,
        &format!(
            "{}{}{}{}",
            dynamic("p"),
            note("C", 4, None, 1, ""),
            dynamic("f"),
            note("D", 4, None, 1, "")
        ),
    ));
    assert_eq!(report.dynamic_marks, 2);
    assert_eq!(
        velocities(&score.cells[0]),
        vec![Some(49.0 / 127.0), Some(96.0 / 127.0)]
    );
}

#[test]
fn notes_before_the_first_mark_carry_no_velocity() {
    let (score, _) = convert(&measure(
        1,
        2,
        &format!(
            "{}{}{}",
            note("C", 4, None, 1, ""),
            dynamic("mf"),
            note("D", 4, None, 1, "")
        ),
    ));
    assert_eq!(velocities(&score.cells[0]), vec![None, Some(80.0 / 127.0)]);
}

#[test]
fn hairpin_interpolates_to_the_next_mark_across_its_span() {
    // p, cresc across two quarters, f: the midpoint onset sits halfway.
    let (score, report) = convert(&measure(
        1,
        4,
        &format!(
            "{p}{cresc}{c}{d}{stop}{f}{e}{c2}",
            p = dynamic("p"),
            cresc = wedge("crescendo"),
            c = note("C", 4, None, 1, ""),
            d = note("D", 4, None, 1, ""),
            stop = wedge("stop"),
            f = dynamic("f"),
            e = note("E", 4, None, 1, ""),
            c2 = note("C", 5, None, 1, "")
        ),
    ));
    assert_eq!(report.hairpins, 1);
    let p = 49.0 / 127.0;
    let f = 96.0 / 127.0;
    assert_eq!(
        velocities(&score.cells[0]),
        vec![Some(p), Some(p + (f - p) * 0.5), Some(f), Some(f)]
    );
}

#[test]
fn hairpin_without_target_moves_one_mark_level() {
    // A dim. with a stop but no following mark lands one level below p.
    let (score, _) = convert(&measure(
        1,
        3,
        &format!(
            "{p}{c}{dim}{d}{stop}{e}",
            p = dynamic("p"),
            c = note("C", 4, None, 1, ""),
            dim = wedge("diminuendo"),
            d = note("D", 4, None, 1, ""),
            stop = wedge("stop"),
            e = note("E", 4, None, 1, "")
        ),
    ));
    let p = 49.0 / 127.0;
    let pp = 33.0 / 127.0;
    assert_eq!(
        velocities(&score.cells[0]),
        vec![Some(p), Some(p), Some(pp)]
    );
}

#[test]
fn hairpin_target_contradicting_direction_falls_back_one_level() {
    // dim … then a *louder* mark: the wedge must not rise into it.
    let (score, _) = convert(&measure(
        1,
        3,
        &format!(
            "{p}{dim}{c}{stop}{d}{ff}{e}",
            p = dynamic("p"),
            dim = wedge("diminuendo"),
            c = note("C", 4, None, 1, ""),
            stop = wedge("stop"),
            d = note("D", 4, None, 1, ""),
            ff = dynamic("ff"),
            e = note("E", 4, None, 1, "")
        ),
    ));
    let p = 49.0 / 127.0;
    let pp = 33.0 / 127.0;
    let ff = 112.0 / 127.0;
    assert_eq!(
        velocities(&score.cells[0]),
        vec![Some(p), Some(pp), Some(ff)]
    );
}

#[test]
fn tied_notes_keep_the_velocity_struck_at_their_first_onset() {
    // The tie starts under p; the mark changes mid-tie but the held chain
    // keeps its struck level (held steps never carry velocity).
    let (score, _) = convert(&measure(
        1,
        2,
        &format!(
            "{p}{tie_start}{ff}{tie_stop}",
            p = dynamic("p"),
            tie_start = note("C", 4, None, 1, r#"<tie type="start"/>"#),
            ff = dynamic("ff"),
            tie_stop = note("C", 4, None, 1, r#"<tie type="stop"/>"#)
        ),
    ));
    assert_eq!(shape(&score.cells[0]), "0 H");
    assert_eq!(velocities(&score.cells[0]), vec![Some(49.0 / 127.0), None]);
}

#[test]
fn accent_marks_warn_and_use_sound_dynamics_fallback() {
    // sfz names no level: with a <sound dynamics>, the percentage is used
    // (90 × pct / 100 / 127); without one it is skipped with a warning.
    let (score, report) = convert(&measure(
        1,
        2,
        &format!(
            r#"<direction><direction-type><dynamics><sfz/></dynamics></direction-type>
              <sound dynamics="100"/></direction>
              {c}
              <direction><direction-type><dynamics><sf/></dynamics></direction-type></direction>
              {d}"#,
            c = note("C", 4, None, 1, ""),
            d = note("D", 4, None, 1, "")
        ),
    ));
    assert_eq!(report.dynamic_marks, 1);
    assert!(
        report.warnings.iter().any(|w| w.contains("'sf'")),
        "{:?}",
        report.warnings
    );
    let sfz = 0.9 * 100.0 / 127.0;
    assert_eq!(velocities(&score.cells[0]), vec![Some(sfz), Some(sfz)]);
}

#[test]
fn dynamics_serialize_and_validate_as_score_v1() {
    let (score, _) = convert(&measure(
        1,
        2,
        &format!(
            "{}{}{}",
            dynamic("pp"),
            note("C", 4, None, 1, ""),
            note("D", 4, None, 1, "")
        ),
    ));
    let json = score.to_json().expect("serializes");
    assert!(json.contains("\"velocity\""), "{}", json);
    let reparsed = Score::from_json(&json).expect("round-trips through validation");
    assert_eq!(velocities(&reparsed.cells[0]), velocities(&score.cells[0]));
}

#[test]
fn a_hairpin_with_no_end_or_no_level_warns_and_is_left_out() {
    let c = note("C", 4, None, 1, "");
    for (content, reason) in [
        (dynamic("p") + &wedge("crescendo") + &c, "no stop event"),
        (wedge("crescendo") + &c + &wedge("stop"), "no dynamic mark"),
    ] {
        let (_, report) = convert(&measure(1, 1, &content));
        assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
        assert!(report.warnings[0].contains(reason), "{:?}", report.warnings);
    }
}
