//! Everyday words for a mood, an activity or a texture, and what a piece
//! that feels that way is built from.
//!
//! Someone with no music background asks for "something calm for a rainy
//! afternoon", not for a pad and a reverb. Each row pairs words like those
//! with the instruments and sound-shaping modules to start from, and a
//! query word in a row also searches for them, as it does for a musical
//! synonym (see [`synonyms`]). A row leads to things to build from: a
//! host's tools and views are not found through one, and count for less
//! where they hold the word itself.
//!
//! Give each word once, in its plain form: "rainy", "calmer" and
//! "relaxing" are found through "rain", "calm" and "relax" (see
//! `base_of`). Leave out words the musical table already holds, so a
//! musician's request ranks as it did, and everyday verbs a request for
//! help is full of ("work", "think", "read"), which would send "how does
//! the filter work" to a pad. Keep what a row leads to to words a card
//! holds; a test checks each against the builtin module types and the
//! bundled instruments.

use std::collections::HashSet;
use std::sync::OnceLock;

use super::rank::singular;
use super::synonyms;

/// Everyday words, and the words for what to build from that each one also
/// searches for.
#[rustfmt::skip]
pub const EVERYDAY: &[(&[&str], &[&str])] = &[
    (&["calm", "relax", "chill", "peaceful", "soothe", "soothing", "serene", "tranquil", "restful", "cozy", "meditate", "meditation", "yoga", "spa", "sleep", "bedtime", "lullaby", "nap", "baby"], &["pad", "vibraphone", "reverb"]),
    (&["focus", "study", "concentrate", "concentration", "homework", "background", "office", "productive"], &["pad", "vibraphone", "reverb"]),
    (&["rain", "storm", "thunder", "ocean", "sea", "beach", "water", "river", "waterfall", "nature", "forest", "snow", "breeze", "weather"], &["noise", "filter", "reverb"]),
    (&["happy", "cheerful", "joy", "joyful", "playful", "fun", "bouncy", "bubbly", "sunny", "silly", "cute", "kid", "child", "children", "toy", "cartoon", "whimsical", "upbeat"], &["marimba", "pluck", "vibraphone"]),
    (&["energetic", "energy", "workout", "exercise", "gym", "dance", "party", "lively", "excited", "exciting", "hype", "intense", "powerful"], &["drum", "kit", "pluck", "drive"]),
    (&["spooky", "scary", "creepy", "eerie", "haunted", "ghost", "ominous", "sinister", "tense", "suspense", "mysterious", "mystery", "moody", "gloomy", "halloween", "horror"], &["pad", "reverb", "noise", "phaser"]),
    (&["dream", "spacey", "spacy", "float", "drift", "ethereal", "underwater", "hazy", "misty", "foggy", "airy", "heavenly", "magic", "magical", "cosmic", "weightless"], &["pad", "reverb", "granular", "delay"]),
    (&["sad", "melancholy", "lonely", "wistful", "nostalgic", "nostalgia", "bittersweet", "somber", "mournful", "heartbreak"], &["piano", "pad", "reverb"]),
    (&["sparkle", "twinkle", "glitter", "bell", "chime", "glass", "crystal", "tinkle"], &["vibraphone", "resonator", "pluck"]),
    (&["epic", "cinematic", "dramatic", "huge", "massive", "grand", "majestic", "heroic", "movie", "film", "soundtrack"], &["pad", "reverb", "drum", "drive"]),
    (&["robot", "alien", "scifi", "futuristic", "glitch", "weird", "strange", "arcade", "retro"], &["oscillator", "phaser", "granular", "chance"]),
    (&["lofi", "vinyl", "dusty", "vintage", "crackle"], &["noise", "filter", "drive", "piano"]),
];

/// The shortest word another may be a form of.
const MIN_BASE_CHARS: usize = 3;

/// Endings a form adds to its word, longest first, and what the word ends
/// in without them.
const ENDINGS: &[(&str, &str)] = &[
    ("iest", "y"),
    ("ier", "y"),
    ("ily", "y"),
    ("est", ""),
    ("ing", ""),
    ("er", ""),
    ("ed", ""),
    ("ly", ""),
    ("y", ""),
];

/// The words `word` might be a form of, by its ending alone: "rainy" might
/// be "rain", "calmer" "calm", "happier" "happy", "dancing" "danc" or
/// "dance", "sunny" "sunn" or "sun". Most guesses are not words; a caller
/// keeps the ones it knows.
pub(super) fn bases(word: &str) -> Vec<String> {
    let mut bases = Vec::new();
    for (ending, instead) in ENDINGS {
        let Some(stem) = word.strip_suffix(ending) else {
            continue;
        };
        if stem.chars().count() < MIN_BASE_CHARS {
            continue;
        }
        bases.push(format!("{stem}{instead}"));
        if instead.is_empty() {
            bases.push(format!("{stem}e"));
            let mut last = stem.chars().rev();
            if let (Some(a), Some(b)) = (last.next(), last.next()) {
                if a == b && stem.chars().count() > MIN_BASE_CHARS {
                    bases.push(stem[..stem.len() - a.len_utf8()].to_string());
                }
            }
        }
    }
    bases
}

/// The everyday words, normalized.
fn words() -> &'static HashSet<String> {
    static WORDS: OnceLock<HashSet<String>> = OnceLock::new();
    WORDS.get_or_init(|| {
        (EVERYDAY.iter().flat_map(|(heard, _)| heard.iter()))
            .map(|heard| singular(heard))
            .collect()
    })
}

/// Whether `word` (normalized) is an everyday word or a form of one.
pub(super) fn holds(word: &str) -> bool {
    words().contains(word) || base_of(word).is_some()
}

/// The everyday word `word` (normalized) is a form of, when it has no row
/// of its own in either table: "rain" for "rainy", "calm" for "calmer",
/// and "sleep" for "sleepier" by way of "sleepy". A search treats such a
/// word as its everyday word.
pub(super) fn base_of(word: &str) -> Option<&'static str> {
    if !synonyms::of(word).is_empty() {
        return None;
    }
    let first = bases(word);
    let second: Vec<String> = first.iter().flat_map(|base| bases(base)).collect();
    (first.iter().chain(&second)).find_map(|base| words().get(base).map(String::as_str))
}
