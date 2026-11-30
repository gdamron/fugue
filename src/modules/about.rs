//! One plain sentence for each builtin module type: what it does to the
//! sound, in the words of someone hearing it.
//!
//! A type's name and controls say how it works; its sentence says what to
//! reach for it for. It leads the type's card in a search
//! ([`find`](crate::find)) and is listed with the type's description (see
//! `src/rpc/DISCOVERY.md`). Keep each to one short sentence, at most
//! [`MAX_ABOUT_CHARS`] characters, that opens with what is heard or what it
//! does for the piece, never with how it is made. A test fails when a
//! builtin type has none.

/// The longest sentence a type may have, in characters.
pub const MAX_ABOUT_CHARS: usize = 160;

/// Each builtin type and its sentence, by type name.
#[rustfmt::skip]
const ABOUT: &[(&str, &str)] = &[
    ("adsr", "Shapes how each note begins and fades: a soft swell, a quick snap or a long tail."),
    ("agent", "Asks an AI performer to change the piece as it plays, on a cue or on the beat."),
    ("audio_file_sink", "Records what the piece plays into an audio file."),
    ("cell_sequencer", "Plays written notes from a set of short patterns and moves between them, for music with sections."),
    ("chance", "Makes up rhythms and melodies in a key by rolling dice, from steady to surprising, and can loop what it finds."),
    ("clock", "Keeps time for the piece: it sets the tempo and gives every part the beat to follow."),
    ("code", "Runs a script that changes the piece as it plays."),
    ("contour", "A rise and fall you shape: a swell on each note, a slow drift over time or a tone of its own."),
    ("control_scheduler", "Changes settings at chosen beats, so a piece can grow louder, slow down or shift on cue."),
    ("dac", "Sends the piece to the speakers or headphones; every piece ends in one."),
    ("delay", "Repeats a sound as echoes that trail behind it, from a quick slap to long, drifting repeats."),
    ("divisi", "Lets one line of notes overlap, so chords and ringing notes can sound together."),
    ("drive", "Pushes a sound harder to add warmth, grit or fuzz."),
    ("drum_map", "Writes drum grooves for a kit: kick, snare and hi-hat parts you steer from sparse to busy and from straight to broken."),
    ("filter", "Makes a sound darker or brighter, muffled or thin, by taking away some of its highs or lows."),
    ("follower", "Tracks how loud a sound is, so one sound can dip out of the way of another."),
    ("gain", "Turns a sound up or down."),
    ("gain_curve", "Works out how far to turn down a sound that gets too loud; with a follower and a gain it evens out loudness."),
    ("granular", "Breaks a sound into tiny grains and scatters them into clouds, shimmer and frozen textures."),
    ("lfo", "A slow, steady wobble that moves another setting back and forth, for vibrato, tremolo or a sweeping tone."),
    ("limiter", "Catches sudden loud peaks at the end of the mix, so the piece never distorts or jumps out."),
    ("macro_oscillator", "An instrument with many characters, from warm leads and plucked strings to bells, voices and drums."),
    ("melody", "Makes up a melody as it plays, choosing notes from a scale you weight."),
    ("mixer", "Blends several sounds together, each with its own loudness and its place from left to right."),
    ("noise", "A hiss like wind, rain or surf: shape it into weather, or into the sizzle of cymbals and snares."),
    ("oscillator", "A steady tone at a pitch you set, from pure and round to bright and buzzy; the raw material of many sounds."),
    ("phaser", "A sweeping, swirling shimmer that moves through a sound."),
    ("resonator", "Rings like a bell, a bowl or a plucked string, in tune, when it is struck or fed another sound."),
    ("reverb", "Puts a sound in a room or a hall, from a small close space to a vast, distant wash."),
    ("rtmp_sink", "Streams what the piece plays, live, to a streaming server."),
    ("sample_instrument", "Plays recordings of an instrument across the keyboard, each note at its own pitch."),
    ("sample_kit", "A kit of recorded sounds, such as drums, each played when it is triggered."),
    ("sample_player", "Plays a recording, such as a loop or a field recording, at any speed or pitch."),
    ("sample_slicer", "Cuts a recording into slices and plays them in any order, to rearrange a loop or a drum break."),
    ("step_sequencer", "Plays a written pattern of notes in order, one step at a time, the same way every time."),
    ("sustain", "Keeps notes ringing after they are let go, like holding down a sustain pedal."),
    ("vca", "Turns a sound up and down as something else moves it, so each note can swell and fade."),
    ("wasm_module", "Runs an installed plugin as part of the piece."),
    ("youtube_sink", "Streams what the piece plays, live, to YouTube."),
];

/// The sentence for builtin type `type_id`, if it is one.
pub(crate) fn of(type_id: &str) -> Option<&'static str> {
    (ABOUT.iter())
        .find(|(name, _)| *name == type_id)
        .map(|(_, about)| *about)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModuleRegistry;

    #[test]
    fn every_builtin_type_has_one_short_plain_sentence() {
        let registry = ModuleRegistry::default();
        for name in registry.types() {
            let about = registry
                .about(name)
                .unwrap_or_else(|| panic!("{name} has no sentence in modules/about.rs"));
            let length = about.chars().count();
            assert!(length <= MAX_ABOUT_CHARS, "{name}: {length} characters");
            assert!(about.ends_with('.'), "{name} does not end its sentence");
            assert!(
                about.starts_with(char::is_uppercase),
                "{name} does not start one"
            );
            // One sentence, in a listener's words: never "a reverb module".
            assert!(!about.trim_end_matches('.').contains(". "), "{name}");
            assert!(!about.to_lowercase().contains("module"), "{name}");
        }
    }

    #[test]
    fn every_sentence_is_for_a_type_this_build_registers() {
        let registry = ModuleRegistry::default();
        for (name, _) in ABOUT {
            // The plugin type is built only with the plugins feature.
            let built = cfg!(feature = "plugins") || *name != "wasm_module";
            assert_eq!(registry.has_type(name), built, "{name}");
        }
        assert!(registry.about("no_such_type").is_none());
    }
}
