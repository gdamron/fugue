use std::io::Write;

use super::*;
use crate::pkg::read_limit::test_override::with_document_limit;

/// A one-note score called `title`.
fn score(title: &str) -> String {
    format!(
        "<score-partwise><movement-title>{title}</movement-title><part id=\"P1\">\
         <measure number=\"1\"><note><pitch><step>C</step><octave>4</octave></pitch>\
         <duration>4</duration></note></measure></part></score-partwise>"
    )
}

/// An archive holding `entries`, as `(name, content)`.
fn archive(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, content) in entries {
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file(*name, options).unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn container(root: &str) -> String {
    format!("<container><rootfiles><rootfile full-path=\"{root}\"/></rootfiles></container>")
}

fn title(bytes: &[u8]) -> Option<String> {
    convert_musicxml_bytes(bytes).unwrap().0.title
}

fn refusal(bytes: &[u8]) -> String {
    convert_musicxml_bytes(bytes).unwrap_err()
}

#[test]
fn text_is_read_as_it_is() {
    assert_eq!(title(score("Plain").as_bytes()).as_deref(), Some("Plain"));
    assert!(refusal(b"\xff\xfe").contains("not valid UTF-8"));
}

#[test]
fn an_archive_plays_the_score_its_container_names() {
    let bytes = archive(&[
        ("META-INF/container.xml", &container("scores/b.xml")),
        ("a.xml", &score("Other")),
        ("scores/b.xml", &score("Named")),
    ]);
    assert_eq!(title(&bytes).as_deref(), Some("Named"));
}

#[test]
fn an_archive_naming_no_score_gives_its_first_by_name() {
    let (a, b) = (score("A"), score("B"));
    let entries = [("b.xml", &*b), ("a.musicxml", &*a), ("0.txt", "notes")];
    assert_eq!(title(&archive(&entries)).as_deref(), Some("A"));
    let mut unreadable = vec![("META-INF/container.xml", "not xml")];
    unreadable.extend(entries);
    assert_eq!(title(&archive(&unreadable)).as_deref(), Some("A"));
}

#[test]
fn an_archive_without_a_readable_score_is_refused() {
    let empty = archive(&[("META-INF/other.xml", "<x/>"), ("notes.txt", "")]);
    assert!(refusal(&empty).contains("no MusicXML entry"));
    let missing = archive(&[("META-INF/container.xml", &container("gone.xml"))]);
    assert!(refusal(&missing).contains("cannot read 'gone.xml'"));
    assert!(refusal(b"PK\x03\x04 cut short").contains("not a readable .mxl"));
}

#[test]
fn an_archive_whose_score_expands_past_the_document_limit_is_refused() {
    let padded = score("Long") + &" ".repeat(4_000);
    let bytes = archive(&[("a.xml", &padded)]);
    let limit = padded.len() as u64;
    let read = |limit| with_document_limit(limit, || convert_musicxml_bytes(&bytes));
    assert!(read(limit).is_ok());
    let error = read(limit - 1).unwrap_err();
    assert!(
        error.contains("cannot read 'a.xml'") && error.contains("expands past"),
        "{error}"
    );
}
