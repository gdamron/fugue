use std::ptr::{null, null_mut};

use super::*;

const PIECE: &str = r#"{
    "version": "1.0.0",
    "title": "ffi-test",
    "modules": [
        { "id": "osc", "type": "oscillator", "config": { "waveform": "sine", "frequency": 440.0 } },
        { "id": "amp", "type": "gain", "config": {} },
        { "id": "dac", "type": "dac", "config": { "soft_clip": false } }
    ],
    "connections": [
        { "from": "osc", "from_port": "audio", "to": "amp", "to_port": "audio" },
        { "from": "amp", "from_port": "audio", "to": "dac", "to_port": "audio" }
    ]
}"#;

/// An engine freed as the test ends.
struct Engine(*mut FugueEngine);

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { fugue_engine_free(self.0) }
    }
}

impl Engine {
    fn empty() -> Self {
        Self(fugue_engine_new(48_000))
    }

    fn playing() -> Self {
        let engine = Self::empty();
        assert_eq!(engine.load(PIECE.as_bytes()), 1, "{:?}", engine.error());
        engine
    }

    fn load(&self, json: &[u8]) -> i32 {
        unsafe { fugue_engine_load_json(self.0, json.as_ptr(), json.len()) }
    }

    fn render(&self, output: &mut [f32]) -> usize {
        unsafe { fugue_engine_render_interleaved(self.0, output.as_mut_ptr(), output.len() / 2) }
    }

    fn set_number(&self, module_id: &CStr, key: &CStr, value: f32) -> i32 {
        unsafe { fugue_engine_set_control_number(self.0, module_id.as_ptr(), key.as_ptr(), value) }
    }

    fn set_bool(&self, module_id: &CStr, key: &CStr, value: bool) -> i32 {
        unsafe { fugue_engine_set_control_bool(self.0, module_id.as_ptr(), key.as_ptr(), value) }
    }

    fn set_string(&self, module_id: &CStr, key: &CStr, value: &CStr) -> i32 {
        unsafe {
            fugue_engine_set_control_string(
                self.0,
                module_id.as_ptr(),
                key.as_ptr(),
                value.as_ptr(),
            )
        }
    }

    fn error(&self) -> Option<String> {
        let error = unsafe { fugue_engine_last_error(self.0) };
        (!error.is_null()).then(|| {
            unsafe { CStr::from_ptr(error) }
                .to_str()
                .unwrap()
                .to_string()
        })
    }
}

#[test]
fn a_loaded_piece_renders_and_resets_to_its_start() {
    let engine = Engine::playing();
    let (mut first, mut again) = ([0.0f32; 128], [0.0f32; 128]);
    assert_eq!(engine.render(&mut first), 64);
    assert!(first.iter().any(|sample| *sample != 0.0));
    assert_eq!(unsafe { fugue_engine_reset(engine.0) }, 1);
    assert_eq!(engine.render(&mut again), 64);
    assert_eq!(first, again);
}

#[test]
fn a_control_of_each_type_is_set_and_heard() {
    let render = |change: &dyn Fn(&Engine) -> i32| {
        let engine = Engine::playing();
        assert_eq!(change(&engine), 1, "{:?}", engine.error());
        let mut output = [0.0f32; 128];
        engine.render(&mut output);
        output
    };
    let unchanged = render(&|_| 1);
    let higher = render(&|engine| engine.set_number(c"osc", c"frequency", 880.0));
    let square = render(&|engine| engine.set_string(c"osc", c"waveform", c"square"));
    let inverted = render(&|engine| engine.set_bool(c"amp", c"invert", true));
    for changed in [higher, square, inverted] {
        assert_ne!(unchanged, changed);
    }
}

#[test]
fn a_null_engine_is_refused_by_every_function() {
    let mut output = [1.0f32; 2];
    let (id, key) = (c"osc".as_ptr(), c"frequency".as_ptr());
    unsafe {
        assert_eq!(
            fugue_engine_load_json(null_mut(), PIECE.as_ptr(), PIECE.len()),
            0
        );
        assert_eq!(fugue_engine_reset(null_mut()), 0);
        let rendered = fugue_engine_render_interleaved(null_mut(), output.as_mut_ptr(), 1);
        assert_eq!((rendered, output), (0, [1.0; 2]));
        assert_eq!(fugue_engine_set_control_number(null_mut(), id, key, 1.0), 0);
        assert_eq!(fugue_engine_set_control_bool(null_mut(), id, key, true), 0);
        assert_eq!(fugue_engine_set_control_string(null_mut(), id, key, id), 0);
        assert!(fugue_engine_last_error(null()).is_null());
        fugue_engine_clear_error(null_mut());
        fugue_engine_free(null_mut());
    }
}

#[test]
fn null_and_malformed_arguments_are_named() {
    let engine = Engine::playing();
    let (id, key) = (c"osc".as_ptr(), c"frequency".as_ptr());
    let refused = |answer: i32, expected: &str| {
        assert_eq!(answer, 0, "{expected}");
        assert_eq!(engine.error().as_deref(), Some(expected));
    };
    unsafe {
        refused(
            fugue_engine_load_json(engine.0, null(), 4),
            "input buffer was null",
        );
        refused(engine.load(b"\xff"), "input buffer was not valid UTF-8");
        let number = |id, key| fugue_engine_set_control_number(engine.0, id, key, 1.0);
        refused(number(null(), key), "module_id was null");
        refused(number(id, null()), "key was null");
        refused(
            number(c"\xff".as_ptr(), key),
            "module_id was not valid UTF-8",
        );
        refused(number(id, c"\xff".as_ptr()), "key was not valid UTF-8");
        let string = |value| fugue_engine_set_control_string(engine.0, id, key, value);
        refused(string(null()), "value was null");
        refused(string(c"\xff".as_ptr()), "value was not valid UTF-8");
        let render =
            |output, frames| fugue_engine_render_interleaved(engine.0, output, frames) as i32;
        refused(render(null_mut(), 8), "output buffer was null");
        let mut output = [0.0f32; 2];
        // The second's bytes, past what a slice may hold, still fit a `usize`.
        for frames in [usize::MAX, isize::MAX as usize / 8 + 1] {
            refused(
                render(output.as_mut_ptr(), frames),
                "frame count overflowed",
            );
        }
    }
}

#[test]
fn a_wrong_control_is_refused_and_leaves_the_engine_playing() {
    let engine = Engine::playing();
    for answer in [
        engine.set_bool(c"osc", c"frequency", true),
        engine.set_string(c"amp", c"invert", c"yes"),
        engine.set_string(c"osc", c"waveform", c"noise"),
        engine.set_number(c"absent", c"frequency", 1.0),
        engine.set_number(c"osc", c"absent", 1.0),
    ] {
        assert_eq!(answer, 0);
        assert!(engine.error().is_some());
    }
    assert_eq!(engine.render(&mut [0.0; 16]), 8);
}

#[test]
fn an_error_lasts_until_a_call_succeeds_or_clears_it() {
    let engine = Engine::empty();
    assert_eq!(engine.error(), None);
    let fail = || {
        assert_eq!(engine.load(b"{ not json"), 0);
        assert!(engine.error().is_some_and(|error| !error.is_empty()));
    };
    fail();
    assert_eq!(engine.load(PIECE.as_bytes()), 1);
    assert_eq!(engine.error(), None);
    fail();
    // Rendering no frames needs no buffer, and succeeds.
    let rendered = unsafe { fugue_engine_render_interleaved(engine.0, null_mut(), 0) };
    assert_eq!((rendered, engine.error()), (0, None));
    fail();
    unsafe { fugue_engine_clear_error(engine.0) };
    assert_eq!(engine.error(), None);
}

#[test]
fn an_error_quoting_a_nul_reads_whole() {
    let engine = Engine::empty();
    let json = PIECE.replace("oscillator", "a\\u0000b");
    assert_eq!(engine.load(json.as_bytes()), 0);
    let error = engine.error().unwrap();
    assert!(error.contains("a b"), "{error}");
}
