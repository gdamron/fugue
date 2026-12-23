//! Native C ABI for the render engine.

#![cfg(feature = "ffi")]

use std::error::Error;
use std::ffi::{c_char, CStr, CString};

use crate::{ControlValue, RenderEngine};

#[cfg(test)]
mod tests;

/// Opaque engine handle for C consumers.
pub struct FugueEngine {
    inner: RenderEngine,
    last_error: Option<CString>,
}

/// Runs `call` on the engine and keeps its error, or clears the last one.
/// Returns zero for a null `engine` or an error.
///
/// # Safety
///
/// `engine` must be null or a live handle that nothing else is using.
unsafe fn with_engine<T: Default>(
    engine: *mut FugueEngine,
    call: impl FnOnce(&mut RenderEngine) -> Result<T, Box<dyn Error>>,
) -> T {
    let Some(engine) = engine.as_mut() else {
        return T::default();
    };
    let result = call(&mut engine.inner);
    let message = result.as_ref().err().map(|err| err.to_string());
    engine.last_error = message.and_then(|message| CString::new(message.replace('\0', " ")).ok());
    result.unwrap_or_default()
}

/// # Safety
///
/// Unless `len` is 0, `data` must be null or point to `len` bytes that stay
/// readable and unchanged for `'a`.
unsafe fn read_utf8<'a>(data: *const u8, len: usize) -> Result<&'a str, &'static str> {
    if len == 0 {
        return Ok("");
    }
    if data.is_null() {
        return Err("input buffer was null");
    }
    let bytes = std::slice::from_raw_parts(data, len);
    std::str::from_utf8(bytes).map_err(|_| "input buffer was not valid UTF-8")
}

/// # Safety
///
/// `value` must be null or a NUL-terminated string that stays readable and
/// unchanged for `'a`.
unsafe fn read_cstr<'a>(value: *const c_char, field: &str) -> Result<&'a str, String> {
    if value.is_null() {
        return Err(format!("{field} was null"));
    }
    (CStr::from_ptr(value).to_str()).map_err(|_| format!("{field} was not valid UTF-8"))
}

/// Sets the control to what `value` reads.
///
/// # Safety
///
/// As [`with_engine`] for `engine`, and [`read_cstr`] for `module_id` and
/// `key`.
unsafe fn set_control(
    engine: *mut FugueEngine,
    module_id: *const c_char,
    key: *const c_char,
    value: impl FnOnce() -> Result<ControlValue, String>,
) -> i32 {
    with_engine(engine, |engine| {
        let module_id = read_cstr(module_id, "module_id")?;
        let key = read_cstr(key, "key")?;
        engine.perform_control(module_id, key, value()?)?;
        Ok(1)
    })
}

/// Creates an engine rendering at `sample_rate`, with nothing loaded. Free it
/// with [`fugue_engine_free`].
#[no_mangle]
pub extern "C" fn fugue_engine_new(sample_rate: u32) -> *mut FugueEngine {
    Box::into_raw(Box::new(FugueEngine {
        inner: RenderEngine::new(sample_rate),
        last_error: None,
    }))
}

/// Frees an engine handle. A null handle is ignored.
///
/// # Safety
///
/// `engine` must be null or a handle from [`fugue_engine_new`] that has not
/// already been freed. The handle must not be used after this call.
#[no_mangle]
pub unsafe extern "C" fn fugue_engine_free(engine: *mut FugueEngine) {
    if !engine.is_null() {
        drop(Box::from_raw(engine));
    }
}

/// Loads an invention from UTF-8 JSON. Returns 1 on success, 0 on error.
///
/// # Safety
///
/// `engine` must be null or a live handle from [`fugue_engine_new`] that has
/// not been passed to [`fugue_engine_free`], and must not be used from another
/// thread during the call. `json` must point to `json_len` readable bytes (it may be null
/// only when `json_len` is 0).
#[no_mangle]
pub unsafe extern "C" fn fugue_engine_load_json(
    engine: *mut FugueEngine,
    json: *const u8,
    json_len: usize,
) -> i32 {
    with_engine(engine, |engine| {
        engine.load_json(read_utf8(json, json_len)?)?;
        Ok(1)
    })
}

/// Resets the loaded invention. Returns 1 on success, 0 on error.
///
/// # Safety
///
/// `engine` must be null or a live handle from [`fugue_engine_new`] that has
/// not been passed to [`fugue_engine_free`], and must not be used from another
/// thread during the call.
#[no_mangle]
pub unsafe extern "C" fn fugue_engine_reset(engine: *mut FugueEngine) -> i32 {
    with_engine(engine, |engine| engine.reset().map(|()| 1))
}

/// Renders up to `frame_count` interleaved stereo frames into `output` and
/// returns the number of frames written.
///
/// # Safety
///
/// `engine` must be null or a live handle from [`fugue_engine_new`] that has
/// not been passed to [`fugue_engine_free`], and must not be used from another
/// thread during the call. Unless `frame_count` is 0, `output` must be null, or
/// be aligned for `f32` and point to at least `frame_count * 2` writable values
/// that nothing else reads or writes during the call.
#[no_mangle]
pub unsafe extern "C" fn fugue_engine_render_interleaved(
    engine: *mut FugueEngine,
    output: *mut f32,
    frame_count: usize,
) -> usize {
    with_engine(engine, |engine| {
        if frame_count == 0 {
            return Ok(0);
        }
        if output.is_null() {
            return Err("output buffer was null".into());
        }
        let samples = (frame_count.checked_mul(2))
            .filter(|samples| *samples <= isize::MAX as usize / size_of::<f32>())
            .ok_or("frame count overflowed")?;
        engine.render_interleaved(std::slice::from_raw_parts_mut(output, samples))
    })
}

/// Sets a numeric control. Returns 1 on success, 0 on error.
///
/// # Safety
///
/// `engine` must be null or a live handle from [`fugue_engine_new`] that has
/// not been passed to [`fugue_engine_free`], and must not be used from another
/// thread during the call. `module_id` and `key` must each be null or a valid
/// NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn fugue_engine_set_control_number(
    engine: *mut FugueEngine,
    module_id: *const c_char,
    key: *const c_char,
    value: f32,
) -> i32 {
    set_control(engine, module_id, key, || Ok(ControlValue::Number(value)))
}

/// Sets a boolean control. Returns 1 on success, 0 on error.
///
/// # Safety
///
/// `engine` must be null or a live handle from [`fugue_engine_new`] that has
/// not been passed to [`fugue_engine_free`], and must not be used from another
/// thread during the call. `module_id` and `key` must each be null or a valid
/// NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn fugue_engine_set_control_bool(
    engine: *mut FugueEngine,
    module_id: *const c_char,
    key: *const c_char,
    value: bool,
) -> i32 {
    set_control(engine, module_id, key, || Ok(ControlValue::Bool(value)))
}

/// Sets a string control. Returns 1 on success, 0 on error.
///
/// # Safety
///
/// `engine` must be null or a live handle from [`fugue_engine_new`] that has
/// not been passed to [`fugue_engine_free`], and must not be used from another
/// thread during the call. `module_id`, `key` and `value` must each be null or a valid
/// NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn fugue_engine_set_control_string(
    engine: *mut FugueEngine,
    module_id: *const c_char,
    key: *const c_char,
    value: *const c_char,
) -> i32 {
    set_control(engine, module_id, key, || {
        read_cstr(value, "value").map(|value| ControlValue::String(value.to_string()))
    })
}

/// Returns the last error as a NUL-terminated string, or null when there is
/// none. The string stays valid until the next call that takes this engine
/// mutably, or until the engine is freed.
///
/// # Safety
///
/// `engine` must be null or a live handle from [`fugue_engine_new`] that has
/// not been passed to [`fugue_engine_free`], and must not be used from another
/// thread during the call.
#[no_mangle]
pub unsafe extern "C" fn fugue_engine_last_error(engine: *const FugueEngine) -> *const c_char {
    (engine.as_ref())
        .and_then(|engine| engine.last_error.as_ref())
        .map_or(std::ptr::null(), |error| error.as_ptr())
}

/// Clears the last error.
///
/// # Safety
///
/// `engine` must be null or a live handle from [`fugue_engine_new`] that has
/// not been passed to [`fugue_engine_free`], and must not be used from another
/// thread during the call.
#[no_mangle]
pub unsafe extern "C" fn fugue_engine_clear_error(engine: *mut FugueEngine) {
    if let Some(engine) = engine.as_mut() {
        engine.last_error = None;
    }
}
