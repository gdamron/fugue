//! The everyday vocabulary against the cards a first piece is built from.

use std::collections::HashSet;

use super::everyday::{base_of, EVERYDAY};
use super::rank::{all_words, singular, stop_words};
use super::synonyms::SYNONYMS;
use super::*;
use crate::pkg::content::{ContentEntry, ContentKind, ContentPage, ContentRef, ContentSource};
use crate::rpc::{ModuleTypeList, ModuleTypeQuery, RegistryScope, TypeDetail};
use crate::ModuleRegistry;

/// The bundled instruments, as their packages title and describe them.
const INSTRUMENTS: &[(&str, &str, &str)] = &[
    (
        "fugue.instruments.pad",
        "Pad Voice",
        "A slow, sustained pad with a soft lowpass body and gentle LFO motion in the filter.",
    ),
    (
        "fugue.instruments.vibraphone",
        "Vibraphone Voice",
        "A mellow struck sine voice with a gentle tremolo and long ringing sustain.",
    ),
    (
        "fugue.instruments.marimba",
        "Marimba Voice",
        "A short, woody struck voice built from a bright oscillator into a bandpass filter with a fast-decaying envelope sweep.",
    ),
    (
        "fugue.instruments.pluck",
        "Pluck Voice",
        "A sharp pluck with a very short envelope and an aggressive lowpass sweep to suggest a string-like snap.",
    ),
    (
        "fugue.instruments.piano",
        "Piano Voice",
        "Sawtooth voice with a shared amplitude and filter envelope: bright on attack, warmly decaying \u{2014} piano-like struck character without vibrato.",
    ),
];

/// Every builtin module type and the bundled instruments, with no piece
/// loaded: what a search holds before anything is made.
pub(super) fn index() -> Index {
    let registry = ModuleRegistry::default();
    let mut index = Index::new();
    let names: Vec<String> = registry.types().map(str::to_string).collect();
    for batch in names.chunks(8) {
        let query = ModuleTypeQuery {
            types: Some(batch.to_vec()),
            detail: TypeDetail::Full,
        };
        let list =
            ModuleTypeList::from_registry(&registry, 48_000, RegistryScope::Builtins, &query)
                .expect("builtin types are described");
        index.extend(module_type_entries(&list));
    }
    let items = (INSTRUMENTS.iter())
        .map(|(id, title, description)| ContentEntry {
            id: id.to_string(),
            version: "1.0.0".into(),
            kind: ContentKind::Development,
            name: title.to_string(),
            summary: description.to_string(),
            source: ContentSource::Bundled,
            reference: ContentRef::Package {
                package: id.to_string(),
                version: "1.0.0".into(),
            },
        })
        .collect();
    index.extend(content_entries(&ContentPage {
        schema_version: 1,
        generation: "g".into(),
        items,
        next_cursor: None,
        diagnostics: Vec::new(),
        diagnostics_truncated: false,
    }));
    index
}

/// The names of the cards a search for `words` gives, best first.
fn found(index: &Index, words: &str, limit: usize) -> Vec<String> {
    let query = FindQuery {
        limit: Some(limit),
        ..FindQuery::words(words)
    };
    let answer = index.find(&query).unwrap();
    answer.cards.into_iter().map(|card| card.name).collect()
}

/// What someone might ask for, and the cards a composer would start from.
const PHRASES: &[(&str, &[&str])] = &[
    (
        "make something calm for a rainy afternoon",
        &["reverb", "fugue.instruments.pad", "noise"],
    ),
    (
        "relaxing background music for reading",
        &[
            "fugue.instruments.pad",
            "fugue.instruments.vibraphone",
            "reverb",
        ],
    ),
    (
        "help me focus while I work",
        &[
            "fugue.instruments.pad",
            "fugue.instruments.vibraphone",
            "reverb",
        ],
    ),
    (
        "a happy bouncy tune for a kid",
        &["fugue.instruments.marimba", "fugue.instruments.pluck"],
    ),
    (
        "dark and spooky",
        &["fugue.instruments.pad", "filter", "reverb"],
    ),
    (
        "dreamy and spacey",
        &["fugue.instruments.pad", "reverb", "granular"],
    ),
    (
        "sleepy bedtime lullaby",
        &["fugue.instruments.vibraphone", "reverb"],
    ),
    (
        "energetic music for a workout",
        &["drum_map", "drive", "fugue.instruments.pluck"],
    ),
];

#[test]
fn an_everyday_request_leads_with_something_to_build_from() {
    let index = index();
    for (words, wanted) in PHRASES {
        let cards = found(&index, words, DEFAULT_FIND_LIMIT);
        assert!(cards.len() >= 3, "{words}: {cards:?}");
        assert!(wanted.contains(&cards[0].as_str()), "{words}: {cards:?}");
    }
}

#[test]
fn a_form_of_an_everyday_word_finds_what_the_word_does() {
    let index = index();
    for (form, word) in [
        ("rainy", "rain"),
        ("dreamy", "dream"),
        ("calmer", "calm"),
        ("sleepy", "sleep"),
        ("relaxing", "relax"),
        ("sleepier", "sleep"),
        ("dancing", "dance"),
        ("funny", "fun"),
    ] {
        assert_eq!(base_of(form), Some(word));
        let cards = found(&index, word, MAX_FIND_LIMIT);
        assert!(!cards.is_empty(), "{word}");
        assert_eq!(found(&index, form, MAX_FIND_LIMIT), cards, "{form}");
    }
    // A word with a row of its own, in either table, is no one's form, and
    // a musician's word is never read as an everyday one.
    for word in ["sunny", "brighter", "sequencer", "filter", "party"] {
        assert_eq!(base_of(word), None, "{word}");
    }
}

#[test]
fn every_everyday_row_leads_to_words_a_card_holds() {
    let index = index();
    let mut held = HashSet::new();
    for entry in index.entries() {
        let card = &entry.card;
        let texts = [&card.name, &card.what, &card.when];
        for text in texts.into_iter().chain(&entry.terms).chain(&entry.text) {
            held.extend(all_words(text));
        }
    }
    for (heard, meant) in EVERYDAY {
        for word in meant.iter().flat_map(|meant| all_words(meant)) {
            assert!(held.contains(&word), "no card holds {word} ({heard:?})");
        }
    }
}

#[test]
fn an_everyday_word_is_one_plain_word_with_no_musical_row() {
    let musical: HashSet<String> = (SYNONYMS.iter())
        .flat_map(|(heard, _)| heard.iter().map(|heard| singular(heard)))
        .collect();
    let mut seen = HashSet::new();
    for word in EVERYDAY.iter().flat_map(|(heard, _)| heard.iter()) {
        assert_eq!(all_words(word), [word.to_string()], "{word}");
        assert!(stop_words().binary_search(word).is_err(), "{word}");
        assert!(!musical.contains(*word), "{word} has a musical row");
        assert!(seen.insert(*word), "{word} is in two rows");
    }
}
