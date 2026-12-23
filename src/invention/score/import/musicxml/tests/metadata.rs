use super::*;
use crate::invention::score::TempoPoint;

#[test]
fn extracts_metadata_preferring_engraved_credits() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<score-partwise version="4.0">
  <work><work-title>Untitled score</work-title></work>
  <identification>
    <creator type="composer">Composer / arranger</creator>
  </identification>
  <credit page="1"><credit-type>title</credit-type>
    <credit-words>A Small Round</credit-words></credit>
  <credit page="1"><credit-type>composer</credit-type>
    <credit-words>A. Composer</credit-words></credit>
  <part-list><score-part id="P1"><part-name>Piano</part-name></score-part></part-list>
  <part id="P1">
    <measure number="1">
      <attributes><divisions>1</divisions>
        <key><fifths>-4</fifths></key>
        <time><beats>4</beats><beat-type>4</beat-type></time></attributes>
      <direction><sound tempo="60"/></direction>
      <note><pitch><step>C</step><octave>4</octave></pitch>
        <duration>4</duration><voice>1</voice></note>
    </measure>
  </part>
</score-partwise>"#;
    let (score, _) = convert_musicxml(xml).expect("conversion should succeed");
    assert_eq!(score.schema.as_deref(), Some(SCORE_SCHEMA_V1));
    assert_eq!(score.title.as_deref(), Some("A Small Round"));
    assert_eq!(score.composer.as_deref(), Some("A. Composer"));
    assert_eq!(score.key.as_deref(), Some("Ab major"));
    assert_eq!(score.tempo, Some(60.0));
    let time_signature = score.time_signature.expect("time signature");
    assert_eq!(time_signature.beats_per_measure, 4);
    assert_eq!(time_signature.beat_unit, 4);
}

#[test]
fn maps_minor_mode_key_names() {
    let (score, _) = convert(&format!(
        r#"<measure number="1">
          <attributes><divisions>1</divisions>
            <key><fifths>-4</fifths><mode>minor</mode></key>
            <time><beats>1</beats><beat-type>4</beat-type></time></attributes>
          {}
        </measure>"#,
        note("F", 4, None, 1, "")
    ));
    assert_eq!(score.key.as_deref(), Some("F minor"));
}

#[test]
fn tempo_changes_compile_into_a_tempo_map() {
    let (score, _) = convert(&measure(
        1,
        2,
        &format!(
            r#"<direction><sound tempo="60"/></direction>
              {}
              <direction><sound tempo="124"/></direction>
              {}"#,
            note("C", 4, None, 1, ""),
            note("D", 4, None, 1, "")
        ),
    ));
    // Notes sit on quarter-note steps 0 and 1; the tempo marks land at the
    // same positions, giving a two-entry map with the initial tempo first.
    assert_eq!(score.tempo, Some(60.0));
    assert_eq!(
        score.tempo_map,
        vec![
            TempoPoint {
                at_step: 0,
                bpm: 60.0,
                ramp_steps: None
            },
            TempoPoint {
                at_step: 1,
                bpm: 124.0,
                ramp_steps: None
            },
        ]
    );
}

#[test]
fn warns_on_gradual_tempo_text_direction() {
    // A rit./accel. text direction has no target tempo, so it can't be encoded
    // faithfully — the import warns rather than guessing.
    let (score, report) = convert(&measure(
        1,
        2,
        &format!(
            r#"<direction><sound tempo="60"/></direction>
              {}
              <direction placement="below">
              <direction-type><words>rit.</words></direction-type>
              <direction-type><dashes type="start" number="1"/></direction-type>
              </direction>
              {}"#,
            note("C", 4, None, 1, ""),
            note("D", 4, None, 1, "")
        ),
    ));
    // The single tempo mark yields no map (constant), and the rit. warns.
    assert_eq!(score.tempo, Some(60.0));
    assert!(score.tempo_map.is_empty());
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("gradual tempo change") && w.contains("rit")),
        "expected a rit. warning, got {:?}",
        report.warnings
    );
}

#[test]
fn constant_tempo_emits_no_map() {
    // A restated identical tempo is not a change: no map, just the scalar.
    let (score, _) = convert(&measure(
        1,
        2,
        &format!(
            r#"<direction><sound tempo="90"/></direction>
              {}
              <direction><sound tempo="90"/></direction>
              {}"#,
            note("C", 4, None, 1, ""),
            note("D", 4, None, 1, "")
        ),
    ));
    assert_eq!(score.tempo, Some(90.0));
    assert!(score.tempo_map.is_empty());
}
