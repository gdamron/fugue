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

/// A host's cards that hold an everyday word, a stop word or what a row
/// leads to: the tools for what the person pointed at, the search itself,
/// which names a reverb, the score importer and the piano roll.
/// (kind, name, what, when)
#[rustfmt::skip]
const HOST_CARDS: &[(FindKind, &str, &str, &str)] = &[
    (FindKind::Tool, "get_focus", "Get Focus", "Read what the person last pointed at in a view."),
    (FindKind::Tool, "set_focus", "Set Focus", "Report what the person selected in a view."),
    (FindKind::Tool, "find", "Find", "Find what is offered from key words (\"reverb\")."),
    (FindKind::Tool, "import_score", "Import Score", "Import a MusicXML score (.musicxml/.xml/.mxl) into a validated asset."),
    (FindKind::View, "piano-roll", "The piano roll view", "One module's notes against musical time."),
];

/// [`index`] with a host's cards beside it.
fn host_index() -> Index {
    let mut index = index();
    index.extend(HOST_CARDS.iter().map(|&(kind, name, what, when)| {
        Entry::new(Card {
            kind,
            name: name.into(),
            what: what.into(),
            when: when.into(),
            how: serde_json::json!({}),
        })
    }));
    index
}

#[test]
fn a_musicians_words_reach_a_score_without_the_stop_word_beside_them() {
    // "music" is dropped from a query and from a card's prose, where only
    // "MusicXML" held it: the word beside it has to find the score.
    let index = host_index();
    for words in ["sheet music", "music notation", "import sheet music"] {
        assert_eq!(found(&index, words, 1), ["import_score"], "{words}");
    }
}

#[test]
fn an_everyday_word_leads_with_what_to_build_from_on_a_host_with_a_tool_named_for_it() {
    let index = host_index();
    for (words, wanted) in PHRASES {
        let cards = found(&index, words, DEFAULT_FIND_LIMIT);
        assert!(wanted.contains(&cards[0].as_str()), "{words}: {cards:?}");
    }
    // The tools named for the word follow what its row leads to, and lead
    // when asked for by name or by kind.
    let cards = found(&index, "help me focus while I work", MAX_FIND_LIMIT);
    let at = |name: &str| cards.iter().position(|card| card == name).unwrap();
    for built in [
        "fugue.instruments.pad",
        "fugue.instruments.vibraphone",
        "reverb",
    ] {
        assert!(at(built) < at("get_focus"), "{cards:?}");
    }
    assert_eq!(found(&index, "get focus", 1), ["get_focus"]);
    let tools = FindQuery {
        kind: Some(FindKind::Tool),
        ..FindQuery::words("focus")
    };
    assert_eq!(index.find(&tools).unwrap().cards[0].name, "get_focus");
    // A row leads to no tool or view, which a word of their own still finds.
    let sad = found(&index, "sad and lonely", MAX_FIND_LIMIT);
    assert!(sad.iter().any(|card| card == "fugue.instruments.piano"));
    assert!(!sad.iter().any(|card| card == "piano-roll"), "{sad:?}");
    let calm = found(&index, "calm", MAX_FIND_LIMIT);
    assert!(!calm.iter().any(|card| card == "find"), "{calm:?}");
    assert_eq!(found(&index, "piano roll", 1), ["piano-roll"]);
}
