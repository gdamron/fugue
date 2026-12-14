//! The words a thing declares it is found by.
//!
//! An invention or a development lists them in its document's top-level
//! `keywords`, and a package in its manifest's: everyday words a person
//! might use for it ("rain", "sleepy", "lighthouse"), at most
//! [`MAX_KEYWORDS`] of them. The engine holds no words of its own. It reads,
//! checks and keeps what a thing declares, and every listing of a thing
//! carries that one list, so a host can search them: a development's or an
//! invention's content entry and its package entry both carry its
//! document's keywords, and another package's entry its manifest's.
//!
//! The list is description, like the title: it builds nothing, and a
//! document without one saves without the key. A list that cannot be read
//! is refused, naming the limit it breaks: more than [`MAX_KEYWORDS`]
//! words, or a word that is blank, longer than [`MAX_KEYWORD_CHARS`]
//! characters or holds a control or line-break character.

use serde::{Deserialize, Deserializer};

use super::names::breaks_the_line;

/// The most keywords one thing declares.
pub const MAX_KEYWORDS: usize = 12;

/// The longest keyword, in characters.
pub const MAX_KEYWORD_CHARS: usize = 32;

/// Why `keywords` cannot be one thing's keywords, if they cannot.
pub fn refusal(keywords: &[String]) -> Option<String> {
    if keywords.len() > MAX_KEYWORDS {
        return Some(format!(
            "keywords: {} declared, more than the {MAX_KEYWORDS} one thing may declare",
            keywords.len()
        ));
    }
    keywords.iter().find_map(|word| {
        let why = if word.trim().is_empty() {
            "is blank".to_string()
        } else if word.chars().count() > MAX_KEYWORD_CHARS {
            format!("is longer than {MAX_KEYWORD_CHARS} characters")
        } else if word.chars().any(breaks_the_line) {
            "holds a control or line-break character".to_string()
        } else {
            return None;
        };
        Some(format!("keywords: {word:?} {why}"))
    })
}

/// The keywords the document file at `path` declares, read as a listing
/// needs them: the file plain or compressed (see [`super::file`]), and only
/// its top-level `keywords` parsed, refused as a load refuses them. Nothing
/// else in the document is checked or built.
#[cfg(not(target_arch = "wasm32"))]
pub fn declared_in(path: &std::path::Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    #[derive(Deserialize)]
    struct Declared {
        #[serde(default, deserialize_with = "deserialize")]
        keywords: Vec<String>,
    }
    let file = super::file::read(path)?;
    let declared: Declared = serde_json::from_str(&file.text)?;
    Ok(declared.keywords)
}

/// Reads a document's `keywords`, refusing a list [`refusal`] refuses.
pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    let keywords = Vec::<String>::deserialize(deserializer)?;
    match refusal(&keywords) {
        Some(why) => Err(serde::de::Error::custom(why)),
        None => Ok(keywords),
    }
}

#[cfg(test)]
#[path = "keywords_tests.rs"]
mod tests;
