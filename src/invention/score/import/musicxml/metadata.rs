//! Piece metadata extraction for MusicXML conversion.
//!
//! Tempo is handled separately, in the main converter, because it is
//! positional: `<sound tempo>` marks compile into the score's tempo map at
//! their step positions rather than being read here as a single scalar.

use crate::invention::TimeSignature;

use super::{child_text, read_time_signature};
use crate::music::{key_signature_name, KeyMode};

pub(super) struct Metadata {
    pub(super) title: Option<String>,
    pub(super) composer: Option<String>,
    pub(super) key: Option<String>,
    pub(super) time_signature: Option<TimeSignature>,
}

/// Extracts piece metadata. Engraved `<credit>` text is preferred over the
/// `<work>`/`<identification>` fields because notation editors frequently
/// leave the latter as placeholders ("Untitled score") while the credits carry
/// the text actually printed on the page.
pub(super) fn extract_metadata(root: roxmltree::Node) -> Metadata {
    let credit = |kind: &str| -> Option<String> {
        root.children()
            .filter(|n| n.has_tag_name("credit"))
            .find(|n| child_text(*n, "credit-type") == Some(kind))
            .and_then(|n| {
                let mut words = String::new();
                for w in n.children().filter(|c| c.has_tag_name("credit-words")) {
                    if let Some(text) = w.text() {
                        if !words.is_empty() {
                            words.push(' ');
                        }
                        words.push_str(text.trim());
                    }
                }
                (!words.is_empty()).then_some(words)
            })
    };

    let title = credit("title")
        .or_else(|| {
            root.children()
                .find(|n| n.has_tag_name("movement-title"))
                .and_then(|n| n.text())
                .map(|t| t.trim().to_string())
        })
        .or_else(|| {
            root.children()
                .find(|n| n.has_tag_name("work"))
                .and_then(|w| child_text(w, "work-title"))
                .map(str::to_string)
        });
    let composer = credit("composer").or_else(|| {
        root.children()
            .find(|n| n.has_tag_name("identification"))
            .and_then(|id| {
                id.children()
                    .filter(|n| n.has_tag_name("creator"))
                    .find(|n| n.attribute("type") == Some("composer"))
                    .and_then(|n| n.text())
                    .map(|t| t.trim().to_string())
            })
    });

    // The first the document gives, whichever part and measure it is in.
    let key = root
        .descendants()
        .filter(|n| n.has_tag_name("key"))
        .find_map(|key| {
            let fifths = child_text(key, "fifths")?.parse::<i32>().ok()?;
            // MusicXML <mode> is free-form; anything but "minor" (church
            // modes, "major", absent) is named from the major-key tonic.
            let mode = match child_text(key, "mode") {
                Some("minor") => KeyMode::Minor,
                _ => KeyMode::Major,
            };
            key_signature_name(fifths, mode)
        });
    let time_signature = root
        .descendants()
        .filter(|n| n.has_tag_name("time"))
        .find_map(read_time_signature);

    Metadata {
        title,
        composer,
        key,
        time_signature,
    }
}
