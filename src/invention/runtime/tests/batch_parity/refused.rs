//! The batches both engines refuse, with what each refusal says.

use crate::rpc::EditFailureReason::{self, *};

/// Batches each refused at one edit, with that edit's index and the reason
/// and words of its refusal. Stated rather than only compared, so a change
/// both engines make alike is seen too.
pub(super) const REFUSED: &[(&str, usize, EditFailureReason, &str)] = &[
    (
        r#"[{"op":"add_module","id":"osc","module_type":"oscillator"}]"#,
        0,
        DuplicateModule,
        "module 'osc' already exists; remove it first to replace it",
    ),
    (
        r#"[{"op":"add_module","id":"osc","module_type":"no_such_type"}]"#,
        0,
        DuplicateModule,
        "module 'osc' already exists; remove it first to replace it",
    ),
    (
        r#"[{"op":"add_module","id":"x","module_type":"no_such_type"}]"#,
        0,
        UnknownModuleType,
        "unknown module type 'no_such_type'",
    ),
    (
        r#"[{"op":"add_module","id":"x","module_type":"oscillator","config":{"waveform":"bogus"}}]"#,
        0,
        InvalidConfig,
        r#"module 'x' of type 'oscillator' refused the config: config 'waveform': Control 'waveform' expects one of ["sine", "square", "sawtooth", "triangle"], got 'bogus'"#,
    ),
    (
        r#"[{"op":"remove_module","id":"nobody"}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"remove_module","id":"nobody"},
        {"op":"add_module","id":"x","module_type":"no_such_type"}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"connect","from":"nobody","from_port":"audio","to":"mix","to_port":"audio.1"}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"connect","from":"osc","from_port":"nowhere","to":"mix","to_port":"audio.1"}]"#,
        0,
        UnknownPort,
        "module 'osc' has no output port 'nowhere' (available: audio)",
    ),
    (
        r#"[{"op":"connect","from":"osc","from_port":"audio","to":"nobody","to_port":"audio"}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"connect","from":"osc","from_port":"audio","to":"mix","to_port":"nowhere"}]"#,
        0,
        UnknownPort,
        "module 'mix' has no input port 'nowhere' (available: audio.0, audio.1, level.0, level.1, pan.0, pan.1, master)",
    ),
    (
        r#"[{"op":"connect","from":"osc","from_port":"audio","to":"mix","to_port":"audio.0"}]"#,
        0,
        ConnectionExists,
        "osc.audio is already connected to mix.audio.0",
    ),
    (
        r#"[{"op":"remove_module","id":"osc"},
        {"op":"connect","from":"osc","from_port":"audio","to":"mix","to_port":"audio.0"}]"#,
        1,
        UnknownModule,
        "no module 'osc' exists at this point in the batch",
    ),
    (
        r#"[{"op":"disconnect","from":"nobody","from_port":"audio","to":"mix","to_port":"audio.1"}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"disconnect","from":"osc","from_port":"audio","to":"mix","to_port":"audio.1"}]"#,
        0,
        ConnectionNotFound,
        "osc.audio is not connected to mix.audio.1",
    ),
    (
        r#"[{"op":"add_module","id":"","module_type":"oscillator"}]"#,
        0,
        InvalidName,
        "`id` must be 1 to 256 bytes",
    ),
    (
        r#"[{"op":"swap_module","id":"nobody","module_type":"vca"}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"swap_module","id":"osc","module_type":"no_such_type"}]"#,
        0,
        UnknownModuleType,
        "unknown module type 'no_such_type'",
    ),
    (
        r#"[{"op":"swap_module","id":"osc","module_type":"oscillator","config":{"waveform":"bogus"}}]"#,
        0,
        InvalidConfig,
        r#"module 'osc' of type 'oscillator' refused the config: config 'waveform': Control 'waveform' expects one of ["sine", "square", "sawtooth", "triangle"], got 'bogus'"#,
    ),
    (
        r#"[{"op":"swap_module","id":"","module_type":"vca"}]"#,
        0,
        InvalidName,
        "`id` must be 1 to 256 bytes",
    ),
    (
        r#"[{"op":"remove_module","id":"osc"},{"op":"swap_module","id":"osc","module_type":"lfo"}]"#,
        1,
        UnknownModule,
        "no module 'osc' exists at this point in the batch",
    ),
    (
        r#"[{"op":"swap_module","id":"osc","module_type":"lfo"},
        {"op":"connect","from":"osc","from_port":"audio","to":"mix","to_port":"audio.1"}]"#,
        1,
        UnknownPort,
        "module 'osc' has no output port 'audio' (available: bipolar, unipolar)",
    ),
    (
        r#"[{"op":"swap_module","id":"nobody","module_type":"no_such_type"}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    // More than one thing is wrong: the first checked is the one named.
    (
        r#"[{"op":"connect","from":"nobody","from_port":"audio","to":"no_one","to_port":"audio"}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"connect","from":"osc","from_port":"nowhere","to":"nobody","to_port":"audio"}]"#,
        0,
        UnknownPort,
        "module 'osc' has no output port 'nowhere' (available: audio)",
    ),
    (
        r#"[{"op":"connect","from":"osc","from_port":"nowhere","to":"mix","to_port":"no_port"}]"#,
        0,
        UnknownPort,
        "module 'osc' has no output port 'nowhere' (available: audio)",
    ),
    (
        r#"[{"op":"disconnect","from":"nobody","from_port":"audio","to":"no_one","to_port":"audio"}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"disconnect","from":"osc","from_port":"audio","to":"nobody","to_port":"audio"}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"disconnect","from":"osc","from_port":"nowhere","to":"mix","to_port":"audio.0"}]"#,
        0,
        ConnectionNotFound,
        "osc.nowhere is not connected to mix.audio.0",
    ),
    // Checked against the graph as the edits before it leave it.
    (
        r#"[{"op":"remove_module","id":"osc"},{"op":"remove_module","id":"osc"}]"#,
        1,
        UnknownModule,
        "no module 'osc' exists at this point in the batch",
    ),
    (
        r#"[{"op":"remove_module","id":"osc"},
        {"op":"add_module","id":"osc","module_type":"oscillator"},
        {"op":"disconnect","from":"osc","from_port":"audio","to":"mix","to_port":"audio.0"}]"#,
        2,
        ConnectionNotFound,
        "osc.audio is not connected to mix.audio.0",
    ),
    (
        r#"[{"op":"add_module","id":"x","module_type":"lfo"},
        {"op":"connect","from":"x","from_port":"audio","to":"mix","to_port":"audio.1"}]"#,
        1,
        UnknownPort,
        "module 'x' has no output port 'audio' (available: bipolar, unipolar)",
    ),
    (
        r#"[{"op":"add_module","id":"x","module_type":"oscillator"},
        {"op":"connect","from":"x","from_port":"audio","to":"mix","to_port":"audio.1"},
        {"op":"connect","from":"x","from_port":"audio","to":"mix","to_port":"audio.1"}]"#,
        2,
        ConnectionExists,
        "x.audio is already connected to mix.audio.1",
    ),
    // More ports than a refusal lists.
    (
        r#"[{"op":"add_module","id":"wide","module_type":"mixer","config":{"channel_count":32}},
        {"op":"connect","from":"osc","from_port":"audio","to":"wide","to_port":"nowhere"}]"#,
        1,
        UnknownPort,
        "module 'wide' has no input port 'nowhere' (available: audio.0, audio.1, audio.2, audio.3, audio.4, audio.5, audio.6, audio.7, audio.8, audio.9, audio.10, audio.11, audio.12, audio.13, audio.14, audio.15, audio.16, audio.17, audio.18, audio.19, audio.20, audio.21, audio.22, audio.23, and 73 more)",
    ),
    // No port at all on that side.
    (
        r#"[{"op":"add_module","id":"x","module_type":"noise"},
        {"op":"connect","from":"osc","from_port":"audio","to":"x","to_port":"audio"}]"#,
        1,
        UnknownPort,
        "module 'x' has no input port 'audio' (available: none)",
    ),
    (
        r#"[{"op":"set_control","module_id":"nobody","key":"frequency","value":1.0}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"set_control","module_id":"osc","key":"nope","value":1.0}]"#,
        0,
        UnknownControl,
        "module 'osc' has no control 'nope' (available: amplitude_mod_depth, frequency, frequency_mod_depth, waveform)",
    ),
    (
        r#"[{"op":"set_control","module_id":"osc","key":"frequency","value":"loud"}]"#,
        0,
        InvalidControlValue,
        r#"control 'osc.frequency' expects a number, got "loud""#,
    ),
    (
        r#"[{"op":"remove_module","id":"osc"},{"op":"name_modules","names":{"osc":"Lead"}}]"#,
        1,
        UnknownModule,
        "no module 'osc' exists at this point in the batch",
    ),
    (
        r#"[{"op":"remove_module","id":"osc"},
        {"op":"move_modules","positions":{"osc":{"x":1,"y":2}}}]"#,
        1,
        UnknownModule,
        "no module 'osc' exists at this point in the batch",
    ),
    (
        r#"[{"op":"name_modules","names":{"mix":"Bus","nobody":"Lead"}}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
    (
        r#"[{"op":"move_modules","positions":{"mix":{"x":1,"y":2},"nobody":{"x":1,"y":2}}}]"#,
        0,
        UnknownModule,
        "no module 'nobody' exists at this point in the batch",
    ),
];
